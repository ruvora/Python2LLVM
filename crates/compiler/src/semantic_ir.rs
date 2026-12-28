//! Ordered source operations and value identities for the first shared IR region.
//! Integer width and the representation used at its boundary are lowering choices.
use rustpython_parser::ast::{self as p, Ranged};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod records;
pub(crate) mod projection;
pub(crate) mod loops;

pub(crate) fn enabled() -> bool {
    std::env::var_os("PYRUSTC_SEMANTIC_IR").is_none_or(|value| value != "0")
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ValueId(pub(crate) usize);

#[derive(Clone, Copy, Debug)]
pub(crate) enum IntegerOperator {
    Add,
    Subtract,
    Multiply,
    PositiveRemainder,
}

impl IntegerOperator {
    fn from_ast(operator: p::Operator) -> Option<Self> {
        match operator {
            p::Operator::Add => Some(Self::Add),
            p::Operator::Sub => Some(Self::Subtract),
            p::Operator::Mult => Some(Self::Multiply),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(crate) enum Operation {
    ReadLocal(String),
    Integer(i64),
    IntegerBinary(IntegerOperator, ValueId, ValueId),
    // Evaluate the callable before its arguments, even when binding is static.
    ResolveCallee(String),
    Call(ValueId, Vec<ValueId>),
    CallProjection(ValueId, Vec<ValueId>),
    ReadProjection(ValueId, usize),
    ReadField(usize),
    StoreField(usize, ValueId),
}

#[derive(Debug)]
pub(crate) struct Instruction {
    pub(crate) source: p::text_size::TextRange,
    pub(crate) operation: Operation,
}

impl Ranged for Instruction {
    fn range(&self) -> p::text_size::TextRange {
        self.source
    }
}

#[derive(Debug)]
pub(crate) struct Region {
    pub(crate) instructions: Vec<Instruction>,
    pub(crate) result: ValueId,
}

impl Region {
    pub(crate) fn integer_expression(expression: &p::Expr) -> Option<Self> {
        let mut instructions = Vec::new();
        let result = lower_integer(expression, &mut instructions, 0)?;
        matches!(
            instructions[result.0].operation,
            Operation::IntegerBinary(..) | Operation::Call(..)
        )
        .then_some(Self {
            instructions,
            result,
        })
    }

    pub(crate) fn callee(&self, id: ValueId) -> &str {
        let Operation::ResolveCallee(name) = &self.instructions[id.0].operation else {
            unreachable!("a call uses its previously resolved target")
        };
        name
    }

    pub(crate) fn calls(&self) -> impl Iterator<Item = (&str, usize)> {
        self.instructions
            .iter()
            .filter_map(|value| match &value.operation {
                Operation::Call(callee, arguments) => Some((self.callee(*callee), arguments.len())),
                _ => None,
            })
    }
}

fn lower_integer(
    expression: &p::Expr,
    instructions: &mut Vec<Instruction>,
    depth: usize,
) -> Option<ValueId> {
    // Do not add an unbounded recursive pass to the already parsed source tree.
    if depth >= 48 || instructions.len() >= 96 {
        return None;
    }
    let operation = match expression {
        p::Expr::Name(name) => Operation::ReadLocal(name.id.to_string()),
        p::Expr::Constant(value) => {
            let p::Constant::Int(value) = &value.value else {
                return None;
            };
            Operation::Integer(value.to_string().parse().ok()?)
        }
        p::Expr::BinOp(binary) => {
            let operator = IntegerOperator::from_ast(binary.op)?;
            let left = lower_integer(&binary.left, instructions, depth + 1)?;
            let right = lower_integer(&binary.right, instructions, depth + 1)?;
            Operation::IntegerBinary(operator, left, right)
        }
        p::Expr::Call(call) if call.keywords.is_empty() => {
            let p::Expr::Name(callee) = &*call.func else {
                return None;
            };
            let target = push(
                instructions,
                callee.range(),
                Operation::ResolveCallee(callee.id.to_string()),
            );
            let arguments = call
                .args
                .iter()
                .map(|argument| lower_integer(argument, instructions, depth + 1))
                .collect::<Option<Vec<_>>>()?;
            Operation::Call(target, arguments)
        }
        _ => return None,
    };
    Some(push(instructions, expression.range(), operation))
}

fn push(
    instructions: &mut Vec<Instruction>,
    source: p::text_size::TextRange,
    operation: Operation,
) -> ValueId {
    let id = ValueId(instructions.len());
    instructions.push(Instruction { source, operation });
    id
}

pub(crate) struct Function {
    pub(crate) offset: u32,
    pub(crate) parameters: Vec<String>,
    pub(crate) region: Region,
}

#[derive(Default)]
pub(crate) struct Module {
    functions: BTreeMap<String, Function>,
}

impl Module {
    pub(crate) fn new(body: &[p::Stmt]) -> Self {
        let mut module = Self::default();
        for statement in body {
            let p::Stmt::FunctionDef(function) = statement else {
                continue;
            };
            let [p::Stmt::Return(returned)] = function.body.as_slice() else {
                continue;
            };
            let arguments = &function.args;
            if !function.decorator_list.is_empty()
                || !function.type_params.is_empty()
                || arguments.vararg.is_some()
                || arguments.kwarg.is_some()
                || !arguments.kwonlyargs.is_empty()
            {
                continue;
            }
            let positional = arguments.posonlyargs.iter().chain(&arguments.args);
            if positional
                .clone()
                .any(|argument| argument.default.is_some())
            {
                continue;
            }
            let parameters: Vec<_> = positional
                .map(|argument| argument.def.arg.to_string())
                .collect();
            let Some(region) = returned
                .value
                .as_deref()
                .and_then(Region::integer_expression)
            else {
                continue;
            };
            if region
                .instructions
                .iter()
                .any(|value| match &value.operation {
                    Operation::ReadLocal(name) => !parameters.contains(name),
                    Operation::ResolveCallee(name) => parameters.contains(name),
                    _ => false,
                })
            {
                continue;
            }
            module.functions.insert(
                function.name.to_string(),
                Function {
                    offset: function.start().into(),
                    parameters,
                    region,
                },
            );
        }
        module
    }

    pub(crate) fn function(&self, name: &str) -> Option<&Function> {
        self.functions.get(name)
    }

    pub(crate) fn close_calls(&self, root: &Region) -> Option<BTreeSet<String>> {
        let mut complete = BTreeSet::new();
        self.visit_callees(root, &mut BTreeSet::new(), &mut complete)?;
        Some(complete)
    }

    fn visit_callees(
        &self,
        region: &Region,
        active: &mut BTreeSet<String>,
        complete: &mut BTreeSet<String>,
    ) -> Option<()> {
        for (name, arity) in region.calls() {
            let function = self.function(name)?;
            if function.parameters.len() != arity {
                return None;
            }
            if !complete.contains(name) {
                if active.len() + complete.len() >= 32 || !active.insert(name.to_owned()) {
                    return None;
                }
                self.visit_callees(&function.region, active, complete)?;
                active.remove(name);
                complete.insert(name.to_owned());
            }
        }
        Some(())
    }
}
