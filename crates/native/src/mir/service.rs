//! Lower resolved service operations to compiler control flow. Runtime expansion
//! and full ownership verification happen before these operations reach LLVM.

use crate::hir::service::{Action, Flow, FlowKind, Location, Operation, Outcome, Route, Service};
use crate::{CompileOptions, Language, SemanticType, Span, hir, parse_source};
use rustpython_parser::ast::{self as py, Ranged};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub mod binding;
mod middleware;
mod dependencies;
mod request_frame;
pub mod handoff;
mod materialize;
mod objects;
mod projection;
mod source_calls;
pub mod state;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct BlockId(usize);

#[derive(Clone, Copy, Debug, Serialize)]
pub struct CallableId(usize);

#[derive(Debug, Serialize)]
pub struct Block<'a> {
    operation: Operation,
    uses: &'a [String],
    callee: Option<CallableId>,
    edges: Vec<Edge<'a>>,
}

#[derive(Debug, Serialize)]
struct Edge<'a> {
    outcome: Outcome,
    target: Option<BlockId>,
    actions: &'a [Action],
}

#[derive(Debug, Serialize)]
pub struct ControlFlow<'a> {
    entry: BlockId,
    blocks: Vec<Block<'a>>,
}

#[derive(Serialize)]
pub struct RouteMir<'a> {
    endpoint: CallableId,
    dependency_slots: Vec<CallableId>,
    request: ControlFlow<'a>,
    construction: ControlFlow<'a>,
    #[serde(skip)]
    binding: binding::BindingProgram,
}

#[derive(Serialize)]
pub struct ServiceMir<'a> {
    routes: Vec<RouteMir<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    middleware: Option<&'a crate::hir::service::middleware::MiddlewarePlan>,
}

impl ServiceMir<'_> {
    pub fn bind_request(
        &self,
        route: usize,
        request: binding::RequestView<'_>,
    ) -> Result<binding::BoundArguments<'_>, binding::Rejection> {
        let route = self
            .routes
            .get(route)
            .ok_or_else(|| binding::Rejection::unsupported("service route index out of range"))?;
        route.binding.bind(request)
    }
}

pub fn lower_body_materializers(
    service: &Service,
    route: usize,
) -> Result<super::VerifiedMir, String> {
    let route = service
        .routes
        .get(route)
        .ok_or("service route index out of range")?;
    materialize::lower(&route.boundary.body.models)
}

pub(crate) fn verified_middleware(
    service: &Service,
) -> Result<Option<&crate::hir::service::middleware::MiddlewarePlan>, String> {
    if let Some(plan) = &service.middleware {
        middleware::verify(plan)?;
    }
    Ok(service.middleware.as_ref())
}

pub fn lower(service: &Service) -> Result<ServiceMir<'_>, String> {
    let middleware = verified_middleware(service)?;
    let ids: BTreeMap<_, _> = service
        .functions
        .iter()
        .enumerate()
        .map(|(index, function)| (&function.flow.symbol, CallableId(index)))
        .collect();
    let model_ids: BTreeMap<_, _> = service
        .models
        .iter()
        .map(|model| (&model.symbol, model))
        .collect();
    if model_ids.len() != service.models.len() {
        return Err("duplicate service model declaration".into());
    }
    let routes = service
        .routes
        .iter()
        .map(|route| {
            if route
                .boundary
                .body
                .models
                .iter()
                .any(|schema| model_ids.get(&schema.symbol) != Some(&schema))
            {
                return Err(format!(
                    "{}: body schema disagrees with model declaration",
                    route.source
                ));
            }
            let endpoint = ids[&route.boundary.endpoint];
            let dependency_slots = route
                .effects
                .cache
                .slots
                .iter()
                .map(|slot| ids[&slot.key.target])
                .collect();
            let locate = |error| format!("{}: {error}", route.source);
            let request =
                lower_flow(&route.boundary.request, FlowKind::Request, endpoint).map_err(locate)?;
            let construction =
                lower_flow(&route.boundary.construction, FlowKind::Aggregate, endpoint)
                    .map_err(locate)?;
            Ok(RouteMir {
                endpoint,
                dependency_slots,
                request,
                construction,
                binding: binding::BindingProgram::lower(&route.boundary)?,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(ServiceMir { routes, middleware })
}

fn lower_flow(
    flow: &Flow,
    kind: FlowKind,
    endpoint: CallableId,
) -> Result<ControlFlow<'_>, String> {
    if flow.kind != kind {
        return Err("wrong service control flow kind".into());
    }
    let indices: BTreeMap<_, _> = flow
        .steps
        .iter()
        .enumerate()
        .map(|(index, step)| (step.name.as_str(), BlockId(index)))
        .collect();
    if indices.len() != flow.steps.len() {
        return Err("duplicate service block".into());
    }
    let resolve = |name: &str| {
        indices
            .get(name)
            .copied()
            .ok_or_else(|| format!("unknown service block {name}"))
    };
    let entry = resolve(&flow.entry)?;
    let mut blocks = Vec::with_capacity(flow.steps.len());
    let mut calls = 0;
    for step in &flow.steps {
        let aggregate = matches!(
            step.operation,
            Operation::AllocateAggregate | Operation::ConstructMember | Operation::ReturnAggregate
        );
        if step.operation != Operation::CommitMember && aggregate != (kind == FlowKind::Aggregate) {
            return Err(format!(
                "{}: operation belongs to another flow kind",
                step.name
            ));
        }
        let callee = (step.operation == Operation::InvokeEndpoint).then_some(endpoint);
        calls += usize::from(callee.is_some());
        let mut outcomes = BTreeSet::new();
        let mut edges = Vec::with_capacity(step.edges.len());
        for edge in &step.edges {
            if !outcomes.insert(edge.outcome) {
                return Err(format!("{}: duplicate service outcome", step.name));
            }
            edges.push(Edge {
                outcome: edge.outcome,
                target: edge.target.as_deref().map(resolve).transpose()?,
                actions: &edge.actions,
            });
        }
        if edges.is_empty() {
            return Err(format!("{}: service block has no outcomes", step.name));
        }
        blocks.push(Block {
            operation: step.operation,
            uses: &step.uses,
            callee,
            edges,
        });
    }
    if kind == FlowKind::Request && calls != 1 {
        return Err("request needs exactly one endpoint invocation block".into());
    }
    let control = ControlFlow { entry, blocks };
    check_paths(&control, kind)?;
    Ok(control)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Invocation {
    Unbound,
    Bound,
    Invoked,
}

fn check_paths(control: &ControlFlow<'_>, kind: FlowKind) -> Result<(), String> {
    let mut pending = VecDeque::from([(control.entry, Invocation::Unbound)]);
    let mut visited = BTreeSet::new();
    let mut reachable = BTreeSet::new();
    while let Some((id, mut invocation)) = pending.pop_front() {
        if !visited.insert((id, invocation)) {
            continue;
        }
        reachable.insert(id);
        let block = &control.blocks[id.0];
        if block.operation == Operation::BindArguments && invocation != Invocation::Unbound {
            return Err("service arguments can be bound at most once".into());
        }
        if block.operation == Operation::InvokeEndpoint {
            if invocation != Invocation::Bound {
                return Err("endpoint invocation requires newly bound arguments".into());
            }
            invocation = Invocation::Invoked;
        }
        for edge in &block.edges {
            if let Some(target) = edge.target {
                let next =
                    if block.operation == Operation::BindArguments && edge.outcome == Outcome::Ok {
                        Invocation::Bound
                    } else {
                        invocation
                    };
                pending.push_back((target, next));
            } else if edge.outcome == Outcome::Ok {
                let terminal = match kind {
                    FlowKind::Request => Operation::FinishBody,
                    FlowKind::Aggregate => Operation::ReturnAggregate,
                };
                if block.operation != terminal {
                    return Err("successful service flow exits before its completion block".into());
                }
            } else if !matches!(
                edge.outcome,
                Outcome::Failed | Outcome::Cancelled | Outcome::Unsupported
            ) {
                return Err("invalid terminal service outcome".into());
            }
        }
    }
    if reachable.len() != control.blocks.len() {
        return Err("unreachable service block".into());
    }
    Ok(())
}

fn location_at(file: &str, text: &str, offset: usize) -> Location {
    let prefix = &text[..offset];
    Location {
        file: file.into(),
        line: prefix.bytes().filter(|&byte| byte == b'\n').count() + 1,
        column: prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1,
    }
}

fn scalar(kind: &str) -> Option<SemanticType> {
    match kind {
        "i64" => Some(SemanticType::Int),
        "bool" => Some(SemanticType::Bool),
        "f64" => Some(SemanticType::Float),
        "none" => Some(SemanticType::None),
        _ => None,
    }
}

/// Verify the original closed scalar handler and a typed direct-call adapter.
/// The adapter receives already-bound values and has no HTTP/runtime dependency.
pub fn lower_scalar_leaf(service: &Service, index: usize) -> Result<super::VerifiedMir, String> {
    let route = service
        .routes
        .get(index)
        .ok_or("service route index out of range")?;
    let Route {
        boundary, effects, ..
    } = route;
    let endpoint = &boundary.endpoint;
    let location = &endpoint.source;
    let fail = |message| format!("{location}: {message}");
    let signature = effects
        .cache
        .signatures
        .iter()
        .find(|item| &item.symbol == endpoint)
        .ok_or_else(|| fail("missing endpoint signature"))?;
    if signature.asynchronous
        || !effects.serial_sync.contains(endpoint)
        || !effects.cache.uses.is_empty()
        || !effects.reads.is_empty()
        || !effects.writes.is_empty()
        || !effects.obligations.is_empty()
    {
        return Err(fail(
            "scalar leaf requires a closed synchronous endpoint without dependencies or shared effects",
        ));
    }
    let expected_params = binding::BindingProgram::lower(boundary)?
        .scalar_argument_types()
        .filter(|types| types.len() == boundary.arguments.len())
        .ok_or_else(|| fail("scalar leaf requires pre-bound scalar HTTP parameters"))?;
    let expected_result = signature
        .return_type
        .as_ref()
        .and_then(|ty| scalar(&ty.kind))
        .ok_or_else(|| fail("scalar leaf requires an annotated scalar return"))?;
    let name = endpoint
        .name
        .split_once(':')
        .map(|(_, name)| name)
        .ok_or_else(|| fail("invalid endpoint symbol name"))?;
    let text = &service.sources[&location.file];
    let ast =
        parse_source(text, &location.file).map_err(|err| err.located(&location.file, text))?;
    let mut original = ast
        .into_iter()
        .find_map(|statement| {
            let py::Stmt::FunctionDef(definition) = statement else {
                return None;
            };
            (definition.name.as_str() == name
                && location_at(&location.file, text, usize::from(definition.start())) == *location)
                .then_some(definition)
        })
        .ok_or_else(|| fail("endpoint is not a matching top-level source function"))?;
    if original.args.args.len() != boundary.arguments.len()
        || original
            .args
            .args
            .iter()
            .zip(&boundary.arguments)
            .any(|(arg, planned)| arg.def.arg.as_str() != planned.name)
    {
        return Err(fail("endpoint parameters disagree with the service plan"));
    }
    let span = Span(u32::from(original.start()));
    original.decorator_list.clear();
    let mut program = hir::lower(
        &[py::Stmt::FunctionDef(original)],
        CompileOptions {
            language: Language::Native,
            bridge_probe: false,
        },
    )
    .map_err(|err| err.located(&location.file, text))?;
    let (callee, handler) = program
        .functions
        .iter()
        .enumerate()
        .find(|(_, function)| function.name == name)
        .ok_or_else(|| fail("endpoint was not lowered"))?;
    if handler.params != expected_params || handler.result != expected_result {
        return Err(fail("endpoint type disagrees with the service plan"));
    }
    let source_order = expected_params
        .iter()
        .enumerate()
        .map(|(index, ty)| hir::Expression {
            ty: ty.clone(),
            span,
            kind: hir::Expr::Read(hir::LocalId(index)),
        })
        .collect();
    program.functions.push(hir::Function {
        name: format!("<service:{name}>"),
        params: expected_params.clone(),
        locals: expected_params,
        result: expected_result.clone(),
        recurrent_records: Vec::new(),
        body: vec![hir::Statement::Return(hir::Expression {
            ty: expected_result,
            span,
            kind: hir::Expr::Call {
                function: callee,
                args: hir::CallArguments {
                    source_order,
                    parameter_order: Some((0..boundary.arguments.len()).collect()),
                },
            },
        })],
    });
    super::lower(program).map_err(|err| err.located(&location.file, text))
}
