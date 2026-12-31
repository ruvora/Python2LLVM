//! Lower resolved module and application state recipes to Native factories.

use super::materialize;
use crate::hir::service::{
    InitialKind, InitialValue, Model, Service, StateInitialization, StateLifetime, Symbol, TypeRef,
};
use crate::mir::VerifiedMir;
use crate::{Language, SemanticType as Ty, Span, hir};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub const MODULE_FACTORY: &str = "<service-module-state>";
pub const APP_FACTORY: &str = "<service-application-state>";

pub struct Factories {
    pub verified: VerifiedMir,
    pub module_class: Option<usize>,
    pub application_class: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Classes {
    pub module: Option<usize>,
    pub application: Option<usize>,
}

pub(super) struct StateProgram<'a> {
    pub symbols: Vec<&'a Symbol>,
    pub records: Vec<hir::Record>,
    pub functions: Vec<hir::Function>,
    pub classes: Classes,
    pub slots: BTreeMap<&'a Symbol, (StateLifetime, usize)>,
}

impl Classes {
    pub fn exports(self) -> impl Iterator<Item = &'static str> {
        [
            self.module.map(|_| MODULE_FACTORY),
            self.application.map(|_| APP_FACTORY),
        ]
        .into_iter()
        .flatten()
    }
}

fn expr(ty: Ty, kind: hir::Expr) -> hir::Expression {
    hir::Expression {
        ty,
        kind,
        span: Span(0),
    }
}

fn constant(value: hir::Constant) -> hir::Expression {
    expr(value.ty(), hir::Expr::Constant(value))
}

fn record(class: usize, values: Vec<hir::Expression>) -> hir::Expression {
    expr(
        Ty::Record(class),
        hir::Expr::Record {
            class,
            args: hir::CallArguments {
                parameter_order: Some((0..values.len()).collect()),
                source_order: values,
            },
        },
    )
}

fn literal(ty: &Ty, value: &Value) -> Result<hir::Expression, String> {
    if let Some(inner) = ty.optional_payload() {
        let kind = if value.is_null() {
            hir::Expr::OptionalNone
        } else {
            hir::Expr::OptionalValue(Box::new(literal(inner, value)?))
        };
        return Ok(expr(ty.clone(), kind));
    }
    let bad = || "state initializer value does not fit its Native type".to_owned();
    Ok(match ty {
        Ty::None if value.is_null() => constant(hir::Constant::None),
        Ty::Bool => constant(hir::Constant::Bool(value.as_bool().ok_or_else(bad)?)),
        Ty::Int => constant(hir::Constant::Int(value.as_i64().ok_or_else(bad)?)),
        Ty::Float => constant(hir::Constant::Float(
            value
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or_else(bad)?,
        )),
        Ty::Str => expr(
            Ty::Str,
            hir::Expr::String(value.as_str().ok_or_else(bad)?.into()),
        ),
        Ty::List(element) => expr(
            ty.clone(),
            hir::Expr::List(
                value
                    .as_array()
                    .ok_or_else(bad)?
                    .iter()
                    .map(|item| literal(&element.ty(), item))
                    .collect::<Result<_, _>>()?,
            ),
        ),
        _ => return Err(bad()),
    })
}

enum Binding {
    Local(hir::LocalId, Ty),
    ModuleField(usize, Ty),
}

fn constrained(ty: &TypeRef) -> bool {
    !ty.constraints.is_empty() || ty.arguments.iter().any(constrained)
}

fn proof_literal(value: &InitialValue) -> Option<Value> {
    match value.kind {
        InitialKind::Scalar => Some(value.value.clone()),
        InitialKind::List => value.items.iter().map(proof_literal)
            .collect::<Option<Vec<_>>>().map(Value::Array),
        _ => None,
    }
}

fn recipe(
    value: &InitialValue,
    ty: &Ty,
    live: &BTreeMap<&Symbol, Binding>,
    models: &[&Model],
    records: &[hir::Record],
    module: Option<usize>,
) -> Result<hir::Expression, String> {
    if value.kind == InitialKind::Reference {
        let binding = value
            .declaration
            .as_ref()
            .and_then(|symbol| live.get(symbol))
            .ok_or("state initializer uses a later or unavailable declaration")?;
        let (actual, kind) = match binding {
            Binding::Local(local, actual) => (actual, hir::Expr::Read(*local)),
            Binding::ModuleField(index, actual) => {
                let class = module.ok_or("missing initialized module state")?;
                let owner = expr(Ty::Record(class), hir::Expr::Read(hir::LocalId(0)));
                (actual, hir::Expr::Field(Box::new(owner), *index))
            }
        };
        if actual != ty {
            return Err("state alias does not fit its declared storage type".into());
        }
        return Ok(expr(ty.clone(), kind));
    }
    if value.kind == InitialKind::Scalar {
        return literal(ty, &value.value);
    }
    if value.kind == InitialKind::Environment {
        let environment = value.environment.as_ref().filter(|read| read.valid())
            .ok_or("invalid startup environment declaration")?;
        if &environment.result() == ty {
            return Ok(expr(ty.clone(), hir::Expr::StartupEnvironment(environment.clone())));
        }
        if ty.optional_payload() != Some(&environment.result()) {
            return Err("startup environment result does not fit its Native type".into());
        }
    }
    if let Some(inner) = ty.optional_payload() {
        return Ok(expr(
            ty.clone(),
            hir::Expr::OptionalValue(Box::new(recipe(
                value, inner, live, models, records, module,
            )?)),
        ));
    }
    match (value.kind, ty) {
        (InitialKind::List, Ty::List(element)) => {
            let items = value
                .items
                .iter()
                .map(|item| recipe(item, &element.ty(), live, models, records, module))
                .collect::<Result<_, _>>()?;
            Ok(expr(ty.clone(), hir::Expr::List(items)))
        }
        (InitialKind::Dict, Ty::Dict(layout)) => {
            let mut seen = BTreeSet::new();
            let items = value
                .fields
                .iter()
                .map(|(key, value)| {
                    if !seen.insert(key) {
                        return Err("duplicate static state key".into());
                    }
                    Ok((
                        literal(&layout.key(), &Value::String(key.clone()))?,
                        recipe(value, &layout.ty(), live, models, records, module)?,
                    ))
                })
                .collect::<Result<_, String>>()?;
            Ok(expr(ty.clone(), hir::Expr::Dict(items)))
        }
        (InitialKind::Model, Ty::Record(class))
            if value.declaration.as_ref() == Some(&models[*class].symbol) =>
        {
            let model = models[*class];
            let mut names = BTreeSet::new();
            if value.fields.iter().any(|(key, _)| !names.insert(key)) {
                return Err("duplicate model state field".into());
            }
            // The statically analyzed model rejects observable initializer expressions.
            let order = &records[*class].fields;
            let mut fields = Vec::new();
            for (field, (_, ty)) in model.fields.iter().zip(order) {
                let key = field.validation_alias.as_ref().unwrap_or(&field.name);
                if let Some((_, value)) = value.fields.iter().find(|(name, _)| name == key) {
                    names.remove(key);
                    if constrained(&field.type_ref) {
                        let raw = proof_literal(value)
                            .ok_or("cannot prove constraints on a nonliteral model state field")?;
                        super::binding::prove_state_field(&field.type_ref, &raw, &field.source)?;
                    }
                    fields.push(recipe(value, ty, live, models, records, module)?);
                } else {
                    let default = field
                        .default
                        .as_ref()
                        .ok_or("required model state field is missing")?;
                    fields.push(literal(ty, &default.value)?);
                }
            }
            if !names.is_empty() {
                return Err("unsupported extra model state initializer argument".into());
            }
            Ok(record(*class, fields))
        }
        _ => Err("state initialization recipe and Native layout disagree".into()),
    }
}

fn make_storage(
    name: &str,
    steps: &[&StateInitialization],
    ids: &BTreeMap<&Symbol, usize>,
    records: &mut Vec<hir::Record>,
) -> Result<Option<usize>, String> {
    if steps.is_empty() {
        return Ok(None);
    }
    let fields = steps
        .iter()
        .map(|step| {
            let ty = step.type_ref.as_ref().ok_or_else(|| {
                format!("{}: shared state type is unresolved", step.symbol.source)
            })?;
            materialize::lower_type(ty, ids, &step.symbol.source)
                .map(|ty| (step.symbol.name.clone(), ty))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let params = fields.iter().map(|(_, ty)| ty.clone()).collect();
    let initializers = (0..fields.len())
        .map(|index| (index, hir::FieldInit::Param(index)))
        .collect();
    let index = records.len();
    records.push(hir::Record {
        name: name.into(),
        fields,
        params,
        initializers,
    });
    Ok(Some(index))
}

fn factory(
    name: &str,
    class: usize,
    steps: &[&StateInitialization],
    module: Option<usize>,
    module_steps: &[&StateInitialization],
    models: &[&Model],
    records: &[hir::Record],
) -> Result<hir::Function, String> {
    let params = module.into_iter().map(Ty::Record).collect::<Vec<_>>();
    let mut locals = params.clone();
    let mut live = module_steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            (
                &step.symbol,
                Binding::ModuleField(index, records[module.unwrap()].params[index].clone()),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut body = Vec::new();
    let mut values = Vec::new();
    for (step, ty) in steps.iter().zip(&records[class].params) {
        let initialized = recipe(&step.initial, ty, &live, models, records, module)
            .map_err(|error| format!("{}: {error}", step.symbol.source))?;
        let local = hir::LocalId(locals.len());
        locals.push(ty.clone());
        body.push(hir::Statement::Assign(local, initialized));
        live.insert(&step.symbol, Binding::Local(local, ty.clone()));
        values.push(expr(ty.clone(), hir::Expr::Read(local)));
    }
    body.push(hir::Statement::Return(record(class, values)));
    Ok(hir::Function {
        name: name.into(),
        params,
        result: Ty::Record(class),
        locals,
        body,
        recurrent_records: Vec::new(),
    })
}

pub(super) fn program(service: &Service) -> Result<StateProgram<'_>, String> {
    let state = &service.state;
    if let Some(symbol) = state.unresolved.first() {
        return Err(format!(
            "{}: shared state type is unresolved",
            symbol.source
        ));
    }
    let (modules, applications): (Vec<_>, Vec<_>) = state
        .initialization
        .iter()
        .partition(|step| step.lifetime == StateLifetime::Module);
    let reversed = |steps: &[&StateInitialization], symbols: &[Symbol]| {
        steps.iter().rev().map(|step| &step.symbol).eq(symbols)
    };
    if !reversed(&modules, &state.module_shutdown)
        || !reversed(&applications, &state.application_shutdown)
        || !state
            .initialization
            .iter()
            .rev()
            .map(|step| &step.symbol)
            .eq(&state.cleanup)
    {
        return Err("state cleanup order disagrees with initialization".into());
    }
    let models = materialize::constructors_in_order(&service.models)?;
    let ids = models
        .iter()
        .enumerate()
        .map(|(index, model)| (&model.symbol, index))
        .collect();
    let mut records = models
        .iter()
        .enumerate()
        .map(|(index, model)| {
            materialize::record_layout(model, &ids, format!("_ServiceModel{index}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let module_class = make_storage("_ServiceModuleState", &modules, &ids, &mut records)?;
    let application_class = make_storage(
        "_ServiceApplicationState",
        &applications,
        &ids,
        &mut records,
    )?;
    let mut functions = Vec::new();
    if let Some(class) = module_class {
        functions.push(factory(
            MODULE_FACTORY,
            class,
            &modules,
            None,
            &[],
            &models,
            &records,
        )?);
    }
    if let Some(class) = application_class {
        functions.push(factory(
            APP_FACTORY,
            class,
            &applications,
            module_class,
            &modules,
            &models,
            &records,
        )?);
    }
    let slots = [
        (StateLifetime::Module, modules.as_slice()),
        (StateLifetime::Application, applications.as_slice()),
    ]
    .into_iter()
    .flat_map(|(scope, steps)| {
        steps
            .iter()
            .enumerate()
            .map(move |(index, step)| (&step.symbol, (scope, index)))
    })
    .collect();
    let classes = Classes {
        module: module_class,
        application: application_class,
    };
    Ok(StateProgram {
        symbols: models.iter().map(|model| &model.symbol).collect(),
        records,
        functions,
        classes,
        slots,
    })
}

pub fn lower(service: &Service) -> Result<Factories, String> {
    let StateProgram {
        records,
        functions,
        classes,
        ..
    } = program(service)?;
    let roots = classes.exports().collect::<Vec<_>>();
    let entry = hir::Function {
        name: "<module>".into(),
        params: Vec::new(),
        result: Ty::None,
        locals: Vec::new(),
        body: vec![hir::Statement::Return(constant(hir::Constant::None))],
        recurrent_records: Vec::new(),
    };
    let verified = super::super::lower_with_exports(
        hir::Program {
            language: Language::Native,
            functions,
            records,
            entry,
        },
        &roots,
    )
    .map_err(|error| error.to_string())?;
    Ok(Factories {
        verified,
        module_class: classes.module,
        application_class: classes.application,
    })
}
