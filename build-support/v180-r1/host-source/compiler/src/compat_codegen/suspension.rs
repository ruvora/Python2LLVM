//! Compile-time control-flow graph for native resumable bodies. Python ASTs
//! exist only in the compiler; the emitted program uses Rust match labels.
use super::*;
use rustpython_ast::Visitor;
mod async_contexts;
mod async_iteration;
mod handlers;
mod exception_groups;
mod iteration;
mod matches;
mod operands;
mod eager_comprehensions;

pub(super) fn operand_expression(generator: &mut Generator, name: &str, span: Span) -> Option<Box<r::Expr>> {
    let slot = operands::operand_slot(name).or_else(|| eager_comprehensions::iterator_slot(name))?;
    Some(generator.resume_method("resumable_get_temp", vec![size(slot, span)], span))
}

#[derive(Clone, Copy)]
struct LoopTargets {
    broken: usize,
    continued: usize,
}
#[derive(Clone, Copy, Default)]
struct Context {
    cleanup: Option<usize>,
    pending: usize,
    handler: Option<usize>,
    comprehension: Option<usize>,
}
struct Cleanup {
    entry: usize,
    parent: Option<usize>,
    depth: u32,
}
struct Handler {
    entry: usize,
    slot: usize,
    depth: u32,
}

enum Block {
    ComprehensionAcquire { value: p::Expr, slot: usize, asynchronous: bool, next: usize },
    ComprehensionEnter { expression: p::Expr, state: usize, output: usize, method: &'static str, next: usize },
    ComprehensionAppend { expression: p::Expr, output: usize, method: &'static str, key: Option<usize>, value: usize, next: usize },
    ComprehensionExit { state: usize, start: usize, end: usize, range: p::text_size::TextRange },
    OperandEval {
        value: p::Expr,
        slot: usize,
        next: usize,
    },
    OperandResume { slot: usize, next: usize, range: p::text_size::TextRange },
    OperandExit {
        start: usize,
        end: usize,
        range: p::text_size::TextRange,
    },
    MatchStart {
        subject: p::Expr,
        slot: usize,
        next: usize,
    },
    MatchCase {
        pattern: p::Pattern,
        guard: Option<p::Expr>,
        slot: usize,
        yes: usize,
        no: usize,
    },
    MatchExit {
        slot: usize,
        range: p::text_size::TextRange,
    },
    AsyncWithStart {
        value: p::Expr,
        slot: usize,
        next: usize,
    },
    AsyncWithExit {
        slot: usize,
        next: usize,
        range: p::text_size::TextRange,
    },
    AsyncWithDrive {
        slot: usize,
        next: usize,
        repeat: usize,
        initial: bool,
        entering: bool,
        range: p::text_size::TextRange,
    },
    AsyncWithPartialExit {
        slot: usize,
        range: p::text_size::TextRange,
    },
    AsyncForStart {
        node: p::StmtAsyncFor,
        slot: usize,
        next: usize,
    },
    AsyncForNext {
        node: p::StmtAsyncFor,
        slot: usize,
        next: usize,
        exhausted: usize,
    },
    AsyncForDrive {
        node: p::StmtAsyncFor,
        slot: usize,
        body: usize,
        exhausted: usize,
        repeat: usize,
        initial: bool,
    },
    AsyncForExit {
        slot: usize,
        range: p::text_size::TextRange,
    },
    ExceptStar {
        handlers:Vec<p::ExceptHandler>,
        slot:usize,
        next:usize,
        range:p::text_size::TextRange,
    },
    ExceptEnter {
        slot: usize,
        next: usize,
        range: p::text_size::TextRange,
    },
    ExceptMatch {
        slot: usize,
        selector: Option<p::Expr>,
        yes: usize,
        no: usize,
        range: p::text_size::TextRange,
    },
    ExceptBind {
        slot: usize,
        name: Option<String>,
        next: usize,
        range: p::text_size::TextRange,
    },
    ExceptReraise {
        slot: usize,
        range: p::text_size::TextRange,
    },
    ExceptExit {
        slot: usize,
        name: Option<String>,
        range: p::text_size::TextRange,
    },
    ContextEnter {
        value: p::Expr,
        slot: usize,
        next: usize,
        asynchronous: bool,
    },
    ContextBind {
        target: Option<p::Expr>,
        slot: usize,
        next: usize,
        range: p::text_size::TextRange,
    },
    ContextExit {
        slot: usize,
        after: usize,
        asynchronous: bool,
        range: p::text_size::TextRange,
    },
    FinallyEnter {
        next: usize,
        range: p::text_size::TextRange,
    },
    FinallyExit {
        range: p::text_size::TextRange,
    },
    Atomic {
        statement: p::Stmt,
        next: usize,
        loops: Option<LoopTargets>,
    },
    Branch {
        test: p::Expr,
        yes: usize,
        no: usize,
    },
    ForStart {
        node: p::StmtFor,
        slot: usize,
        next: usize,
        temporary: Option<usize>,
    },
    ForExit {
        slot: usize,
        await_slot: Option<usize>,
        range: p::text_size::TextRange,
    },
    ForNext {
        node: p::StmtFor,
        slot: usize,
        body: usize,
        exhausted: usize,
    },
    Yield {
        node: p::ExprYield,
        next: usize,
    },
    AwaitStart {
        node: p::ExprAwait,
        slot: usize,
        next: usize,
        delegated: bool,
    },
    AwaitDrive {
        node: p::ExprAwait,
        slot: usize,
        next: usize,
        repeat: usize,
        initial: bool,
        delegated: bool,
    },
    Resume {
        targets: Vec<p::Expr>,
        returned: bool,
        next: usize,
        range: p::text_size::TextRange,
        temporary: Option<usize>,
    },
    Return {
        value: Option<p::Expr>,
        range: p::text_size::TextRange,
    },
}

struct Graph {
    blocks: Vec<Block>,
    contexts: Vec<Context>,
    cleanups: Vec<Cleanup>,
    handlers: Vec<Handler>,
    comprehensions: Vec<eager_comprehensions::LexicalComprehension>,
    context: Context,
    slots: usize,
    entry: usize,
}

/// Nested definitions execute their headers in this scope, but their bodies
/// belong to other compiled callbacks. Yield in an inner body does not split
/// an outer block. Full scope classification is shared with the detector.
#[derive(Default)]
struct Suspends {
    found: bool,
}
impl Suspends {
    fn header(&mut self, args: &p::Arguments, decorators: &[p::Expr]) {
        for value in decorators {
            self.visit_expr(value.clone());
        }
        for argument in args
            .posonlyargs
            .iter()
            .chain(&args.args)
            .chain(&args.kwonlyargs)
        {
            if let Some(value) = &argument.default {
                self.visit_expr((**value).clone());
            }
        }
    }
    fn expression(value: &p::Expr) -> bool {
        let mut visitor = Self::default();
        visitor.visit_expr(value.clone());
        visitor.found
    }
    fn statement(value: &p::Stmt) -> bool {
        let mut visitor = Self::default();
        visitor.visit_stmt(value.clone());
        visitor.found
    }
}
impl Visitor for Suspends {
    walk_match_cases!();
    fn visit_stmt_async_with(&mut self, _: p::StmtAsyncWith) {
        self.found = true;
    }
    fn visit_stmt_async_for(&mut self, _: p::StmtAsyncFor) {
        self.found = true;
    }
    fn visit_expr_yield(&mut self, _: p::ExprYield) {
        self.found = true;
    }
    fn visit_expr_yield_from(&mut self, _: p::ExprYieldFrom) {
        self.found = true;
    }
    fn visit_expr_await(&mut self, _: p::ExprAwait) {
        self.found = true;
    }
    fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
        self.header(&node.args, &node.decorator_list);
    }
    fn visit_stmt_async_function_def(&mut self, node: p::StmtAsyncFunctionDef) {
        self.header(&node.args, &node.decorator_list);
    }
    fn visit_stmt_class_def(&mut self, node: p::StmtClassDef) {
        for value in node.decorator_list.into_iter().chain(node.bases) {
            self.visit_expr(value);
        }
        for value in node.keywords {
            self.visit_expr(value.value);
        }
    }
    fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
        self.header(&node.args, &[]);
    }
    fn visit_expr_generator_exp(&mut self, node: p::ExprGeneratorExp) {
        if let Some(first) = node.generators.first() {
            self.visit_expr(first.iter.clone());
        }
    }
    fn visit_keyword(&mut self, node: p::Keyword) {
        self.visit_expr(node.value);
    }
    fn visit_withitem(&mut self, node: p::WithItem) {
        self.visit_expr(node.context_expr);
        if let Some(value) = node.optional_vars {
            self.visit_expr(*value);
        }
    }
    fn visit_comprehension(&mut self, node: p::Comprehension) {
        self.found |= node.is_async;
        self.visit_expr(node.iter);
        self.visit_expr(node.target);
        for value in node.ifs {
            self.visit_expr(value);
        }
    }
}

impl Graph {
    fn new(node: &p::StmtFunctionDef) -> Result<Self, (u32, &'static str)> {
        let mut graph = Self {
            blocks: vec![],
            contexts: vec![],
            cleanups: vec![],
            handlers: vec![],
            comprehensions: vec![],
            context: Context::default(),
            slots: 0,
            entry: 0,
        };
        let end = graph.push(Block::Return {
            value: None,
            range: node.range,
        });
        graph.entry = graph.suite(&node.body, end, None)?;
        Ok(graph)
    }
    fn push(&mut self, block: Block) -> usize {
        let index = self.blocks.len();
        self.blocks.push(block);
        self.contexts.push(self.context);
        index
    }
    fn push_in(&mut self, block: Block, context: Context) -> usize {
        let saved = self.context;
        self.context = context;
        let index = self.push(block);
        self.context = saved;
        index
    }
    fn suite_in(
        &mut self,
        body: &[p::Stmt],
        next: usize,
        loops: Option<LoopTargets>,
        context: Context,
    ) -> Result<usize, (u32, &'static str)> {
        let saved = self.context;
        self.context = context;
        let result = self.suite(body, next, loops);
        self.context = saved;
        result
    }
    fn with_items(
        &mut self,
        node: &p::StmtWith,
        index: usize,
        next: usize,
        loops: Option<LoopTargets>,
        asynchronous: bool,
    ) -> Result<usize, (u32, &'static str)> {
        if asynchronous {
            return self.async_with_items(node, index, next, loops);
        }
        if index == node.items.len() {
            return self.suite(&node.body, next, loops);
        }
        let item = &node.items[index];
        Self::pure(&item.context_expr)?;
        if let Some(target) = &item.optional_vars {
            Self::pure(target)?;
        }
        let outer = self.context;
        let slot = self.slots;
        self.slots += 3;
        let region = self.cleanups.len();
        let depth = outer
            .cleanup
            .map_or(1, |parent| self.cleanups[parent].depth + 1);
        self.cleanups.push(Cleanup {
            entry: 0,
            parent: outer.cleanup,
            depth,
        });
        let exit = self.push_in(
            Block::ContextExit {
                slot,
                after: next,
                asynchronous,
                range: node.range,
            },
            Context {
                cleanup: outer.cleanup,
                pending: outer.pending + 1,
                ..outer
            },
        );
        self.cleanups[region].entry = exit;
        self.context = Context {
            cleanup: Some(region),
            pending: outer.pending,
            comprehension: outer.comprehension,
            ..outer
        };
        let inner = self.with_items(node, index + 1, next, loops, asynchronous);
        self.context = outer;
        let inner = inner?;
        let binding = self.push_in(
            Block::ContextBind {
                target: item.optional_vars.as_deref().cloned(),
                slot,
                next: inner,
                range: node.range,
            },
            Context {
                cleanup: Some(region),
                pending: outer.pending,
                ..outer
            },
        );
        Ok(self.push(Block::ContextEnter {
            value: item.context_expr.clone(),
            slot,
            next: binding,
            asynchronous,
        }))
    }
    fn pure(value: &p::Expr) -> Result<(), (u32, &'static str)> {
        if Suspends::expression(value) {
            Err((
                u32::from(value.start()),
                "suspension nested in this expression requires operand continuation lowering",
            ))
        } else {
            Ok(())
        }
    }
    fn yield_block(
        &mut self,
        node: &p::ExprYield,
        targets: Vec<p::Expr>,
        returned: bool,
        next: usize,
    ) -> Result<usize, (u32, &'static str)> {
        if let Some(value) = &node.value {
            Self::pure(value)?;
        }
        let resume = self.push(Block::Resume {
            targets,
            returned,
            next,
            range: node.range,
            temporary: None,
        });
        Ok(self.push(Block::Yield {
            node: node.clone(),
            next: resume,
        }))
    }
    fn await_block(
        &mut self,
        node: &p::ExprAwait,
        targets: Vec<p::Expr>,
        returned: bool,
        next: usize,
    ) -> Result<usize, (u32, &'static str)> {
        self.delegation_block(node, targets, returned, next, false)
    }
    fn yield_from_block(
        &mut self,
        node: &p::ExprYieldFrom,
        targets: Vec<p::Expr>,
        returned: bool,
        next: usize,
    ) -> Result<usize, (u32, &'static str)> {
        self.delegation_block(
            &p::ExprAwait {
                range: node.range,
                value: node.value.clone(),
            },
            targets,
            returned,
            next,
            true,
        )
    }
    fn delegation_block(
        &mut self,
        node: &p::ExprAwait,
        targets: Vec<p::Expr>,
        returned: bool,
        next: usize,
        delegated: bool,
    ) -> Result<usize, (u32, &'static str)> {
        Self::pure(&node.value)?;
        let slot = self.slots;
        self.slots += 3;
        let completed = self.push(Block::Resume {
            targets,
            returned,
            next,
            range: node.range,
            temporary: Some(slot + 2),
        });
        let repeat = self.push(Block::Return {
            value: None,
            range: node.range,
        });
        self.blocks[repeat] = Block::AwaitDrive {
            node: node.clone(),
            slot,
            next: completed,
            repeat,
            initial: false,
            delegated,
        };
        let initial = self.push(Block::AwaitDrive {
            node: node.clone(),
            slot,
            next: completed,
            repeat,
            initial: true,
            delegated,
        });
        Ok(self.push(Block::AwaitStart {
            node: node.clone(),
            slot,
            next: initial,
            delegated,
        }))
    }
    fn suite(
        &mut self,
        body: &[p::Stmt],
        mut next: usize,
        loops: Option<LoopTargets>,
    ) -> Result<usize, (u32, &'static str)> {
        for statement in body.iter().rev() {
            next = self.statement(statement, next, loops)?;
        }
        Ok(next)
    }
    fn statement(
        &mut self,
        statement: &p::Stmt,
        next: usize,
        loops: Option<LoopTargets>,
    ) -> Result<usize, (u32, &'static str)> {
        if let Some(result) = self.comprehension_append_statement(statement, next) { return result; }
        if let Some(value) = operands::nested_statement_value(statement) {
            return self.operand_statement(statement, value, next, loops);
        }
        Ok(match statement {
            p::Stmt::TryStar(node) if Suspends::statement(statement)=>{
                if node.finalbody.is_empty(){self.try_star_body(node,next,loops)?}else{
                    let inner=p::StmtTryStar{range:node.range,body:node.body.clone(),handlers:node.handlers.clone(),orelse:node.orelse.clone(),finalbody:vec![]};
                    let outer=p::StmtTry{range:node.range,body:vec![p::Stmt::TryStar(inner)],handlers:vec![],orelse:vec![],finalbody:node.finalbody.clone()};
                    self.statement(&p::Stmt::Try(outer),next,loops)?
                }
            }
            p::Stmt::Try(node) if !node.handlers.is_empty() && Suspends::statement(statement) => {
                if node.finalbody.is_empty() {
                    self.try_except_statement(node, next, loops)?
                } else {
                    let inner = p::StmtTry {
                        range: node.range,
                        body: node.body.clone(),
                        handlers: node.handlers.clone(),
                        orelse: node.orelse.clone(),
                        finalbody: vec![],
                    };
                    let outer = p::StmtTry {
                        range: node.range,
                        body: vec![p::Stmt::Try(inner)],
                        handlers: vec![],
                        orelse: vec![],
                        finalbody: node.finalbody.clone(),
                    };
                    self.statement(&p::Stmt::Try(outer), next, loops)?
                }
            }
            p::Stmt::AsyncFor(node) => self.async_for_statement(node, next, loops)?,
            p::Stmt::With(node) if Suspends::statement(statement) => {
                self.with_items(node, 0, next, loops, false)?
            }
            p::Stmt::AsyncWith(node) if Suspends::statement(statement) => {
                self.with_items(&asyncs::async_with(node), 0, next, loops, true)?
            }
            p::Stmt::Try(node)
                if node.handlers.is_empty()
                    && !node.finalbody.is_empty()
                    && Suspends::statement(statement) =>
            {
                let outer = self.context;
                let region = self.cleanups.len();
                let depth = outer
                    .cleanup
                    .map_or(1, |parent| self.cleanups[parent].depth + 1);
                self.cleanups.push(Cleanup {
                    entry: 0,
                    parent: outer.cleanup,
                    depth,
                });
                let finalizing = Context {
                    cleanup: outer.cleanup,
                    pending: outer.pending + 1,
                    ..outer
                };
                // Destination metadata describes entry. FinallyExit itself
                // pops the flow before routing its completed native Result.
                let exit = self.push_in(Block::FinallyExit { range: node.range }, finalizing);
                let finalbody = self.suite_in(&node.finalbody, exit, loops, finalizing)?;
                let entry = self.push_in(
                    Block::FinallyEnter {
                        next: finalbody,
                        range: node.range,
                    },
                    finalizing,
                );
                self.cleanups[region].entry = entry;
                self.suite_in(
                    &node.body,
                    next,
                    loops,
                    Context {
                        cleanup: Some(region),
                        pending: outer.pending,
                        ..outer
                    },
                )?
            }
            p::Stmt::Expr(node) if matches!(&*node.value, p::Expr::YieldFrom(_)) => {
                let p::Expr::YieldFrom(value) = &*node.value else {
                    unreachable!()
                };
                self.yield_from_block(value, vec![], false, next)?
            }
            p::Stmt::Assign(node) if matches!(&*node.value, p::Expr::YieldFrom(_)) => {
                let p::Expr::YieldFrom(value) = &*node.value else {
                    unreachable!()
                };
                for target in &node.targets {
                    Self::pure(target)?;
                }
                self.yield_from_block(value, node.targets.clone(), false, next)?
            }
            p::Stmt::AnnAssign(node)
                if matches!(node.value.as_deref(), Some(p::Expr::YieldFrom(_))) =>
            {
                let Some(p::Expr::YieldFrom(value)) = node.value.as_deref() else {
                    unreachable!()
                };
                Self::pure(&node.target)?;
                self.yield_from_block(value, vec![(*node.target).clone()], false, next)?
            }
            p::Stmt::Expr(node) if matches!(&*node.value, p::Expr::Await(_)) => {
                let p::Expr::Await(value) = &*node.value else {
                    unreachable!()
                };
                self.await_block(value, vec![], false, next)?
            }
            p::Stmt::Assign(node) if matches!(&*node.value, p::Expr::Await(_)) => {
                let p::Expr::Await(value) = &*node.value else {
                    unreachable!()
                };
                for target in &node.targets {
                    Self::pure(target)?;
                }
                self.await_block(value, node.targets.clone(), false, next)?
            }
            p::Stmt::AnnAssign(node)
                if matches!(node.value.as_deref(), Some(p::Expr::Await(_))) =>
            {
                let Some(p::Expr::Await(value)) = node.value.as_deref() else {
                    unreachable!()
                };
                Self::pure(&node.target)?;
                self.await_block(value, vec![(*node.target).clone()], false, next)?
            }
            p::Stmt::Expr(node) if matches!(&*node.value, p::Expr::Yield(_)) => {
                let p::Expr::Yield(value) = &*node.value else {
                    unreachable!()
                };
                self.yield_block(value, vec![], false, next)?
            }
            p::Stmt::Assign(node) if matches!(&*node.value, p::Expr::Yield(_)) => {
                let p::Expr::Yield(value) = &*node.value else {
                    unreachable!()
                };
                for target in &node.targets {
                    Self::pure(target)?;
                }
                self.yield_block(value, node.targets.clone(), false, next)?
            }
            p::Stmt::AnnAssign(node)
                if matches!(node.value.as_deref(), Some(p::Expr::Yield(_))) =>
            {
                let Some(p::Expr::Yield(value)) = node.value.as_deref() else {
                    unreachable!()
                };
                Self::pure(&node.target)?;
                self.yield_block(value, vec![(*node.target).clone()], false, next)?
            }
            p::Stmt::Return(node) => {
                if let Some(p::Expr::Yield(value)) = node.value.as_deref() {
                    self.yield_block(value, vec![], true, next)?
                } else if let Some(p::Expr::Await(value)) = node.value.as_deref() {
                    self.await_block(value, vec![], true, next)?
                } else if let Some(p::Expr::YieldFrom(value)) = node.value.as_deref() {
                    self.yield_from_block(value, vec![], true, next)?
                } else {
                    if let Some(value) = &node.value {
                        Self::pure(value)?;
                    }
                    self.push(Block::Return {
                        value: node.value.as_deref().cloned(),
                        range: node.range,
                    })
                }
            }
            p::Stmt::Assert(node) if Suspends::statement(statement) => {
                let failed = p::Stmt::Assert(p::StmtAssert {
                    range: node.range,
                    test: Box::new(p::Expr::Constant(p::ExprConstant {
                        range: node.test.range(),
                        value: p::Constant::Bool(false),
                        kind: None,
                    })),
                    msg: node.msg.clone(),
                });
                let no = match node.msg.as_deref() {
                    Some(message) if Suspends::expression(message) => {
                        self.operand_statement(&failed, message, next, loops)?
                    }
                    _ => self.push(Block::Atomic {
                        statement: failed,
                        next,
                        loops,
                    }),
                };
                self.operand_condition(&node.test, next, no)?
            }
            p::Stmt::If(node) => {
                let yes = self.suite(&node.body, next, loops)?;
                let no = self.suite(&node.orelse, next, loops)?;
                self.operand_condition(&node.test, yes, no)?
            }
            p::Stmt::While(node) => {
                let no = self.suite(&node.orelse, next, loops)?;
                let condition = self.push(Block::Return {
                    value: None,
                    range: node.range,
                });
                let yes = self.suite(
                    &node.body,
                    condition,
                    Some(LoopTargets {
                        broken: next,
                        continued: condition,
                    }),
                )?;
                let actual = self.operand_condition(&node.test, yes, no)?;
                self.blocks[condition] = Block::Atomic { statement: p::Stmt::Pass(p::StmtPass{range:node.range}), next: actual, loops: None };
                condition
            }
            p::Stmt::For(node) => self.for_statement(node, next, loops)?,
            p::Stmt::Match(node) => self.match_resumable_statement(node, next, loops)?,
            _ if Suspends::statement(statement) => {
                return Err((
                    u32::from(statement.start()),
                    "suspension in this protected statement or expression needs native continuation cleanup support",
                ));
            }
            _ => self.push(Block::Atomic {
                statement: statement.clone(),
                next,
                loops,
            }),
        })
    }
}

pub(super) fn use_resumable_async(node: &p::StmtFunctionDef, filename: Option<&str>) -> bool {
    match Graph::new(node) {
        Ok(graph) => graph.blocks.iter().any(|block| {
            matches!(
                block,
                Block::AwaitStart {
                    delegated: false,
                    ..
                } | Block::AsyncForStart { .. }
                    | Block::AsyncWithStart { .. }
            )
        }),
        Err((offset, message)) => {
            if let Some(filename) =
                filename.filter(|_| std::env::var_os("PYRUSTC_TRACE_PHASES").is_some())
            {
                eprintln!(
                    "pyrustc-phase async-fallback {filename} byte={offset} function={} {message}",
                    node.name
                );
            }
            false
        }
    }
}

fn variant(name: &str, value: Option<Box<r::Pat>>, span: Span) -> Box<r::Pat> {
    Box::new(r::Pat {
        id: r::DUMMY_NODE_ID,
        span,
        kind: match value {
            Some(value) => r::PatKind::TupleStruct(None, b::path(name, span), vec![*value].into()),
            None => r::PatKind::Path(None, b::path(name, span)),
        },
    })
}
fn arm(pattern: Box<r::Pat>, body: Box<r::Expr>, span: Span) -> r::Arm {
    r::Arm {
        attrs: Default::default(),
        pat: pattern,
        guard: None,
        body: Some(body),
        span,
        id: r::DUMMY_NODE_ID,
        is_placeholder: false,
    }
}
fn returned(value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
    b::expr(r::ExprKind::Ret(Some(value)), span)
}
fn unsigned(value: u32, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Cast(
            b::lit_int(i64::from(value), span),
            b::ty_path("u32", vec![], span),
        ),
        span,
    )
}
fn size(value: usize, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Cast(
            b::lit_int(value as i64, span),
            b::ty_path("usize", vec![], span),
        ),
        span,
    )
}
fn outcome(value: Box<r::Expr>, kind: &str, span: Span) -> Box<r::Expr> {
    returned(
        result(
            b::call(
                "std::ops::ControlFlow::Break",
                vec![b::call(
                    &path(&format!("ResumeOutcome::{kind}")),
                    vec![value],
                    span,
                )],
                span,
            ),
            span,
        ),
        span,
    )
}
struct Range(p::text_size::TextRange);
impl Ranged for Range {
    fn range(&self) -> p::text_size::TextRange {
        self.0
    }
}

impl CompatProgram {
    pub(super) fn validate_resumable(&self, node: &p::StmtFunctionDef) -> Result<(), String> {
        Graph::new(node)
            .map(|_| ())
            .map_err(|(offset, message)| self.at(offset, message))
    }
}

impl Generator {
    fn resume_method(
        &self,
        method: &str,
        mut arguments: Vec<Box<r::Expr>>,
        span: Span,
    ) -> Box<r::Expr> {
        arguments.insert(0, b::name("resumable", span));
        b::try_expr(
            b::method(b::name("heap", span), method, arguments, span),
            span,
        )
    }
    fn resume_jump(&self, target: usize, span: Span) -> Box<r::Expr> {
        returned(
            result(
                b::call(
                    "std::ops::ControlFlow::Continue",
                    vec![unsigned((target + 1) as u32, span)],
                    span,
                ),
                span,
            ),
            span,
        )
    }
    pub(super) fn resumable_factory_result(
        &self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
        kind: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let graph = Graph::new(node).map_err(|(offset, message)| {
            format!("{}:{offset}: compat-native: {message}", self.filename)
        })?;
        let method = match kind {
            "generator" | "genexpr" => "generator_new_resumable",
            "asyncgen" => "async_generator_new",
            _ => "coroutine_new_resumable",
        };
        let created = b::try_expr(
            b::method(
                b::name("heap", span),
                method,
                vec![
                    b::name(&self.symbol("resume", u32::from(node.start())), span),
                    self.function_code_with_kind(node, parent, kind),
                    b::name("globals", span),
                    b::name("locals", span),
                    unsigned(u32::from(node.start()), span),
                    size(graph.slots, span),
                ],
                span,
            ),
            span,
        );
        Ok(result(object(created, span), span))
    }
    pub(super) fn resumable_body(
        &mut self,
        node: &p::StmtFunctionDef,
        parent: &Scope,
        kind: &str,
    ) -> Result<Box<r::Item>, String> {
        let graph = Graph::new(node).map_err(|(offset, message)| {
            format!("{}:{offset}: compat-native: {message}", self.filename)
        })?;
        let scope = self.function_scope(node, parent);
        let span = self.span(node);
        let info_method = match kind {
            "generator" | "genexpr" => "generator_info",
            "asyncgen" => "async_generator_info",
            _ => "coroutine_info",
        };
        let mut body = vec![
            b::binding(
                "resume_state",
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        info_method,
                        vec![b::name("resumable", span)],
                        span,
                    ),
                    span,
                )),
                span,
            ),
            b::binding(
                "globals",
                None,
                Some(b::method(
                    field(b::name("resume_state", span), "globals", span),
                    "expect",
                    vec![b::lit_str("resumable source globals", span)],
                    span,
                )),
                span,
            ),
            b::binding(
                "locals",
                None,
                Some(b::method(
                    field(b::name("resume_state", span), "locals", span),
                    "expect",
                    vec![b::lit_str("resumable source locals", span)],
                    span,
                )),
                span,
            ),
        ];
        let outer_loops = std::mem::take(&mut self.loop_stack);
        let outer_protected = std::mem::take(&mut self.protected_loop_depths);
        let emitted = (|| {
            let comprehension_scopes = graph.comprehension_scopes(&scope)?;
            let mut comprehension_items = Vec::new();
            for (index, comprehension) in graph.comprehensions.iter().enumerate() {
                if comprehension.parent.is_none() {
                    self.lambda_items(&comprehensions::inner_body(&comprehension.expression), &comprehension_scopes[index], &mut comprehension_items)?;
                }
            }
            self.pending_generators.extend(comprehension_items);
            let mut arms = vec![self.resume_pc_arm(0, self.resume_jump(graph.entry, span), span)];
            for (index, block) in graph.blocks.iter().enumerate() {
                let block_scope = graph.contexts[index].comprehension.map(|i|&comprehension_scopes[i]).unwrap_or(&scope);
                let expression = self.resume_block(block, block_scope, "input", node.range, kind)?;
                arms.push(self.resume_pc_arm(index + 1, expression, span));
            }
            arms.push(arm(
                Box::new(r::Pat {
                    id: r::DUMMY_NODE_ID,
                    span,
                    kind: r::PatKind::Wild,
                }),
                returned(
                    b::call(
                        "Err",
                        vec![b::call(
                            &path("RuntimeError::Unsupported"),
                            vec![b::lit_str("invalid native continuation label", span)],
                            span,
                        )],
                        span,
                    ),
                    span,
                ),
                span,
            ));
            Ok::<_, String>(b::expr(
                r::ExprKind::Match(
                    b::name("compat_resume_current", span),
                    arms.into(),
                    r::MatchKind::Prefix,
                ),
                span,
            ))
        })();
        self.loop_stack = outer_loops;
        self.protected_loop_depths = outer_protected;
        let option_index = |index: Option<usize>| match index {
            Some(index) => b::call("Some", vec![size(index, span)], span),
            None => b::name("None", span),
        };
        let block_contexts = std::iter::once(Context::default())
            .chain(graph.contexts.iter().copied())
            .map(|context| {
                structure(
                    "ContinuationBlock",
                    vec![
                        ("cleanup", option_index(context.cleanup)),
                        ("pending", size(context.pending, span)),
                        ("handler", option_index(context.handler)),
                    ],
                    span,
                )
            })
            .collect::<Vec<_>>();
        let cleanup_contexts = graph
            .cleanups
            .iter()
            .map(|cleanup| {
                structure(
                    "ContinuationCleanup",
                    vec![
                        ("entry", unsigned((cleanup.entry + 1) as u32, span)),
                        ("parent", option_index(cleanup.parent)),
                        ("depth", unsigned(cleanup.depth, span)),
                    ],
                    span,
                )
            })
            .collect::<Vec<_>>();
        let handler_contexts = graph
            .handlers
            .iter()
            .map(|handler| {
                structure(
                    "ContinuationHandler",
                    vec![
                        ("entry", unsigned((handler.entry + 1) as u32, span)),
                        ("slot", size(handler.slot, span)),
                        ("depth", unsigned(handler.depth, span)),
                    ],
                    span,
                )
            })
            .collect::<Vec<_>>();
        body.push(b::binding(
            "compat_continuation_handlers",
            None,
            Some(b::expr(r::ExprKind::Array(handler_contexts.into()), span)),
            span,
        ));
        body.push(b::binding(
            "compat_continuation_blocks",
            None,
            Some(b::expr(r::ExprKind::Array(block_contexts.into()), span)),
            span,
        ));
        body.push(b::binding(
            "compat_continuation_cleanups",
            None,
            Some(b::expr(r::ExprKind::Array(cleanup_contexts.into()), span)),
            span,
        ));
        // This immediately invoked Rust closure only delimits a native block's
        // Result. It never survives this step or enters the traced heap.
        let closure = b::expr(
            r::ExprKind::Closure(Box::new(r::Closure {
                binder: r::ClosureBinder::NotPresent,
                capture_clause: r::CaptureBy::Ref,
                constness: r::Const::No,
                coroutine_marker: None,
                movability: r::Movability::Movable,
                fn_decl: Box::new(r::FnDecl {
                    inputs: vec![].into(),
                    output: r::FnRetTy::Ty(b::ty_path(
                        &path("RuntimeResult"),
                        vec![b::ty_path(
                            "std::ops::ControlFlow",
                            vec![
                                b::ty_path(&path("ResumeOutcome"), vec![], span),
                                b::ty_path("u32", vec![], span),
                            ],
                            span,
                        )],
                        span,
                    )),
                }),
                body: emitted?,
                fn_decl_span: span,
                fn_arg_span: span,
            })),
            span,
        );
        let step = b::expr(r::ExprKind::Call(closure, vec![].into()), span);
        let loop_body = vec![
            b::binding(
                "compat_resume_current",
                None,
                Some(self.resume_method("resumable_pc", vec![], span)),
                span,
            ),
            b::binding("compat_resume_result", None, Some(step), span),
            b::binding(
                "compat_resume_routed",
                None,
                Some(b::try_expr(
                    b::call(
                        &path("continuation_route"),
                        vec![
                            self.heap_ref(span),
                            b::name("resumable", span),
                            b::name("compat_resume_current", span),
                            b::name("compat_resume_result", span),
                            b::borrow(b::name("compat_continuation_blocks", span), span),
                            b::borrow(b::name("compat_continuation_cleanups", span), span),
                            b::borrow(b::name("compat_continuation_handlers", span), span),
                        ],
                        span,
                    ),
                    span,
                )),
                span,
            ),
            b::stmt(
                b::expr(
                    r::ExprKind::Match(
                        b::name("compat_resume_routed", span),
                        vec![
                            arm(
                                variant(
                                    "Some",
                                    Some(b::pattern("compat_resume_outcome", false, span)),
                                    span,
                                ),
                                returned(
                                    result(b::name("compat_resume_outcome", span), span),
                                    span,
                                ),
                                span,
                            ),
                            arm(variant("None", None, span), b::unit(span), span),
                        ]
                        .into(),
                        r::MatchKind::Prefix,
                    ),
                    span,
                ),
                span,
            ),
        ];
        body.push(b::stmt(
            b::expr(
                r::ExprKind::Loop(b::block(loop_body, span), None, span),
                span,
            ),
            span,
        ));
        let heap_type = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Ref(
                None,
                b::ty_path(&path("Heap"), vec![], span),
                r::Mutability::Mut,
            ),
            span,
        });
        Ok(b::function(
            &self.symbol("resume", u32::from(node.start())),
            vec![
                ("heap".into(), heap_type),
                (
                    "resumable".into(),
                    b::ty_path(&path("ObjectHandle"), vec![], span),
                ),
                (
                    "input".into(),
                    b::ty_path(&path("ResumeInput"), vec![], span),
                ),
            ],
            b::ty_path(
                &path("RuntimeResult"),
                vec![b::ty_path(&path("ResumeOutcome"), vec![], span)],
                span,
            ),
            b::block(body, span),
            span,
        ))
    }
    fn resume_pc_arm(&self, index: usize, body: Box<r::Expr>, span: Span) -> r::Arm {
        let mut arm = arm(b::pattern("compat_resume_pc", false, span), body, span);
        arm.guard = Some(Box::new(r::Guard {
            cond: *b::binary(
                r::BinOpKind::Eq,
                b::name("compat_resume_pc", span),
                unsigned(index as u32, span),
                span,
            ),
            span_with_leading_if: span,
        }));
        arm
    }
    fn resume_block(
        &mut self,
        block: &Block,
        scope: &Scope,
        input: &str,
        function_range: p::text_size::TextRange,
        kind: &str,
    ) -> Result<Box<r::Expr>, String> {
        let mut body = Vec::new();
        let expression = match block {
            Block::ComprehensionAcquire { .. } | Block::ComprehensionEnter { .. } | Block::ComprehensionAppend { .. } | Block::ComprehensionExit { .. } => {
                return self.comprehension_resume_block(block, scope);
            }
            Block::OperandEval { .. } | Block::OperandExit { .. } | Block::OperandResume { .. } => {
                return self.operand_resume_block(block, scope, input);
            }
            Block::MatchStart { .. } | Block::MatchCase { .. } | Block::MatchExit { .. } => {
                return self.match_resume_block(block, scope);
            }
            Block::AsyncWithStart { .. }
            | Block::AsyncWithExit { .. }
            | Block::AsyncWithDrive { .. }
            | Block::AsyncWithPartialExit { .. } => {
                return self.async_context_resume_block(block, scope, input);
            }
            Block::ExceptStar { .. }=>self.star_resume_block(block,scope)?,
            Block::ExceptEnter { .. }
            | Block::ExceptMatch { .. }
            | Block::ExceptBind { .. }
            | Block::ExceptReraise { .. }
            | Block::ExceptExit { .. } => self.resume_except_block(block, scope)?,
            Block::AsyncForStart { .. }
            | Block::AsyncForNext { .. }
            | Block::AsyncForDrive { .. }
            | Block::AsyncForExit { .. } => {
                return self.async_for_resume_block(block, scope, input);
            }
            Block::ContextEnter {
                value,
                slot,
                next,
                asynchronous,
            } => {
                let span = self.span(value);
                body.push(self.frame_line(value));
                let value = self.expression(value, scope)?;
                let value = self.rooted(value, &mut body, span);
                let entry = self.temporary();
                body.push(b::binding(
                    &entry,
                    None,
                    Some(b::try_expr(
                        b::call(
                            &path(if *asynchronous {
                                "enter_async_context"
                            } else {
                                "enter_context"
                            }),
                            vec![self.heap_ref(span), b::name(&value, span)],
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
                let snapshot = self.temporary();
                body.push(b::binding(
                    &snapshot,
                    None,
                    Some(b::try_expr(
                        b::method(b::name(&entry, span), "suspension_values", vec![], span),
                        span,
                    )),
                    span,
                ));
                for index in 0..3 {
                    let value = b::method(
                        b::expr(
                            r::ExprKind::Index(b::name(&snapshot, span), size(index, span), span),
                            span,
                        ),
                        "clone",
                        vec![],
                        span,
                    );
                    body.push(b::stmt(
                        self.resume_method(
                            "resumable_set_temp",
                            vec![size(*slot + index, span), value],
                            span,
                        ),
                        span,
                    ));
                }
                self.resume_jump(*next, span)
            }
            Block::ContextBind {
                target,
                slot,
                next,
                range,
            } => {
                let span = self.span(&Range(*range));
                if let Some(target) = target {
                    let value =
                        self.resume_method("resumable_get_temp", vec![size(*slot + 2, span)], span);
                    body.extend(self.assign_target(target, value, scope)?);
                }
                self.resume_jump(*next, span)
            }
            Block::ContextExit {
                slot,
                after,
                asynchronous,
                range,
            } => {
                let span = self.span(&Range(*range));
                returned(
                    b::call(
                        &path("continuation_finish_context"),
                        vec![
                            self.heap_ref(span),
                            b::name("resumable", span),
                            size(*slot, span),
                            unsigned((*after + 1) as u32, span),
                            b::lit_bool(*asynchronous, span),
                        ],
                        span,
                    ),
                    span,
                )
            }
            Block::FinallyEnter { next, range } => {
                let span = self.span(&Range(*range));
                body.push(b::stmt(
                    b::try_expr(
                        b::call(
                            &path("continuation_enter_finally"),
                            vec![self.heap_ref(span), b::name("resumable", span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
                self.resume_jump(*next, span)
            }
            Block::FinallyExit { range } => {
                let span = self.span(&Range(*range));
                returned(
                    b::call(
                        &path("continuation_finish_finally"),
                        vec![self.heap_ref(span), b::name("resumable", span)],
                        span,
                    ),
                    span,
                )
            }
            Block::Atomic {
                statement,
                next,
                loops,
            } => {
                let span = self.span(statement);
                // Existing protected lowering needs a lexical loop marker.
                // Its capture boundary turns this marker's break/continue
                // into Flow before any Rust loop jump is emitted.
                if loops.is_some() {
                    self.loop_stack
                        .push("compat_continuation_loop_unused".into());
                }
                let captured = self.capture_body(std::slice::from_ref(statement), scope, span);
                if loops.is_some() {
                    self.loop_stack.pop();
                }
                let flow = captured?;
                let raw = self.temporary();
                body.push(b::binding(&raw, None, Some(flow), span));
                let flow = b::try_expr(
                    b::call(
                        &path("CapturedFlow::new"),
                        vec![self.heap_ref(span), b::name(&raw, span)],
                        span,
                    ),
                    span,
                );
                let name = self.temporary();
                body.push(b::binding(&name, None, Some(flow), span));
                let normal = |name: &str, binding: Option<&str>| {
                    variant(
                        "Ok",
                        Some(variant(
                            &path(&format!("Flow::{name}")),
                            binding.map(|value| b::pattern(value, false, span)),
                            span,
                        )),
                        span,
                    )
                };
                let escaped = || {
                    returned(
                        b::call(
                            "Err",
                            vec![b::call(
                                &path("RuntimeError::Unsupported"),
                                vec![b::lit_str(
                                    "loop control escaped a native continuation",
                                    span,
                                )],
                                span,
                            )],
                            span,
                        ),
                        span,
                    )
                };
                b::expr(
                    r::ExprKind::Match(
                        field(b::name(&name, span), "outcome", span),
                        vec![
                            arm(normal("Next", None), self.resume_jump(*next, span), span),
                            arm(
                                normal("Return", Some("compat_resume_return")),
                                outcome(b::name("compat_resume_return", span), "Return", span),
                                span,
                            ),
                            arm(
                                normal("Break", None),
                                loops.map_or_else(escaped, |targets| {
                                    self.resume_jump(targets.broken, span)
                                }),
                                span,
                            ),
                            arm(
                                normal("Continue", None),
                                loops.map_or_else(escaped, |targets| {
                                    self.resume_jump(targets.continued, span)
                                }),
                                span,
                            ),
                            arm(
                                variant(
                                    "Err",
                                    Some(b::pattern("compat_resume_error", false, span)),
                                    span,
                                ),
                                returned(
                                    b::call(
                                        "Err",
                                        vec![b::name("compat_resume_error", span)],
                                        span,
                                    ),
                                    span,
                                ),
                                span,
                            ),
                        ]
                        .into(),
                        r::MatchKind::Prefix,
                    ),
                    span,
                )
            }
            Block::Branch { test, yes, no } => {
                let span = self.span(test);
                body.push(self.frame_line(test));
                let test = self.condition(test, scope)?;
                b::expr(
                    r::ExprKind::If(
                        test,
                        b::block(vec![b::stmt(self.resume_jump(*yes, span), span)], span),
                        Some(self.resume_jump(*no, span)),
                    ),
                    span,
                )
            }
            Block::ForStart { .. } | Block::ForNext { .. } | Block::ForExit { .. } => {
                return self.for_resume_block(block, scope);
            }
            Block::Yield { node, next } => {
                let span = self.span(node);
                body.push(self.frame_line(node));
                let value = match &node.value {
                    Some(value) => self.expression(value, scope)?,
                    None => none(span),
                };
                let value = self.rooted(value, &mut body, span);
                body.push(b::stmt(
                    self.resume_method(
                        "resumable_set_pc",
                        vec![unsigned((*next + 1) as u32, span)],
                        span,
                    ),
                    span,
                ));
                outcome(
                    b::name(&value, span),
                    if kind == "asyncgen" {
                        "AsyncYield"
                    } else {
                        "Yield"
                    },
                    span,
                )
            }
            Block::AwaitStart {
                node,
                slot,
                next,
                delegated,
            } => {
                let span = self.span(node);
                body.push(self.frame_line(node));
                let value = self.expression(&node.value, scope)?;
                let value = self.rooted(value, &mut body, span);
                let iterator = self.temporary();
                body.push(b::binding(
                    &iterator,
                    None,
                    Some(b::try_expr(
                        b::call(
                            &path(if *delegated {
                                "get_yield_from_iterator"
                            } else {
                                "get_await_iterator"
                            }),
                            vec![
                                self.heap_ref(span),
                                b::method(b::name(&value, span), "clone", vec![], span),
                            ],
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
                let iter_value = self.rooted(
                    b::try_expr(
                        b::method(b::name(&iterator, span), "get", vec![], span),
                        span,
                    ),
                    &mut body,
                    span,
                );
                body.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![
                            size(*slot, span),
                            b::method(b::name(&iter_value, span), "clone", vec![], span),
                        ],
                        span,
                    ),
                    span,
                ));
                // Native coroutine delegation exposes the coroutine itself;
                // a custom awaitable exposes its returned iterator.
                let is_coroutine = b::binary(
                    r::BinOpKind::Eq,
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "type_of",
                            vec![b::borrow(b::name(&value, span), span)],
                            span,
                        ),
                        span,
                    ),
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "builtin_type",
                            vec![b::name(&path("BuiltinType::Coroutine"), span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                );
                let owner = if *delegated {
                    b::method(b::name(&iter_value, span), "clone", vec![], span)
                } else {
                    b::expr(
                        r::ExprKind::If(
                            is_coroutine,
                            b::block(
                                vec![r::Stmt {
                                    id: r::DUMMY_NODE_ID,
                                    span,
                                    kind: r::StmtKind::Expr(b::method(
                                        b::name(&value, span),
                                        "clone",
                                        vec![],
                                        span,
                                    )),
                                }],
                                span,
                            ),
                            Some(b::method(b::name(&iter_value, span), "clone", vec![], span)),
                        ),
                        span,
                    )
                };
                let owner = self.rooted(owner, &mut body, span);
                body.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![size(*slot + 1, span), b::name(&owner, span)],
                        span,
                    ),
                    span,
                ));
                self.resume_jump(*next, span)
            }
            Block::AwaitDrive {
                node,
                slot,
                next,
                repeat,
                initial,
                delegated,
            } => {
                let span = self.span(node);
                body.push(self.frame_line(node));
                let iterator =
                    self.resume_method("resumable_get_temp", vec![size(*slot, span)], span);
                let iterator = self.rooted(iterator, &mut body, span);
                let input = if *initial {
                    b::call(&path("ResumeInput::Send"), vec![none(span)], span)
                } else {
                    b::method(b::name(input, span), "clone", vec![], span)
                };
                let step = b::try_expr(
                    b::call(
                        &path("resume_await_step"),
                        vec![
                            self.heap_ref(span),
                            b::borrow(b::name(&iterator, span), span),
                            input,
                        ],
                        span,
                    ),
                    span,
                );
                let yielded = "compat_await_yielded";
                let completed = "compat_await_completed";
                let owner =
                    self.resume_method("resumable_get_temp", vec![size(*slot + 1, span)], span);
                let mut yielding = vec![b::stmt(
                    self.resume_method(
                        "resumable_set_pc",
                        vec![unsigned((*repeat + 1) as u32, span)],
                        span,
                    ),
                    span,
                )];
                let owner_name = self.rooted(owner, &mut yielding, span);
                let delegation = if *delegated {
                    "resumable_set_delegate"
                } else {
                    "resumable_set_awaiting"
                };
                yielding.push(b::stmt(
                    self.resume_method(
                        delegation,
                        vec![b::call("Some", vec![b::name(&owner_name, span)], span)],
                        span,
                    ),
                    span,
                ));
                let mut completing = vec![
                    b::stmt(
                        self.resume_method(
                            "resumable_set_temp",
                            vec![size(*slot + 2, span), b::name(completed, span)],
                            span,
                        ),
                        span,
                    ),
                    b::stmt(
                        self.resume_method(delegation, vec![b::name("None", span)], span),
                        span,
                    ),
                ];
                for index in [*slot, *slot + 1] {
                    completing.push(b::stmt(
                        self.resume_method("resumable_clear_temp", vec![size(index, span)], span),
                        span,
                    ));
                }
                b::expr(
                    r::ExprKind::Match(
                        step,
                        vec![
                            arm(
                                variant(
                                    &path("AwaitStep::Yield"),
                                    Some(b::pattern(yielded, false, span)),
                                    span,
                                ),
                                b::block_expr(
                                    yielding,
                                    Some(outcome(
                                        b::name(yielded, span),
                                        if *delegated { "Yield" } else { "AwaitYield" },
                                        span,
                                    )),
                                    span,
                                ),
                                span,
                            ),
                            arm(
                                variant(
                                    &path("AwaitStep::Return"),
                                    Some(b::pattern(completed, false, span)),
                                    span,
                                ),
                                b::block_expr(
                                    completing,
                                    Some(self.resume_jump(*next, span)),
                                    span,
                                ),
                                span,
                            ),
                        ]
                        .into(),
                        r::MatchKind::Prefix,
                    ),
                    span,
                )
            }
            Block::Resume {
                targets,
                returned: is_return,
                next,
                range,
                temporary,
            } => {
                let span = self.span(&Range(*range));
                let value = match temporary {
                    Some(slot) => {
                        self.resume_method("resumable_get_temp", vec![size(*slot, span)], span)
                    }
                    None => b::try_expr(
                        b::call(
                            &path("resume_input_value"),
                            vec![
                                self.heap_ref(span),
                                b::method(b::name(input, span), "clone", vec![], span),
                            ],
                            span,
                        ),
                        span,
                    ),
                };
                let value = self.rooted(value, &mut body, span);
                if let Some(slot) = temporary {
                    body.push(b::stmt(
                        self.resume_method("resumable_clear_temp", vec![size(*slot, span)], span),
                        span,
                    ));
                }
                if *is_return {
                    outcome(
                        b::method(b::name(&value, span), "clone", vec![], span),
                        "Return",
                        span,
                    )
                } else {
                    for target in targets {
                        body.extend(self.assign_target(
                            target,
                            b::method(b::name(&value, span), "clone", vec![], span),
                            scope,
                        )?);
                    }
                    self.resume_jump(*next, span)
                }
            }
            Block::Return { value, range } => {
                let span = self.span(&Range(*range));
                if *range != function_range {
                    body.push(self.frame_line(&Range(*range)));
                }
                let value = match value {
                    Some(value) => self.expression(value, scope)?,
                    None => none(span),
                };
                outcome(value, "Return", span)
            }
        };
        let span = expression.span;
        Ok(b::block_expr(body, Some(expression), span))
    }
}
