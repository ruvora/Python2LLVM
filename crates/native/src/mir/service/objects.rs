//! Replace proven fixed-field return literals with typed Native records.

use super::materialize;
use crate::hir::{
    self,
    service::{Location, Model, Response, Symbol, TypeRef},
};
use crate::{ListElement, SemanticType as Ty};
use rustpython_parser::ast::{
    self as py, Ranged,
    fold::{self, Fold},
    text_size::TextRange,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn lower(
    body: &mut Vec<py::Stmt>,
    response: &Response,
    ids: &BTreeMap<&Symbol, usize>,
    models: &[Model],
    records: &mut Vec<hir::Record>,
    constructors: &mut BTreeSet<usize>,
) -> Result<Option<usize>, String> {
    let mut shapes = response
        .alternatives
        .iter()
        .map(|alternative| alternative["shape"].get("fields"));
    let Some(Some(fields)) = shapes.next() else {
        return Ok(None);
    };
    if !shapes.all(|shape| shape == Some(fields)) {
        return Ok(None);
    }
    let fail = |reason| format!("{}: {reason}", response.endpoint.source);
    let Value::Array(fields) = fields else {
        return Err(fail("invalid Native response object shape"));
    };
    let names = fields.iter().map(|entry| {
        entry[0]
            .as_str()
            .ok_or_else(|| fail("invalid Native response field"))
    });
    let mut layout = Vec::new();
    let mut discarded = BTreeSet::new();
    let response_model = response.schema.as_ref().and_then(|schema| {
        models
            .iter()
            .find(|model| Some(&model.symbol) == schema.declaration.as_ref())
    });
    for (entry, name) in fields.iter().zip(names) {
        let name = name?;
        if layout.iter().any(|(key, _)| key == name) {
            return Err(fail("duplicate Native response object field"));
        }
        let ty = if entry[1].is_null() {
            // An explicit response field is an expected type. HIR's
            // constructor check must still verify the original expression.
            let model =
                response_model.ok_or_else(|| fail("unresolved Native response field type"))?;
            if let Some(field) = model
                .fields
                .iter()
                .find(|field| field.validation_alias.as_deref().unwrap_or(&field.name) == name)
            {
                materialize::lower_type(&field.type_ref, ids, &field.source)?
            } else if model.extra == "ignore" {
                // Preserve evaluation of an ignored field, even if the planner
                // cannot prove its type. The projected record cannot read it.
                discarded.insert(name.to_owned());
                Ty::Int
            } else {
                return Err(fail("unresolved Native response field type"));
            }
        } else {
            shape_type(&entry[1], ids, response)?
        };
        layout.push((name.to_owned(), ty));
    }
    let class = records.len();
    let name = format!("<service-object:{class}>");
    let mut rewriter = ReturnObject {
        name: &name,
        fields: &layout,
        discarded: &discarded,
    };
    *body = std::mem::take(body)
        .into_iter()
        .map(|statement| rewriter.fold_stmt(statement))
        .collect::<Result<_, _>>()
        .map_err(fail)?;
    records.push(hir::Record {
        name,
        params: layout.iter().map(|(_, ty)| ty.clone()).collect(),
        initializers: (0..layout.len())
            .map(|index| (index, hir::FieldInit::Param(index)))
            .collect(),
        fields: layout,
    });
    constructors.insert(class);
    Ok(Some(class))
}

fn shape_type(
    shape: &Value,
    ids: &BTreeMap<&Symbol, usize>,
    response: &Response,
) -> Result<Ty, String> {
    let fail = || {
        format!(
            "{}: unresolved Native response field type",
            response.endpoint.source
        )
    };
    if let Some(element) = shape.get("element") {
        let ty = shape_type(element, ids, response)?;
        return ListElement::from_type(&ty).map(Ty::List).ok_or_else(fail);
    }
    let ty = serde_json::from_value::<TypeRef>(shape.clone()).map_err(|_| fail())?;
    if ty.kind == "http_json" && response.schema.is_none() {
        return Ok(Ty::Bytes);
    }
    super::scalar(&ty.kind).map_or_else(|| materialize::lower_type(&ty, ids, &response.endpoint.source), Ok)
}

pub(super) fn inferred_type(
    response: &Response,
    ids: &BTreeMap<&Symbol, usize>,
) -> Result<Ty, String> {
    let mut types = response
        .alternatives
        .iter()
        .map(|alternative| shape_type(&alternative["shape"], ids, response));
    let inferred = types.next().transpose()?.ok_or_else(|| {
        format!(
            "{}: empty Native response alternatives",
            response.endpoint.source
        )
    })?;
    for ty in types {
        if ty? != inferred {
            return Err(format!(
                "{}: unresolved Native response alternatives",
                response.endpoint.source
            ));
        }
    }
    Ok(inferred)
}

pub(super) fn lower_alternatives(
    body: &mut Vec<py::Stmt>,
    response: &Response,
    source: &str,
    ids: &BTreeMap<&Symbol, usize>,
    models: &[Model],
    records: &mut Vec<hir::Record>,
    constructors: &mut BTreeSet<usize>,
) -> Result<bool, String> {
    if response.schema.is_some() || response.alternatives.len() < 2 {
        return Ok(false);
    }
    let first = &response.alternatives[0]["shape"];
    if response
        .alternatives
        .iter()
        .all(|alternative| alternative["shape"] == *first)
    {
        return Ok(false);
    }
    let fail = |reason| format!("{}: {reason}", response.endpoint.source);
    let mut sites = BTreeMap::new();
    for alternative in &response.alternatives {
        if alternative["implicit"] != false {
            return Err(fail(
                "Native response alternative requires an explicit return",
            ));
        }
        let site = serde_json::from_value::<Location>(alternative["source"].clone())
            .map_err(|_| fail("invalid Native response source"))?;
        let shape = &alternative["shape"];
        let class = if let Some(fields) = shape.get("fields").and_then(Value::as_array) {
            let class = records.len();
            let mut layout = Vec::new();
            for field in fields {
                let name = field[0]
                    .as_str()
                    .ok_or_else(|| fail("invalid Native response field name"))?;
                let ty = shape_type(&field[1], ids, response)?;
                unprojected_type(&ty, models, ids, records).map_err(fail)?;
                layout.push((name.into(), ty));
            }
            let params = layout.iter().map(|(_, ty)| ty.clone()).collect();
            let initializers = (0..layout.len())
                .map(|index| (index, hir::FieldInit::Param(index)))
                .collect();
            records.push(hir::Record {
                name: format!("<service-object:{class}>"),
                fields: layout,
                params,
                initializers,
            });
            constructors.insert(class);
            Some(class)
        } else {
            let ty = shape_type(shape, ids, response)?;
            unprojected_type(&ty, models, ids, records).map_err(fail)?;
            None
        };
        if site.file != response.endpoint.source.file
            || sites.insert((site.line, site.column), class).is_some()
        {
            return Err(fail("ambiguous Native response source"));
        }
    }
    let mut rewriter = ReturnAlternatives {
        source,
        file: &response.endpoint.source.file,
        sites,
        records,
    };
    *body = std::mem::take(body)
        .into_iter()
        .map(|stmt| rewriter.fold_stmt(stmt))
        .collect::<Result<_, _>>()
        .map_err(fail)?;
    if !rewriter.sites.is_empty() {
        return Err(fail("Native response alternatives disagree with source"));
    }
    Ok(true)
}

fn unprojected_type(
    ty: &Ty,
    models: &[Model],
    ids: &BTreeMap<&Symbol, usize>,
    records: &[hir::Record],
) -> Result<(), &'static str> {
    match ty {
        Ty::Record(class) | Ty::List(ListElement::Record(class)) => {
            let model = models
                .iter()
                .find(|model| ids.get(&model.symbol) == Some(class))
                .ok_or("unresolved model response alternative")?;
            if model
                .fields
                .iter()
                .any(|field| field.exclude || field.serialization_alias.is_some())
            {
                return Err("model response alternative requires field projection");
            }
            for (_, ty) in &records[*class].fields {
                unprojected_type(ty, models, ids, records)?;
            }
            Ok(())
        }
        Ty::Str | Ty::Int | Ty::Float | Ty::Bool => Ok(()),
        _ => Err("Native response alternative has an unsupported layout"),
    }
}

struct ReturnAlternatives<'a> {
    source: &'a str,
    file: &'a str,
    sites: BTreeMap<(usize, usize), Option<usize>>,
    records: &'a [hir::Record],
}

impl Fold<TextRange> for ReturnAlternatives<'_> {
    type TargetU = TextRange;
    type Error = &'static str;
    type UserContext = ();

    fn will_map_user(&mut self, _: &TextRange) {}
    fn map_user(&mut self, range: TextRange, _: ()) -> Result<TextRange, Self::Error> {
        Ok(range)
    }

    fn fold_stmt(&mut self, stmt: py::Stmt) -> Result<py::Stmt, Self::Error> {
        let py::Stmt::Return(mut stmt) = stmt else {
            return fold::fold_stmt(self, stmt);
        };
        let site = super::location_at(self.file, self.source, usize::from(stmt.start()));
        let class = self
            .sites
            .remove(&(site.line, site.column))
            .ok_or("unresolved source return alternative")?;
        if let Some(class) = class {
            let record = &self.records[class];
            let lowered = ReturnObject {
                name: &record.name,
                fields: &record.fields,
                discarded: &BTreeSet::new(),
            }
            .fold_stmt(py::Stmt::Return(stmt))?;
            let py::Stmt::Return(lowered) = lowered else {
                unreachable!("return object")
            };
            stmt = lowered;
        }
        let value = stmt.value.take().ok_or("missing source return value")?;
        stmt.value = Some(Box::new(py::Expr::Call(py::ExprCall {
            range: stmt.range,
            func: Box::new(py::Expr::Name(py::ExprName {
                range: stmt.range,
                id: "<service-json>".into(),
                ctx: py::ExprContext::Load,
            })),
            args: vec![*value],
            keywords: Vec::new(),
        })));
        Ok(py::Stmt::Return(stmt))
    }
}

struct ReturnObject<'a> {
    name: &'a str,
    fields: &'a [(String, Ty)],
    discarded: &'a BTreeSet<String>,
}

impl Fold<TextRange> for ReturnObject<'_> {
    type TargetU = TextRange;
    type Error = &'static str;
    type UserContext = ();

    fn will_map_user(&mut self, _: &TextRange) {}
    fn map_user(&mut self, range: TextRange, _: ()) -> Result<TextRange, Self::Error> {
        Ok(range)
    }

    fn fold_stmt(&mut self, statement: py::Stmt) -> Result<py::Stmt, Self::Error> {
        let py::Stmt::Return(mut statement) = statement else {
            return fold::fold_stmt(self, statement);
        };
        let Some(py::Expr::Dict(object)) = statement.value.take().map(|value| *value) else {
            return Err("Native fixed-field return requires a direct dictionary literal");
        };
        if object.keys.len() != self.fields.len() {
            return Err("Native response source differs from the object shape");
        }
        let keywords = object
            .keys
            .into_iter()
            .zip(object.values)
            .zip(self.fields)
            .map(|((key, value), (field, _))| {
                let Some(py::Expr::Constant(key)) = key else {
                    return Err("Native return object keys must be literals");
                };
                if !matches!(&key.value, py::Constant::Str(key) if key == field) {
                    return Err("Native response field order differs from the object shape");
                }
                let range = value.range();
                let value = if self.discarded.contains(field) {
                    py::Expr::Call(py::ExprCall {
                        range,
                        func: Box::new(py::Expr::Name(py::ExprName {
                            range,
                            id: "<service-discard>".into(),
                            ctx: py::ExprContext::Load,
                        })),
                        args: vec![value],
                        keywords: Vec::new(),
                    })
                } else {
                    value
                };
                Ok(py::Keyword {
                    range,
                    arg: Some(field.as_str().into()),
                    value,
                })
            })
            .collect::<Result<_, _>>()?;
        statement.value = Some(Box::new(py::Expr::Call(py::ExprCall {
            range: object.range,
            func: Box::new(py::Expr::Name(py::ExprName {
                range: object.range,
                id: self.name.into(),
                ctx: py::ExprContext::Load,
            })),
            args: Vec::new(),
            keywords,
        })));
        Ok(py::Stmt::Return(statement))
    }
}
