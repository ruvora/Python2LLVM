//! Discover framework registrations and lower closed record projections. Route
//! discovery provides candidates. Runtime configuration and adapter semantics
//! must be proved before any candidate can be installed in a server.

use crate::compat_codegen::CompatProgram;
use crate::compat_imports::SourceOrigin;
use rustpython_parser::ast::{self as p, Ranged};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub fn inspect(program: &CompatProgram) -> Value {
    let mut routes = Vec::new();
    if let Some(graph) = &program.graph {
        for module in &graph.modules {
            if module.origin == SourceOrigin::Project {
                let adapter = FastApiBindings::discover(&module.body);
                let types = TypeHints::discover(&module.body);
                collect_routes(
                    &module.body,
                    &adapter,
                    &types,
                    &module.name,
                    &module.source,
                    &mut routes,
                );
            }
        }
    } else {
        let adapter = FastApiBindings::discover(&program.body);
        let types = TypeHints::discover(&program.body);
        collect_routes(
            &program.body,
            &adapter,
            &types,
            &program.filename,
            &program.source,
            &mut routes,
        );
    }
    json!({"schema_version": 1, "routes": routes})
}

/// Resolve source hints only. These can name descriptors or classes that are
/// rebound during initialization, so no field layout is implied.
#[derive(Default)]
struct TypeHints<'a>(BTreeMap<&'a str, BTreeMap<&'a str, &'a p::Expr>>);

impl<'a> TypeHints<'a> {
    fn discover(suite: &'a [p::Stmt]) -> Self {
        let records = suite
            .iter()
            .filter_map(|statement| {
                let p::Stmt::ClassDef(class) = statement else {
                    return None;
                };
                let fields = class
                    .body
                    .iter()
                    .filter_map(|statement| {
                        let p::Stmt::AnnAssign(field) = statement else {
                            return None;
                        };
                        let p::Expr::Name(name) = field.target.as_ref() else {
                            return None;
                        };
                        Some((name.id.as_str(), field.annotation.as_ref()))
                    })
                    .collect();
                Some((class.name.as_str(), fields))
            })
            .collect();
        Self(records)
    }

    fn resolve(&self, mut hint: &'a p::Expr, fields: &[&str]) -> Option<&'a p::Expr> {
        for field in fields {
            let p::Expr::Name(class) = hint else {
                return None;
            };
            hint = self.0.get(class.id.as_str())?.get(field)?;
        }
        Some(hint)
    }
}

/// Only the adapter interprets framework registration syntax. A discovered
/// decorator is a source hint, including when receiver bindings get replaced.
#[derive(Default)]
struct FastApiBindings {
    constructors: BTreeSet<String>,
}

impl FastApiBindings {
    fn discover(suite: &[p::Stmt]) -> Self {
        let mut adapter = Self::default();
        for statement in suite {
            let p::Stmt::ImportFrom(import) = statement else {
                continue;
            };
            if import.level.is_some_and(|level| level.to_u32() != 0)
                || import.module.as_ref().map(|name| name.as_str()) != Some("fastapi")
            {
                continue;
            }
            adapter
                .constructors
                .extend(import.names.iter().filter_map(|alias| {
                    matches!(alias.name.as_str(), "FastAPI" | "APIRouter")
                        .then(|| alias.asname.as_ref().unwrap_or(&alias.name).to_string())
                }));
        }
        adapter
    }

    fn receivers<'a>(&self, suite: &'a [p::Stmt]) -> BTreeMap<&'a str, &'a str> {
        suite
            .iter()
            .filter_map(|statement| {
                let p::Stmt::Assign(assign) = statement else {
                    return None;
                };
                let [p::Expr::Name(receiver)] = assign.targets.as_slice() else {
                    return None;
                };
                let p::Expr::Call(constructor) = assign.value.as_ref() else {
                    return None;
                };
                let p::Expr::Name(class) = constructor.func.as_ref() else {
                    return None;
                };
                if !self.constructors.contains(class.id.as_str()) {
                    return None;
                }
                let prefix = match constructor
                    .keywords
                    .iter()
                    .find(|word| word.arg.as_ref().is_some_and(|n| n.as_str() == "prefix"))
                {
                    Some(word) => string(&word.value)?,
                    None => "",
                };
                Some((receiver.id.as_str(), prefix))
            })
            .collect()
    }
}

fn collect_routes(
    suite: &[p::Stmt],
    adapter: &FastApiBindings,
    types: &TypeHints<'_>,
    scope: &str,
    source: &str,
    routes: &mut Vec<Value>,
) {
    let receivers = adapter.receivers(suite);
    let middleware = source_middleware(suite, &receivers, scope);
    for statement in suite {
        let (name, body, arguments, decorators) = match statement {
            p::Stmt::FunctionDef(node) => {
                (&node.name, &node.body, &node.args, &node.decorator_list)
            }
            p::Stmt::AsyncFunctionDef(node) => {
                (&node.name, &node.body, &node.args, &node.decorator_list)
            }
            _ => continue,
        };
        let qualified = format!("{scope}.{name}");
        for expression in decorators {
            let Some((method, path)) = route_hint(expression, &receivers) else {
                continue;
            };
            let response = match expression {
                p::Expr::Call(call) => call
                    .keywords
                    .iter()
                    .find(|keyword| {
                        keyword
                            .arg
                            .as_ref()
                            .is_some_and(|key| key.as_str() == "response_model")
                    })
                    .and_then(|keyword| source_text(source, &keyword.value)),
                _ => None,
            };
            let projection = RecordProjection::analyze(arguments, body, source, types);
            let (handler, unsupported) = match projection {
                Ok(plan) => (Some(plan.json()), None),
                Err(reason) => (None, Some(reason)),
            };
            let binding_slots = handler
                .as_ref()
                .and_then(|value| value["inputs"].as_array())
                .map_or(0, Vec::len);
            let field_reads = handler
                .as_ref()
                .and_then(|value| value["inputs"].as_array())
                .map_or(0, |inputs| {
                    inputs
                        .iter()
                        .filter(|input| {
                            input["field_path"]
                                .as_array()
                                .is_some_and(|fields| !fields.is_empty())
                        })
                        .count()
                });
            routes.push(json!({
                "adapter": "fastapi", "source_function": qualified,
                "method": method, "path_hint": path,
                "registration_offset": u32::from(expression.start()),
                "response_model": response,
                "status": "requires-compatibility",
                "unproved": ["initialized router identity and routing order", "middleware and dependency effects",
                    "input validation and native field ownership", "error and response serialization"],
                "stages": {
                    "routing": {"status": "unverified-registration", "receiver": registration_receiver(expression, &receivers).map(|(receiver, _)| receiver)},
                    "middleware": {"status": "unverified-effects", "source_callbacks_in_scope": middleware},
                    "request_binding": {"status": "no-native-binding", "projection_slots": binding_slots, "field_reads_without_layout_proof": field_reads},
                    "handler": {"status": if handler.is_some() {"projection-only"} else {"unsupported"}},
                    "response": {"status": "no-native-serialization", "response_model_hint": response},
                    "installation": {"status": "no-generated-installation"},
                },
                "handler_projection": handler, "unsupported_handler": unsupported,
            }));
        }
        collect_routes(body, adapter, types, &qualified, source, routes);
    }
}

fn source_middleware(
    suite: &[p::Stmt],
    receivers: &BTreeMap<&str, &str>,
    scope: &str,
) -> Vec<String> {
    suite
        .iter()
        .filter_map(|statement| {
            let (name, decorators) = match statement {
                p::Stmt::FunctionDef(node) => (&node.name, &node.decorator_list),
                p::Stmt::AsyncFunctionDef(node) => (&node.name, &node.decorator_list),
                _ => return None,
            };
            decorators
                .iter()
                .any(|decorator| {
                    matches!(
                        registration_receiver(decorator, receivers),
                        Some((_, "middleware"))
                    )
                })
                .then(|| format!("{scope}.{name}"))
        })
        .collect()
}

fn registration_receiver<'a>(
    expression: &'a p::Expr,
    receivers: &BTreeMap<&str, &str>,
) -> Option<(&'a str, &'a str)> {
    let p::Expr::Call(call) = expression else {
        return None;
    };
    let p::Expr::Attribute(attribute) = call.func.as_ref() else {
        return None;
    };
    let p::Expr::Name(receiver) = attribute.value.as_ref() else {
        return None;
    };
    let receiver = receiver.id.as_str();
    receivers
        .contains_key(receiver)
        .then_some((receiver, attribute.attr.as_str()))
}

fn route_hint(
    expression: &p::Expr,
    receivers: &BTreeMap<&str, &str>,
) -> Option<(&'static str, String)> {
    let p::Expr::Call(call) = expression else {
        return None;
    };
    let (receiver, operation) = registration_receiver(expression, receivers)?;
    let prefix = receivers[receiver];
    let method = match operation {
        "get" => "GET",
        "post" => "POST",
        "put" => "PUT",
        "patch" => "PATCH",
        "delete" => "DELETE",
        "options" => "OPTIONS",
        "head" => "HEAD",
        "trace" => "TRACE",
        _ => return None,
    };
    Some((method, format!("{prefix}{}", string(call.args.first()?)?)))
}

fn source_text<'a>(source: &'a str, expr: &p::Expr) -> Option<&'a str> {
    source.get(u32::from(expr.start()) as usize..u32::from(expr.end()) as usize)
}

fn string(expr: &p::Expr) -> Option<&str> {
    let p::Expr::Constant(value) = expr else {
        return None;
    };
    let p::Constant::Str(text) = &value.value else {
        return None;
    };
    Some(text)
}

struct Input<'a> {
    parameter: &'a str,
    annotation: Option<&'a str>,
    value_type: Option<&'a str>,
    fields: Vec<&'a str>,
}

enum Expr<'a> {
    Argument(usize),
    String(&'a str),
    Boolean(bool),
    None,
}

struct RecordProjection<'a> {
    inputs: Vec<Input<'a>>,
    outputs: Vec<(&'a str, Expr<'a>)>,
}

impl<'a> RecordProjection<'a> {
    fn analyze(
        arguments: &'a p::Arguments,
        body: &'a [p::Stmt],
        source: &'a str,
        types: &TypeHints<'a>,
    ) -> Result<Self, &'static str> {
        if arguments.vararg.is_some() || arguments.kwarg.is_some() {
            return Err("variadic signature requires the dynamic binder");
        }
        let [p::Stmt::Return(ret)] = body else {
            return Err("handler has unsupported statements or effects");
        };
        let Some(p::Expr::Dict(record)) = ret.value.as_deref() else {
            return Err("handler does not return a record literal");
        };
        let parameters = arguments
            .posonlyargs
            .iter()
            .chain(&arguments.args)
            .chain(&arguments.kwonlyargs)
            .map(|arg| (arg.def.arg.as_str(), arg.def.annotation.as_deref()))
            .collect::<BTreeMap<_, _>>();
        let mut plan = Self {
            inputs: Vec::new(),
            outputs: Vec::new(),
        };
        let mut keys = BTreeSet::new();
        for (key, value) in record.keys.iter().zip(&record.values) {
            let key = key
                .as_ref()
                .and_then(string)
                .ok_or("record key must be a literal string")?;
            if !keys.insert(key) {
                return Err("duplicate record key requires Python evaluation");
            }
            let expression = match value {
                p::Expr::Constant(constant) => match &constant.value {
                    p::Constant::Str(text) => Expr::String(text),
                    p::Constant::Bool(value) => Expr::Boolean(*value),
                    p::Constant::None => Expr::None,
                    _ => return Err("literal does not have a native representation in this pass"),
                },
                value => {
                    let mut fields = Vec::new();
                    let parameter = field_path(value, &mut fields)
                        .ok_or("record value may call Python or escape the region")?;
                    let hint = *parameters
                        .get(parameter)
                        .ok_or("record value refers to a free or global name")?;
                    let annotation = hint.and_then(|value| source_text(source, value));
                    let value_type = hint
                        .and_then(|value| types.resolve(value, &fields))
                        .and_then(|value| source_text(source, value));
                    let index = plan.inputs.len();
                    // Keep separate reads in source order. Their proof is a
                    // prerequisite for any slot reuse by a later lowering pass.
                    plan.inputs.push(Input {
                        parameter,
                        annotation,
                        value_type,
                        fields,
                    });
                    Expr::Argument(index)
                }
            };
            plan.outputs.push((key, expression));
        }
        Ok(plan)
    }

    fn json(&self) -> Value {
        let layout = crate::semantic_ir::records::RecordLayout::ordered(
            self.outputs.iter().map(|(field, _)| (*field).to_owned()).collect(),
        ).expect("projection already rejects duplicate fields");
        let inputs: Vec<_> = self.inputs.iter().enumerate().map(|(slot, value)| json!({
            "slot": slot, "parameter": value.parameter, "annotation_hint": value.annotation,
            "value_type_hint": value.value_type,
            "field_path": value.fields, "required_proof": if value.fields.is_empty() {"native binding"} else {"fixed native field access"},
        })).collect();
        let outputs: Vec<_> = self
            .outputs
            .iter()
            .map(|(key, expr)| {
                let value = match expr {
                    Expr::Argument(slot) => json!({"slot": slot}),
                    Expr::String(text) => json!({"literal": text}),
                    Expr::Boolean(value) => json!({"literal": value}),
                    Expr::None => json!({"literal": null}),
                };
                json!({"key": key, "value": value})
            })
            .collect();
        json!({"inputs": inputs, "outputs": outputs, "record_layout": layout.fields, "rust": self.rust()})
    }

    fn rust(&self) -> String {
        let generics = (0..self.inputs.len())
            .map(|n| format!("T{n}"))
            .collect::<Vec<_>>()
            .join(", ");
        let generics = if generics.is_empty() {
            String::new()
        } else {
            format!("<{generics}>")
        };
        let input_types = (0..self.inputs.len())
            .map(|n| format!("T{n},"))
            .collect::<Vec<_>>()
            .join(" ");
        let arguments = (0..self.inputs.len())
            .map(|n| format!("arg{n},"))
            .collect::<Vec<_>>()
            .join(" ");
        let mut types = Vec::new();
        let mut values = Vec::new();
        for (key, expr) in &self.outputs {
            let (ty, value) = match expr {
                Expr::Argument(index) => (format!("T{index}"), format!("arg{index}")),
                Expr::String(text) => ("&'static str".into(), format!("{text:?}")),
                Expr::Boolean(value) => ("bool".into(), value.to_string()),
                Expr::None => ("()".into(), "()".into()),
            };
            types.push(format!("(&'static str, {ty}),"));
            values.push(format!("({key:?}, {value}),"));
        }
        format!(
            "pub fn project_record{generics}(frame: pyrustc_web_runtime::NativeCallFrame<'_, ({input_types})>) -> ({}) {{\n    let ({arguments}) = frame.args;\n    ({})\n}}\n",
            types.join(" "),
            values.join(" ")
        )
    }
}

fn field_path<'a>(expr: &'a p::Expr, fields: &mut Vec<&'a str>) -> Option<&'a str> {
    match expr {
        p::Expr::Name(value) => Some(value.id.as_str()),
        p::Expr::Attribute(value) => {
            let base = field_path(&value.value, fields)?;
            fields.push(value.attr.as_str());
            Some(base)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspect_source(source: &str) -> Value {
        let filename = "example.py";
        let parsed = crate::compat_parser::parse_suite(source, filename).unwrap();
        inspect(&CompatProgram {
            source: source.into(),
            filename: filename.into(),
            body: parsed.body,
            templates: parsed.templates,
            graph: None,
        })
    }

    #[test]
    fn discovers_aliased_registration_and_preserves_ordered_field_reads() {
        let source = r#"
from fastapi import APIRouter as Router, FastAPI

class Part:
    title: str

class Entry:
    part: Part

router = Router(prefix='/sample')
app = FastAPI()

@app.middleware('http')
async def local_middleware(request, call_next):
    return await call_next(request)

@router.patch('/{key}')
async def update(key: int, row: Entry):
    return {'first': row.part.title, 'key': key, 'last': row.part.title, 'ok': True}
"#;
        let report = inspect_source(source);
        let route = &report["routes"][0];
        let projection = &route["handler_projection"];
        assert_eq!(route["method"], "PATCH");
        assert_eq!(route["path_hint"], "/sample/{key}");
        assert_eq!(route["status"], "requires-compatibility");
        assert_eq!(
            route["stages"]["middleware"]["source_callbacks_in_scope"],
            json!(["example.py.local_middleware"])
        );
        assert_eq!(
            route["stages"]["request_binding"]["field_reads_without_layout_proof"],
            2
        );
        assert_eq!(route["stages"]["handler"]["status"], "projection-only");
        assert_eq!(
            projection["inputs"][0]["field_path"],
            json!(["part", "title"])
        );
        assert_eq!(projection["inputs"][0]["value_type_hint"], "str");
        assert_eq!(
            projection["inputs"][2]["field_path"],
            json!(["part", "title"])
        );
        assert_eq!(projection["outputs"][2]["value"]["slot"], 2);
        assert!(
            projection["rust"]
                .as_str()
                .unwrap()
                .contains("NativeCallFrame")
        );
    }

    #[test]
    fn leaves_dynamic_calls_and_duplicate_keys_on_the_compatibility_path() {
        let source = r#"
from fastapi import FastAPI

app = FastAPI()

@app.post('/dynamic')
def dynamic(value: str):
    return {'answer': value.strip()}

@app.post('/duplicate')
def duplicate(value: str):
    return {'answer': value, 'answer': 'overwritten'}
"#;
        let report = inspect_source(source);
        let routes = report["routes"].as_array().unwrap();
        assert_eq!(routes.len(), 2);
        assert!(
            routes
                .iter()
                .all(|route| route["handler_projection"].is_null())
        );
    }
}
