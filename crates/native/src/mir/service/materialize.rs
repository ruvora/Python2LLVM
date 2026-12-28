//! Native layout and construction adapters for already validated body fields.

use super::super::VerifiedMir;
use crate::hir::service::{Location, Model, Symbol, TypeRef};
use crate::{DictValue, Language, ListElement, SemanticType as Ty, Span, hir, mir};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn lower_type(
    ty: &TypeRef,
    ids: &BTreeMap<&Symbol, usize>,
    site: &Location,
) -> Result<Ty, String> {
    let unsupported = || format!("{site}: request field has no current Native storage layout");
    let ty = match (ty.kind.as_str(), ty.arguments.as_slice()) {
        ("bool", []) => Ty::Bool,
        ("i64", []) => Ty::Int,
        ("f64", []) => Ty::Float,
        ("str", []) => Ty::Str,
        ("optional", [inner]) => Ty::Optional(Box::new(lower_type(inner, ids, site)?)),
        ("list", [item]) => {
            Ty::List(ListElement::from_type(&lower_type(item, ids, site)?).ok_or_else(unsupported)?)
        }
        ("generic", [key, value]) if ty.name.as_deref() == Some("dict") => {
            let key = lower_type(key, ids, site)?;
            let value = lower_type(value, ids, site)?;
            Ty::Dict(
                DictValue::from_type(&value)
                    .and_then(|layout| layout.with_key(&key))
                    .ok_or_else(unsupported)?,
            )
        }
        ("model", []) => Ty::Record(
            *ty.declaration
                .as_ref()
                .and_then(|model| ids.get(model))
                .ok_or_else(unsupported)?,
        ),
        _ => return Err(unsupported()),
    };
    Ok(ty)
}

fn model_references(ty: &TypeRef, references: &mut BTreeSet<Symbol>) {
    if let Some(symbol) = &ty.declaration {
        references.insert(symbol.clone());
    }
    for argument in &ty.arguments {
        model_references(argument, references);
    }
}

pub(super) fn constructors_in_order(models: &[Model]) -> Result<Vec<&Model>, String> {
    let mut pending: Vec<_> = models
        .iter()
        .map(|model| {
            let mut references = BTreeSet::new();
            for field in &model.fields {
                model_references(&field.type_ref, &mut references);
            }
            (model, references)
        })
        .collect();
    let mut constructors = Vec::with_capacity(models.len());
    let mut built = BTreeSet::new();
    while !pending.is_empty() {
        let next = pending
            .iter()
            .position(|(_, references)| references.is_subset(&built))
            .ok_or_else(|| {
                format!(
                    "{}: unresolved or recursive request model layout",
                    pending[0].0.symbol.source
                )
            })?;
        let (model, _) = pending.remove(next);
        built.insert(model.symbol.clone());
        constructors.push(model);
    }
    Ok(constructors)
}

pub(super) fn record_layout(
    model: &Model,
    ids: &BTreeMap<&Symbol, usize>,
    name: String,
) -> Result<hir::Record, String> {
    let fields = model
        .fields
        .iter()
        .map(|field| {
            lower_type(&field.type_ref, ids, &field.source).map(|ty| (field.name.clone(), ty))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let params = fields.iter().map(|(_, ty)| ty.clone()).collect();
    let initializers = (0..fields.len())
        .map(|index| (index, hir::FieldInit::Param(index)))
        .collect();
    Ok(hir::Record {
        name,
        fields,
        params,
        initializers,
    })
}

pub(super) fn lower(models: &[Model]) -> Result<VerifiedMir, String> {
    let models = constructors_in_order(models)?;
    let ids: BTreeMap<_, _> = models
        .iter()
        .enumerate()
        .map(|(id, model)| (&model.symbol, id))
        .collect();
    let mut records = Vec::with_capacity(models.len());
    let mut functions = Vec::with_capacity(models.len());
    for (class, model) in models.iter().enumerate() {
        let record = record_layout(model, &ids, model.symbol.name.clone())?;
        let params = record.params.clone();
        records.push(record);
        let span = Span(0);
        let result = Ty::Record(class);
        let source_order = params
            .iter()
            .enumerate()
            .map(|(id, ty)| hir::Expression {
                ty: ty.clone(),
                span,
                kind: hir::Expr::Read(hir::LocalId(id)),
            })
            .collect();
        let value = hir::Expression {
            ty: result.clone(),
            span,
            kind: hir::Expr::Record {
                class,
                args: hir::CallArguments {
                    source_order,
                    parameter_order: Some((0..params.len()).collect()),
                },
            },
        };
        functions.push(hir::Function {
            name: format!("<bind:{}>", model.symbol.name),
            params: params.clone(),
            locals: params,
            result,
            body: vec![hir::Statement::Return(value)],
            recurrent_records: Vec::new(),
        });
    }
    let entry = hir::Function {
        name: "<module>".into(),
        params: Vec::new(),
        result: Ty::None,
        locals: Vec::new(),
        body: vec![hir::Statement::Return(hir::Expression {
            ty: Ty::None,
            span: Span(0),
            kind: hir::Expr::Constant(hir::Constant::None),
        })],
        recurrent_records: Vec::new(),
    };
    mir::lower(hir::Program {
        language: Language::Native,
        functions,
        records,
        entry,
    })
    .map_err(|error| error.to_string())
}
