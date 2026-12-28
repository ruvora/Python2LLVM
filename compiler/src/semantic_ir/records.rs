//! Closed record regions. A record is owned by one region and can travel through
//! its callees, but no operation exposes its identity or invokes Python.
use super::*;
mod reduction;
pub(crate) use reduction::RecordReduction;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RecordLayout {
    pub(crate) fields: Vec<String>,
}

impl RecordLayout {
    pub(crate) fn ordered(fields: Vec<String>) -> Option<Self> {
        let unique: BTreeSet<_> = fields.iter().collect();
        (unique.len() == fields.len()).then_some(Self { fields })
    }

    fn field(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|field| field == name)
    }
}

pub(crate) enum ProjectionValue {
    Integer(ValueId),
    String(String),
    Bool(bool),
    None,
}

pub(crate) enum Output {
    Scalar(ValueId),
    Projection(RecordLayout, Vec<ProjectionValue>),
}

pub(crate) struct RecordFunction {
    pub(crate) offset: u32,
    pub(crate) layout: String,
    pub(crate) receiver: String,
    pub(crate) parameters: Vec<String>,
    pub(crate) instructions: Vec<Instruction>,
    pub(crate) output: Output,
}

#[derive(Default)]
pub(crate) struct RecordModule {
    pub(crate) layouts: BTreeMap<String, RecordLayout>,
    pub(crate) functions: BTreeMap<String, RecordFunction>,
}

pub(crate) struct ClosedRecord {
    pub(crate) callees: BTreeSet<String>,
    pub(crate) writes: BTreeSet<usize>,
}

impl RecordModule {
    pub(crate) fn new(body: &[p::Stmt]) -> Self {
        let mut module = Self::default();
        for statement in body {
            let p::Stmt::ClassDef(class) = statement else {
                continue;
            };
            if !class.decorator_list.is_empty()
                || !class.type_params.is_empty()
                || !class.keywords.is_empty()
            {
                continue;
            }
            let mut fields = Vec::new();
            for statement in &class.body {
                let p::Stmt::AnnAssign(field) = statement else {
                    continue;
                };
                let p::Expr::Name(name) = field.target.as_ref() else {
                    continue;
                };
                if name.id.as_str().starts_with("__")
                    || annotation(&field.annotation) != Some("int")
                {
                    continue;
                }
                fields.push(name.id.to_string());
            }
            if !fields.is_empty()
                && fields.len() <= 16
                && let Some(layout) = RecordLayout::ordered(fields)
            {
                module.layouts.insert(class.name.to_string(), layout);
            }
        }
        for statement in body {
            let p::Stmt::FunctionDef(function) = statement else {
                continue;
            };
            if let Some(plan) = module.function(function) {
                module.functions.insert(function.name.to_string(), plan);
            }
        }
        module
    }

    fn function(&self, function: &p::StmtFunctionDef) -> Option<RecordFunction> {
        let args = &function.args;
        if !function.decorator_list.is_empty()
            || !function.type_params.is_empty()
            || args.vararg.is_some()
            || args.kwarg.is_some()
            || !args.kwonlyargs.is_empty()
            || function.body.len() > 32
        {
            return None;
        }
        let mut positional = args.posonlyargs.iter().chain(&args.args);
        if positional.clone().any(|arg| arg.default.is_some()) {
            return None;
        }
        let receiver = &positional.next()?.def;
        let layout_name = annotation(receiver.annotation.as_deref()?)?;
        let layout = self.layouts.get(layout_name)?;
        let receiver = receiver.arg.as_str();
        let parameters: Vec<_> = positional.map(|arg| arg.def.arg.as_str()).collect();
        let (p::Stmt::Return(returned), prefix) = function.body.split_last()? else {
            return None;
        };
        let mut builder = Builder {
            receiver,
            layout,
            module: self,
            locals: BTreeMap::new(),
            projections: BTreeMap::new(),
            instructions: Vec::new(),
            inputs: parameters.iter().copied().collect(),
            bindings: parameters.iter().copied().collect(),
        };
        // Class/function globals are read only at checked call edges. A local
        // assignment anywhere in the region shadows such an edge in Python.
        for statement in prefix {
            let (target, _) = assignment(statement)?;
            if let p::Expr::Name(target) = target {
                if target.id.as_str() == receiver {
                    return None;
                }
                builder.bindings.insert(target.id.as_str());
            }
        }
        for statement in prefix {
            let (target, value) = assignment(statement)?;
            let value = builder.expression(value, 0)?;
            match target {
                p::Expr::Name(name) => {
                    builder.locals.insert(name.id.as_str(), value);
                }
                p::Expr::Attribute(attribute) => {
                    let field = builder.field(attribute)?;
                    push(
                        &mut builder.instructions,
                        statement.range(),
                        Operation::StoreField(field, value),
                    );
                }
                _ => return None,
            }
        }
        let output = builder.output(returned.value.as_deref()?)?;
        // The field guard is only needed for functions that actually consume a record.
        if !builder.instructions.iter().any(|instruction| {
            matches!(
                instruction.operation,
                Operation::ReadField(_) | Operation::StoreField(..) | Operation::Call(..)
            )
        }) {
            return None;
        }
        Some(RecordFunction {
            offset: function.start().into(),
            layout: layout_name.into(),
            receiver: receiver.into(),
            parameters: parameters.into_iter().map(str::to_owned).collect(),
            instructions: builder.instructions,
            output,
        })
    }

    pub(crate) fn close(&self, name: &str) -> Option<ClosedRecord> {
        let root = self.functions.get(name)?;
        self.close_region(root, BTreeSet::from([name.to_owned()]))
    }

    fn close_region(&self, root: &RecordFunction, mut active: BTreeSet<String>) -> Option<ClosedRecord> {
        let mut plan = ClosedRecord {
            callees: BTreeSet::new(),
            writes: BTreeSet::new(),
        };
        self.visit(root, &mut active, &mut plan)?;
        Some(plan)
    }

    fn visit(
        &self,
        function: &RecordFunction,
        active: &mut BTreeSet<String>,
        plan: &mut ClosedRecord,
    ) -> Option<()> {
        for instruction in &function.instructions {
            match &instruction.operation {
                Operation::StoreField(index, _) => {
                    plan.writes.insert(*index);
                }
                Operation::Call(id, arguments) | Operation::CallProjection(id, arguments) => {
                    let Operation::ResolveCallee(name) = &function.instructions[id.0].operation
                    else {
                        unreachable!()
                    };
                    let target = self.functions.get(name)?;
                    if target.layout != function.layout
                        || target.parameters.len() != arguments.len()
                        || (matches!(target.output, Output::Projection(..))
                            != matches!(instruction.operation, Operation::CallProjection(..)))
                    {
                        return None;
                    }
                    if !plan.callees.contains(name) {
                        if active.len() + plan.callees.len() >= 32 || !active.insert(name.clone()) {
                            return None;
                        }
                        self.visit(target, active, plan)?;
                        active.remove(name);
                        plan.callees.insert(name.clone());
                    }
                }
                _ => {}
            }
        }
        Some(())
    }
}

fn annotation(expression: &p::Expr) -> Option<&str> {
    let p::Expr::Name(name) = expression else {
        return None;
    };
    Some(name.id.as_str())
}

fn assignment(statement: &p::Stmt) -> Option<(&p::Expr, &p::Expr)> {
    match statement {
        p::Stmt::Assign(assign) => {
            let [target] = assign.targets.as_slice() else { return None };
            Some((target, &assign.value))
        }
        p::Stmt::AnnAssign(assign) if matches!(*assign.target, p::Expr::Name(_))
            && annotation(&assign.annotation) == Some("int") => Some((&assign.target, assign.value.as_deref()?)),
        _ => None,
    }
}

struct Builder<'a> {
    receiver: &'a str,
    layout: &'a RecordLayout,
    module: &'a RecordModule,
    locals: BTreeMap<&'a str, ValueId>,
    projections: BTreeMap<&'a str, (ValueId, &'a str)>,
    instructions: Vec<Instruction>,
    inputs: BTreeSet<&'a str>,
    bindings: BTreeSet<&'a str>,
}

impl<'a> Builder<'a> {
    fn field(&self, attribute: &p::ExprAttribute) -> Option<usize> {
        (annotation(&attribute.value) == Some(self.receiver)).then_some(())?;
        self.layout.field(attribute.attr.as_str())
    }

    fn expression(&mut self, expression: &'a p::Expr, depth: usize) -> Option<ValueId> {
        if depth >= 48 || self.instructions.len() >= 128 {
            return None;
        }
        let operation = match expression {
            p::Expr::Name(name) if self.bindings.contains(name.id.as_str()) => {
                if let Some(id) = self.locals.get(name.id.as_str()) {
                    return Some(*id);
                }
                if !self.inputs.contains(name.id.as_str()) {
                    return None;
                }
                Operation::ReadLocal(name.id.to_string())
            }
            p::Expr::Constant(value) => {
                let p::Constant::Int(number) = &value.value else {
                    return None;
                };
                Operation::Integer(number.to_string().parse().ok()?)
            }
            p::Expr::Attribute(attribute) => Operation::ReadField(self.field(attribute)?),
            p::Expr::Subscript(subscript) => {
                let (value, callee) = *self.projections.get(annotation(&subscript.value)?)?;
                let p::Expr::Constant(key) = subscript.slice.as_ref() else { return None };
                let p::Constant::Str(key) = &key.value else { return None };
                let Output::Projection(layout, values) = &self.module.functions.get(callee)?.output else { return None };
                let index = layout.field(key)?;
                if !matches!(values[index], ProjectionValue::Integer(_)) {
                    return None;
                }
                let lane = values[..index].iter().filter(|value| matches!(value, ProjectionValue::Integer(_))).count();
                Operation::ReadProjection(value, lane)
            }
            p::Expr::BinOp(binary) => {
                let operator = if binary.op == p::Operator::Mod
                    && matches!(binary.right.as_ref(), p::Expr::Constant(constant)
                        if matches!(&constant.value, p::Constant::Int(value)
                            if value.to_string().parse::<i64>().is_ok_and(|value| value > 0)))
                {
                    IntegerOperator::PositiveRemainder
                } else {
                    IntegerOperator::from_ast(binary.op)?
                };
                let left = self.expression(&binary.left, depth + 1)?;
                let right = self.expression(&binary.right, depth + 1)?;
                Operation::IntegerBinary(operator, left, right)
            }
            p::Expr::Call(call) if call.keywords.is_empty() => {
                let (_, callee, arguments) = self.record_call(call, depth)?;
                Operation::Call(callee, arguments)
            }
            _ => return None,
        };
        Some(push(&mut self.instructions, expression.range(), operation))
    }

    fn record_call(&mut self, call: &'a p::ExprCall, depth: usize) -> Option<(&'a str, ValueId, Vec<ValueId>)> {
        let name = annotation(&call.func)?;
        if !call.keywords.is_empty() || name == self.receiver || self.bindings.contains(name) {
            return None;
        }
        let (record, arguments) = call.args.split_first()?;
        if annotation(record) != Some(self.receiver) {
            return None;
        }
        let callee = push(
            &mut self.instructions,
            call.func.range(),
            Operation::ResolveCallee(name.into()),
        );
        let arguments = arguments.iter()
            .map(|value| self.expression(value, depth + 1))
            .collect::<Option<_>>()?;
        Some((name, callee, arguments))
    }

    fn output(&mut self, expression: &'a p::Expr) -> Option<Output> {
        let p::Expr::Dict(dict) = expression else {
            return self.expression(expression, 0).map(Output::Scalar);
        };
        let mut fields = Vec::new();
        let mut values = Vec::new();
        for (key, value) in dict.keys.iter().zip(&dict.values) {
            let p::Expr::Constant(key) = key.as_ref()? else {
                return None;
            };
            let p::Constant::Str(field) = &key.value else {
                return None;
            };
            fields.push(field.clone());
            values.push(match value {
                p::Expr::Constant(constant) => match &constant.value {
                    p::Constant::Str(text) => ProjectionValue::String(text.clone()),
                    p::Constant::Bool(boolean) => ProjectionValue::Bool(*boolean),
                    p::Constant::None => ProjectionValue::None,
                    _ => ProjectionValue::Integer(self.expression(value, 0)?),
                },
                _ => ProjectionValue::Integer(self.expression(value, 0)?),
            });
        }
        Some(Output::Projection(RecordLayout::ordered(fields)?, values))
    }
}
