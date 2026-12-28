//! Closed call graphs over exact built-in text. Annotations nominate inputs;
//! the generated entry checks their representation and every global call edge.
//! The source path handles observation, including all exceptional exits.

use super::*;

#[derive(Default)]
pub(super) struct Module {
    functions: BTreeMap<String, p::StmtFunctionDef>,
}

impl Module {
    pub(super) fn new(body: &[p::Stmt]) -> Self {
        let mut functions = BTreeMap::new();
        for statement in body {
            if let p::Stmt::FunctionDef(node) = statement {
                functions.insert(node.name.to_string(), node.clone());
            }
        }
        Self { functions }
    }

    fn close(&self, root: &p::StmtFunctionDef) -> Option<(Kernel, BTreeMap<String, Kernel>)> {
        let root = Kernel::lower(root, false)?;
        let mut dependencies = BTreeMap::new();
        let mut active = BTreeSet::from([root.offset]);
        self.close_calls(&root, &mut active, &mut dependencies)?;
        Some((root, dependencies))
    }

    fn close_calls(
        &self,
        caller: &Kernel,
        active: &mut BTreeSet<u32>,
        completed: &mut BTreeMap<String, Kernel>,
    ) -> Option<()> {
        for (name, count) in &caller.calls {
            if let Some(callee) = completed.get(name) {
                if callee.inputs.len() != *count {
                    return None;
                }
                continue;
            }
            let function = self.functions.get(name)?;
            if !function.decorator_list.is_empty() {
                return None;
            }
            let callee = Kernel::lower(function, true)?;
            if callee.inputs.len() != *count {
                return None;
            }
            if !active.insert(callee.offset) || active.len() > 64 {
                return None;
            }
            self.close_calls(&callee, active, completed)?;
            active.remove(&callee.offset);
            completed.insert(name.clone(), callee);
        }
        Some(())
    }
}

#[derive(Debug)]
enum Operation {
    Read(usize),
    Trim(Box<Operation>, &'static str),
    Call(String, Vec<Operation>),
}

#[derive(Debug)]
enum Step {
    Assign(usize, Operation),
    ExitIfEmpty(Operation, bool),
}

#[derive(Debug)]
struct Kernel {
    offset: u32,
    inputs: Vec<(String, usize)>,
    calls: BTreeMap<String, usize>,
    steps: Vec<Step>,
    output: Operation,
}

struct Analysis {
    locals: BTreeMap<String, usize>,
    bindings: BTreeSet<String>,
    calls: BTreeMap<String, usize>,
    next: usize,
}

fn text_type(value: &p::Expr) -> bool {
    matches!(value, p::Expr::Name(name) if name.id.as_str() == "str")
}

impl Kernel {
    fn lower(node: &p::StmtFunctionDef, all_arguments_are_text: bool) -> Option<Self> {
        if !node.type_params.is_empty()
            || (!all_arguments_are_text && !node.returns.as_deref().is_some_and(text_type))
            || node.args.vararg.is_some()
            || node.args.kwarg.is_some()
            || !node.args.kwonlyargs.is_empty()
        {
            return None;
        }
        let parameters: Vec<_> = node
            .args
            .posonlyargs
            .iter()
            .chain(&node.args.args)
            .collect();
        if parameters.iter().any(|arg| arg.default.is_some()) {
            return None;
        }
        let (p::Stmt::Return(returned), statements) = node.body.split_last()? else {
            return None;
        };
        let mut bindings: BTreeSet<_> = parameters
            .iter()
            .map(|arg| arg.def.arg.to_string())
            .collect();
        for statement in statements {
            if let p::Stmt::Assign(assign) = statement {
                let [p::Expr::Name(target)] = &assign.targets[..] else {
                    return None;
                };
                bindings.insert(target.id.to_string());
            }
        }
        let inputs: Vec<_> = parameters
            .iter()
            // Direct callees inherit exact text from the typed operands. Only
            // the compatibility entry needs hints to nominate guarded inputs.
            .filter(|arg| {
                all_arguments_are_text || arg.def.annotation.as_deref().is_some_and(text_type)
            })
            .enumerate()
            .map(|(index, arg)| (arg.def.arg.to_string(), index))
            .collect();
        if inputs.is_empty() {
            return None;
        }
        let mut analysis = Analysis {
            locals: inputs.iter().cloned().collect(),
            bindings,
            calls: BTreeMap::new(),
            next: inputs.len(),
        };
        let mut steps = Vec::new();
        for statement in statements {
            match statement {
                p::Stmt::Assign(assign) => {
                    let [p::Expr::Name(target)] = &assign.targets[..] else {
                        return None;
                    };
                    let value = analysis.operation(&assign.value)?;
                    let index = analysis.next;
                    analysis.next += 1;
                    analysis.locals.insert(target.id.to_string(), index);
                    steps.push(Step::Assign(index, value));
                }
                p::Stmt::If(branch)
                    if branch.orelse.is_empty()
                        && matches!(branch.body.as_slice(), [p::Stmt::Raise(_)]) =>
                {
                    let (test, empty) = match branch.test.as_ref() {
                        p::Expr::UnaryOp(test) if test.op == p::UnaryOp::Not => {
                            (test.operand.as_ref(), true)
                        }
                        test => (test, false),
                    };
                    steps.push(Step::ExitIfEmpty(analysis.operation(test)?, empty));
                }
                _ => return None,
            }
        }
        let output = analysis.operation(returned.value.as_deref()?)?;
        Some(Self {
            offset: node.start().into(),
            inputs,
            calls: analysis.calls,
            steps,
            output,
        })
    }
}

impl Analysis {
    fn operation(&mut self, expr: &p::Expr) -> Option<Operation> {
        match expr {
            p::Expr::Name(name) => self
                .locals
                .get(name.id.as_str())
                .copied()
                .map(Operation::Read),
            p::Expr::Call(call) if call.keywords.is_empty() => match call.func.as_ref() {
                p::Expr::Attribute(method) if call.args.is_empty() => {
                    let side = match method.attr.as_str() {
                        "strip" => "Strip",
                        "lstrip" => "LeftStrip",
                        "rstrip" => "RightStrip",
                        _ => return None,
                    };
                    Some(Operation::Trim(
                        Box::new(self.operation(&method.value)?),
                        side,
                    ))
                }
                p::Expr::Name(name) if !self.bindings.contains(name.id.as_str()) => {
                    let name = name.id.to_string();
                    let arguments = call
                        .args
                        .iter()
                        .map(|arg| self.operation(arg))
                        .collect::<Option<Vec<_>>>()?;
                    if self
                        .calls
                        .insert(name.clone(), arguments.len())
                        .is_some_and(|count| count != arguments.len())
                    {
                        return None;
                    }
                    Some(Operation::Call(name, arguments))
                }
                _ => None,
            },
            _ => None,
        }
    }
}

impl Generator {
    pub(super) fn owned_text_entry(
        &self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
        span: Span,
    ) -> Option<r::Stmt> {
        if !scope.freevars.is_empty() {
            return None;
        }
        let (root, dependencies) = self.owned_text.as_ref()?.close(node)?;
        if dependencies.keys().any(|name| scope.mangle(name) != *name) {
            return None;
        }
        let mut body: Vec<_> = dependencies
            .values()
            .chain(std::iter::once(&root))
            .map(|kernel| r::Stmt {
                id: r::DUMMY_NODE_ID,
                span,
                kind: r::StmtKind::Item(self.text_kernel(kernel, &dependencies, span)),
            })
            .collect();
        let guards = dependencies
            .iter()
            .map(|(name, kernel)| {
                b::method(
                    b::name("heap", span),
                    "source_native_callee_is",
                    vec![
                        b::name("text_globals", span),
                        b::lit_str(name, span),
                        b::lit_str(&self.symbol("fn", kernel.offset), span),
                        b::name(&self.symbol("fn", kernel.offset), span),
                    ],
                    span,
                )
            })
            .fold(
                b::method(
                    b::name("heap", span),
                    "native_stack_available",
                    vec![b::lit_int((dependencies.len() + 1) as i64, span)],
                    span,
                ),
                |left, right| b::binary(r::BinOpKind::And, left, right, span),
            );
        let mut values = vec![b::name("environment", span)];
        let mut patterns = vec![tuple_pattern(
            "Some",
            b::pattern("text_globals", false, span),
            span,
        )];
        let mut operands = Vec::new();
        for (argument, index) in &root.inputs {
            values.push(b::method(
                b::name("arguments", span),
                "get",
                vec![b::lit_str(&scope.mangle(argument), span)],
                span,
            ));
            let name = format!("text_arg_{index}");
            patterns.push(tuple_pattern(
                "Some",
                tuple_pattern(
                    &path("Value::Unicode"),
                    b::pattern(&name, false, span),
                    span,
                ),
                span,
            ));
            operands.push(b::method(b::name(&name, span), "clone", vec![], span));
        }
        let application = b::call(&self.symbol("text_kernel", root.offset), operands, span);
        let completed = b::block_expr(
            vec![b::stmt(
                b::call(
                    &path("trace_native_region"),
                    vec![b::lit_str(&scope.qualname, span)],
                    span,
                ),
                span,
            )],
            Some(b::expr(
                r::ExprKind::Ret(Some(result(
                    b::call(
                        &path("Value::Unicode"),
                        vec![b::name("text_output", span)],
                        span,
                    ),
                    span,
                ))),
                span,
            )),
            span,
        );
        let evaluate = match_expr(
            application,
            tuple_pattern("Some", b::pattern("text_output", false, span), span),
            None,
            completed,
            span,
        );
        let pattern = Box::new(r::Pat {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::PatKind::Tuple(patterns.into_iter().map(|pat| *pat).collect()),
        });
        body.push(b::stmt(
            match_expr(
                b::expr(r::ExprKind::Tup(values.into()), span),
                pattern,
                Some(guards),
                evaluate,
                span,
            ),
            span,
        ));
        Some(b::stmt(b::block_expr(body, None, span), span))
    }

    fn text_kernel(
        &self,
        kernel: &Kernel,
        dependencies: &BTreeMap<String, Kernel>,
        span: Span,
    ) -> Box<r::Item> {
        let operation = |operation| self.text_operation(operation, dependencies, span);
        let mut statements = Vec::new();
        for step in &kernel.steps {
            statements.push(match step {
                Step::Assign(index, value) => {
                    b::binding(&format!("v{index}"), None, Some(operation(value)), span)
                }
                Step::ExitIfEmpty(value, empty) => {
                    let check = b::method(operation(value), "is_empty", vec![], span);
                    let check = if *empty {
                        check
                    } else {
                        b::expr(r::ExprKind::Unary(r::UnOp::Not, check), span)
                    };
                    let abort = b::expr(r::ExprKind::Ret(Some(b::name("None", span))), span);
                    b::stmt(
                        b::expr(
                            r::ExprKind::If(
                                check,
                                b::block(vec![b::stmt(abort, span)], span),
                                None,
                            ),
                            span,
                        ),
                        span,
                    )
                }
            });
        }
        statements.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(b::call("Some", vec![operation(&kernel.output)], span)),
        });
        let ty = || b::ty_path("::std::rc::Rc", vec![b::ty_path("str", vec![], span)], span);
        b::function(
            &self.symbol("text_kernel", kernel.offset),
            kernel
                .inputs
                .iter()
                .map(|(_, index)| (format!("v{index}"), ty()))
                .collect(),
            b::ty_path("Option", vec![ty()], span),
            b::block(statements, span),
            span,
        )
    }

    fn text_operation(
        &self,
        operation: &Operation,
        dependencies: &BTreeMap<String, Kernel>,
        span: Span,
    ) -> Box<r::Expr> {
        match operation {
            Operation::Read(index) => {
                b::method(b::name(&format!("v{index}"), span), "clone", vec![], span)
            }
            Operation::Trim(receiver, side) => b::call(
                &path("owned_text_trim"),
                vec![
                    b::borrow(self.text_operation(receiver, dependencies, span), span),
                    b::name(&path(&format!("TextTrim::{side}")), span),
                ],
                span,
            ),
            Operation::Call(name, args) => b::try_expr(
                b::call(
                    &self.symbol("text_kernel", dependencies[name].offset),
                    args.iter()
                        .map(|arg| self.text_operation(arg, dependencies, span))
                        .collect(),
                    span,
                ),
                span,
            ),
        }
    }
}

fn tuple_pattern(path: &str, pat: Box<r::Pat>, span: Span) -> Box<r::Pat> {
    Box::new(r::Pat {
        id: r::DUMMY_NODE_ID,
        span,
        kind: r::PatKind::TupleStruct(None, b::path(path, span), vec![*pat].into()),
    })
}

fn match_expr(
    value: Box<r::Expr>,
    pat: Box<r::Pat>,
    guard: Option<Box<r::Expr>>,
    hit: Box<r::Expr>,
    span: Span,
) -> Box<r::Expr> {
    let arm = |pat, guard: Option<Box<r::Expr>>, body| r::Arm {
        attrs: Default::default(),
        pat,
        guard: guard.map(|cond| {
            Box::new(r::Guard {
                cond: *cond,
                span_with_leading_if: span,
            })
        }),
        body: Some(body),
        span,
        id: r::DUMMY_NODE_ID,
        is_placeholder: false,
    };
    let miss = Box::new(r::Pat {
        id: r::DUMMY_NODE_ID,
        span,
        kind: r::PatKind::Wild,
    });
    b::expr(
        r::ExprKind::Match(
            value,
            vec![arm(pat, guard, hit), arm(miss, None, b::unit(span))].into(),
            r::MatchKind::Prefix,
        ),
        span,
    )
}
