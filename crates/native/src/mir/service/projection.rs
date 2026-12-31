//! Lower bounded model responses to a verified record and Native JSON encode.

use crate::hir::service::{Model, Response, Symbol};
use crate::hir::{self, CallArguments, Expr, Expression, FieldInit, LocalId, Record, Statement};
use crate::{ListElement, SemanticType as Ty};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn lower(
    body: &mut Vec<Statement>,
    locals: &mut Vec<Ty>,
    value: Expression,
    response: &Response,
    models: &BTreeMap<&Symbol, usize>,
    schemas: &[&Model],
    records: &mut Vec<Record>,
) -> Result<Ty, String> {
    let fail = |reason| format!("{}: {reason}", response.endpoint.source);
    if let Some(Ty::Record(class)) = value.ty.optional_payload() {
        if !matches!(response.status, 200 | 201) { return Err(fail("optional model requires a response body")); }
        let (class, span) = (*class, value.span);
        let local = LocalId(locals.len());
        let optional = value.ty.clone();
        locals.push(optional.clone());
        body.push(Statement::Assign(local, value));
        let mut schema = response.clone();
        if let Some(ref ty) = response.schema {
            if ty.kind != "optional" || ty.arguments.len() != 1 {
                return Err(fail("optional model requires a compatible response schema"));
            }
            schema.schema = Some(ty.arguments[0].clone());
        }
        let guard = usize::MAX;
        let condition = Expression {
            ty: Ty::Bool, span, kind: Expr::OptionalTest {
                value: Box::new(Expression { ty: optional, span, kind: Expr::Read(local) }),
                invert: false, guard: Some(guard),
            },
        };
        let mut present = Vec::new();
        lower(&mut present, locals, Expression {
            ty: Ty::Record(class), span, kind: Expr::OptionalNarrowed(guard),
        }, &schema, models, schemas, records)?;
        body.push(Statement::If { condition, yes: present, no: vec![Statement::Return(Expression {
            ty: Ty::Bytes, span, kind: Expr::Bytes(b"null".to_vec()),
        })] });
        return Ok(Ty::Bytes);
    }
    let Ty::Record(source) = value.ty else {
        if value.ty == Ty::Bytes
            && response.schema.is_none()
            && matches!(response.status, 200 | 201)
        {
            body.push(Statement::Return(value));
            return Ok(Ty::Bytes);
        }
        let output = match value.ty {
            Ty::Str
                if response
                    .schema
                    .as_ref()
                    .is_none_or(|schema| schema.kind == "str" && schema.constraints.is_empty()) =>
            {
                Some(hir::JsonOutput::String)
            }
            Ty::List(ListElement::Record(class))
                if response.schema.is_none()
                    && schemas[class]
                        .fields
                        .iter()
                        .all(|field| !field.exclude && field.serialization_alias.is_none())
                    && hir::json_output_shape(records, class).is_some() =>
            {
                Some(hir::JsonOutput::RecordList(class))
            }
            _ => None,
        };
        if let Some(output) = output {
            if !matches!(response.status, 200 | 201) {
                return Err(fail("Native JSON result requires a body-bearing response"));
            }
            body.push(Statement::Return(Expression {
                ty: Ty::Bytes,
                span: value.span,
                kind: Expr::JsonEncode(Box::new(value), output),
            }));
            return Ok(Ty::Bytes);
        }
        let ty = value.ty.clone();
        if !matches!(ty, Ty::Int | Ty::Bool | Ty::Float | Ty::None) {
            return Err(format!(
                "{}: unsupported Native response layout",
                response.endpoint.source
            ));
        }
        if let Some(schema) = &response.schema
            && (super::scalar(&schema.kind).as_ref() != Some(&ty) || !schema.constraints.is_empty())
        {
            return Err(fail(
                "Native scalar return requires an equivalent response schema",
            ));
        }
        body.push(Statement::Return(value));
        return Ok(ty);
    };
    let target = match &response.schema {
        None => source,
        Some(schema) if schema.kind == "model" => *schema
            .declaration
            .as_ref()
            .and_then(|symbol| models.get(symbol))
            .ok_or_else(|| fail("unresolved Native response model"))?,
        Some(schema)
            if schema.kind == "generic"
                && schema.name.as_deref() == Some("dict")
                && schemas.get(source).is_none()
                && let [key, value] = schema.arguments.as_slice()
                && key.kind == "str"
                && key.constraints.is_empty()
                && value.constraints.is_empty()
                && super::scalar(&value.kind).is_some_and(|ty| {
                    records[source].fields.iter().all(|(_, field)| *field == ty)
                }) =>
        {
            source
        }
        _ => return Err(fail("record return requires a model response schema")),
    };
    if !matches!(response.status, 200 | 201) {
        return Err(fail("record return requires a body-bearing response"));
    }
    let span = value.span;
    let result = LocalId(locals.len());
    locals.push(Ty::Record(source));
    body.push(Statement::Assign(result, value));
    // A fixed object missing an unaliased required field always fails
    // the response contract. Evaluate the original endpoint exactly once,
    // then take the generated failure and cleanup edge before publication.
    if schemas.get(source).is_none()
        && schemas.get(target).is_some_and(|model| {
            model.fields.iter().any(|field| {
                field.required
                    && field.alias.is_none()
                    && field.validation_alias.is_none()
                    && records[source].fields.iter().all(|(name, _)| *name != field.name)
            })
        })
    {
        body.push(Statement::Raise {
            fault: hir::Fault::Value,
            span,
            message: None,
        });
        return Ok(Ty::None);
    }
    let source_value = Expression {
        ty: Ty::Record(source),
        span,
        kind: Expr::Read(result),
    };
    let projected =
        record(source_value, target, response.by_alias, schemas, records).map_err(fail)?;
    let Ty::Record(class) = projected.ty else {
        unreachable!("projected response record")
    };
    if hir::json_output_shape(records, class).is_none() {
        return Err(fail(
            "response record exceeds the bounded Native JSON schema",
        ));
    }
    body.push(Statement::Return(Expression {
        ty: Ty::Bytes,
        span,
        kind: Expr::JsonEncode(Box::new(projected), hir::JsonOutput::Record(class)),
    }));
    Ok(Ty::Bytes)
}

fn record(
    input: Expression,
    target: usize,
    by_alias: bool,
    schemas: &[&Model],
    records: &mut Vec<Record>,
) -> Result<Expression, &'static str> {
    let Ty::Record(source) = input.ty else {
        unreachable!("typed response record")
    };
    let model = schemas.get(target);
    let from_object = schemas.get(source).is_none();
    if from_object && model.is_some_and(|model| model.extra == "forbid") {
        return Err("Native response object requires extra-field validation");
    }
    let mut fields = Vec::new();
    let mut values = Vec::new();
    let mut names = BTreeSet::new();
    for target_index in 0..records[target].fields.len() {
        let (name, target_type) = records[target].fields[target_index].clone();
        let field = model.map(|model| &model.fields[target_index]);
        let source_name = field
            .filter(|_| source != target)
            .and_then(|field| field.validation_alias.as_ref())
            .unwrap_or(&name);
        let source_index = records[source]
            .fields
            .iter()
            .position(|(name, _)| name == source_name)
            .ok_or("response model requires a field absent from the returned record")?;
        let source_type = records[source].fields[source_index].1.clone();
        // Cross-model projection needs a proof for validation even for excluded
        // fields. Reject cases that would require coercion or a runtime check.
        if source != target && field.is_some_and(|field| !field.type_ref.constraints.is_empty()) {
            return Err("response field constraint requires Native response validation");
        }
        let selected = Expression {
            ty: source_type.clone(),
            span: input.span,
            kind: Expr::Field(Box::new(input.clone()), source_index),
        };
        let projected = match (source_type, target_type) {
            (Ty::Record(_), Ty::Record(child)) => {
                record(selected, child, by_alias, schemas, records)?
            }
            (from, to)
                if from == to
                    && matches!(
                        to.optional_payload().unwrap_or(&to),
                        Ty::Int
                            | Ty::Str
                            | Ty::Bool
                            | Ty::Float
                            | Ty::List(ListElement::Int | ListElement::Bool)
                    ) =>
            {
                selected
            }
            _ => return Err("response field requires a different Native JSON layout"),
        };
        if field.is_some_and(|field| field.exclude) {
            continue;
        }
        let serialized = field
            .filter(|_| by_alias)
            .and_then(|field| field.serialization_alias.as_ref())
            .unwrap_or(&name);
        if !names.insert(serialized.clone()) {
            return Err("duplicate serialized field name in Native response model");
        }
        fields.push((serialized.clone(), projected.ty.clone()));
        values.push(projected);
    }
    let class = records.len();
    let params = fields.iter().map(|(_, ty)| ty.clone()).collect();
    let initializers = (0..fields.len())
        .map(|index| (index, FieldInit::Param(index)))
        .collect();
    records.push(Record {
        name: format!("<response:{class}>"),
        fields,
        params,
        initializers,
    });
    Ok(Expression {
        ty: Ty::Record(class),
        span: input.span,
        kind: Expr::Record {
            class,
            args: CallArguments {
                parameter_order: Some((0..values.len()).collect()),
                source_order: values,
            },
        },
    })
}
