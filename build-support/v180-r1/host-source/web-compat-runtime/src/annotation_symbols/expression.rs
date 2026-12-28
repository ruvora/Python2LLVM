use crate::*;
use std::rc::Rc;

/// An expression assembled by executing compiled annotation operations on
/// symbols. Its text is an output, never an input to the evaluator.
#[derive(Clone, Debug)]
pub(crate) struct AnnotationExpression(Rc<Node>);

#[derive(Debug)]
pub(super) enum Node {
    Name(String),
    Constant(Value),
    Capture(String, Value),
    Attribute(AnnotationExpression, String),
    Subscript(AnnotationExpression, AnnotationExpression),
    Slice([Option<AnnotationExpression>; 3]),
    Call(
        AnnotationExpression,
        Vec<AnnotationExpression>,
        Vec<(String, AnnotationExpression)>,
    ),
    Binary(BinaryOperator, AnnotationExpression, AnnotationExpression),
    Compare(Comparison, AnnotationExpression, AnnotationExpression),
    Unary(Unary, AnnotationExpression),
    Starred(AnnotationExpression),
    List(Vec<AnnotationExpression>),
    Tuple(Vec<AnnotationExpression>),
    Set(Vec<AnnotationExpression>),
    Dict(Vec<(AnnotationExpression, AnnotationExpression)>),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Unary {
    Positive,
    Negative,
    Invert,
}

const COMPARE: u8 = 1;
const BIT_OR: u8 = 2;
const FACTOR: u8 = 8;
const POWER: u8 = 9;
const ATOM: u8 = 10;
const MAX_DEPTH: usize = 200;

fn binary_operator(operator: BinaryOperator) -> (&'static str, u8) {
    use BinaryOperator::*;
    match operator {
        BitOr => ("|", BIT_OR),
        BitXor => ("^", 3),
        BitAnd => ("&", 4),
        LeftShift => ("<<", 5),
        RightShift => (">>", 5),
        Add => ("+", 6),
        Subtract => ("-", 6),
        Multiply => ("*", 7),
        MatrixMultiply => ("@", 7),
        TrueDivide => ("/", 7),
        FloorDivide => ("//", 7),
        Modulo => ("%", 7),
        Power => ("**", POWER),
    }
}

fn compare_operator(operator: Comparison) -> RuntimeResult<&'static str> {
    use Comparison::*;
    Ok(match operator {
        Equal => "==",
        NotEqual => "!=",
        Less => "<",
        LessEqual => "<=",
        Greater => ">",
        GreaterEqual => ">=",
        _ => {
            return Err(RuntimeError::Unsupported(
                "unsupported symbolic comparison operator",
            ));
        }
    })
}

impl AnnotationExpression {
    pub(super) fn new(node: Node) -> Self {
        Self(Rc::new(node))
    }

    fn captures_or_constants(&self, include_constants: bool) -> Vec<(Option<String>, Value)> {
        let mut values = Vec::new();
        let mut pending = vec![self];
        let mut seen = std::collections::HashSet::new();
        while let Some(expression) = pending.pop() {
            if !seen.insert(Rc::as_ptr(&expression.0)) {
                continue;
            }
            match expression.0.as_ref() {
                Node::Capture(name, value) => values.push((Some(name.clone()), value.clone())),
                Node::Constant(value) if include_constants => values.push((None, value.clone())),
                Node::Name(_) | Node::Constant(_) => {}
                Node::Attribute(value, _) | Node::Unary(_, value) | Node::Starred(value) => {
                    pending.push(value)
                }
                Node::Subscript(left, right)
                | Node::Binary(_, left, right)
                | Node::Compare(_, left, right) => {
                    pending.extend([right, left]);
                }
                Node::Slice(values) => pending.extend(values.iter().rev().flatten()),
                Node::Call(callee, args, keywords) => {
                    pending.extend(keywords.iter().rev().map(|(_, value)| value));
                    pending.extend(args.iter().rev());
                    pending.push(callee);
                }
                Node::List(values) | Node::Tuple(values) | Node::Set(values) => {
                    pending.extend(values.iter().rev())
                }
                Node::Dict(entries) => {
                    for (key, value) in entries.iter().rev() {
                        pending.extend([value, key]);
                    }
                }
            }
        }
        values
    }

    pub(crate) fn edges(&self) -> Vec<Value> {
        self.captures_or_constants(true)
            .into_iter()
            .map(|(_, value)| value)
            .collect()
    }

    pub(crate) fn extra_names(&self, heap: &Heap) -> RuntimeResult<Option<ObjectHandle>> {
        let captures = self.captures_or_constants(false);
        if captures.is_empty() {
            return Ok(None);
        }
        let dictionary = heap.dict()?;
        let _dictionary = heap.root(Value::Object(dictionary))?;
        for (name, value) in captures {
            heap.dict_set(dictionary, Value::from(name.expect("capture name")), value)?;
        }
        Ok(Some(dictionary))
    }

    pub(crate) fn render(&self, heap: &mut Heap, resolve: bool) -> RuntimeResult<String> {
        self.render_at(heap, resolve, 0, MAX_DEPTH)
    }

    pub(crate) fn evaluate(
        &self,
        heap: &Heap,
        locals: ObjectHandle,
        globals: ObjectHandle,
    ) -> RuntimeResult<Value> {
        self.evaluate_at(heap, locals, globals, MAX_DEPTH)?.get()
    }

    fn evaluate_at(
        &self,
        heap: &Heap,
        locals: ObjectHandle,
        globals: ObjectHandle,
        depth: usize,
    ) -> RuntimeResult<RootGuard> {
        let depth = next_depth(heap, depth)?;
        let child = |expression: &Self| expression.evaluate_at(heap, locals, globals, depth);
        let items = |values: &[Self]| -> RuntimeResult<Vec<RootGuard>> {
            let mut result = Vec::new();
            for value in values {
                if let Node::Starred(value) = value.0.as_ref() {
                    let value = child(value)?;
                    let iterator = crate::get_iterator(heap, value.get()?)?;
                    let iterator_value = iterator.get()?;
                    while let Some(part) = crate::iterator_next(heap, &iterator_value)? {
                        result.push(part);
                    }
                } else {
                    result.push(child(value)?);
                }
            }
            Ok(result)
        };
        let value = match self.0.as_ref() {
            Node::Name(name) | Node::Capture(name, _) => lookup_name(heap, locals, globals, name)?,
            Node::Constant(value) => value.clone(),
            Node::Attribute(value, name) => {
                return heap.clone().get_attribute(child(value)?.get()?, name);
            }
            Node::Subscript(value, index) => {
                let value = child(value)?;
                let index = child(index)?;
                crate::get_item(heap, value.get()?, index.get()?)?
            }
            Node::Slice(values) => {
                let roots = values
                    .iter()
                    .map(|value| value.as_ref().map(child).transpose())
                    .collect::<RuntimeResult<Vec<_>>>()?;
                let mut arguments = CallArgs::default();
                for root in roots.iter() {
                    arguments.positional(
                        root.as_ref()
                            .map(RootGuard::get)
                            .transpose()?
                            .unwrap_or(Value::None),
                    );
                }
                return heap.construct_slice(&arguments);
            }
            Node::Call(function, args, keywords) => {
                let function = child(function)?;
                let mut arguments = CallArgs::default();
                let mut roots = items(args)?;
                for arg in &roots {
                    arguments.positional(arg.get()?);
                }
                for (name, value) in keywords {
                    let value = child(value)?;
                    arguments.keyword(name, value.get()?);
                    roots.push(value);
                }
                return heap.clone().call_value(function.get()?, arguments);
            }
            Node::Binary(operator, left, right) => {
                let left = child(left)?;
                let right = child(right)?;
                crate::binary_operation(heap, left.get()?, right.get()?, *operator)?
            }
            Node::Compare(operator, left, right) => {
                let left = child(left)?;
                let right = child(right)?;
                crate::compare_values(heap, left.get()?, right.get()?, *operator)?
            }
            Node::Unary(operator, value) => {
                let value = child(value)?.get()?;
                match operator {
                    Unary::Positive => crate::positive(heap, value)?,
                    Unary::Negative => crate::negate(heap, value)?,
                    Unary::Invert => crate::invert(heap, value)?,
                }
            }
            Node::Starred(_) => {
                return Err(RuntimeError::Unsupported(
                    "standalone starred ForwardRef evaluation is not implemented",
                ));
            }
            Node::List(values) | Node::Set(values) | Node::Tuple(values) => {
                let roots = items(values)?;
                let values = roots
                    .iter()
                    .map(RootGuard::get)
                    .collect::<RuntimeResult<Vec<_>>>()?;
                let handle = match self.0.as_ref() {
                    Node::List(_) => heap.list(values)?,
                    Node::Set(_) => heap.set_from_values(values)?,
                    _ => heap.tuple(values)?,
                };
                Value::Object(handle)
            }
            Node::Dict(entries) => {
                let dictionary = heap.dict()?;
                let root = heap.root(Value::Object(dictionary))?;
                for (key, value) in entries {
                    let key = child(key)?;
                    let value = child(value)?;
                    heap.dict_set(dictionary, key.get()?, value.get()?)?;
                }
                return Ok(root);
            }
        };
        heap.root(value)
    }

    fn render_at(
        &self,
        heap: &mut Heap,
        resolve: bool,
        required: u8,
        depth: usize,
    ) -> RuntimeResult<String> {
        let depth = next_depth(heap, depth)?;
        let mut child =
            |value: &Self, precedence| value.render_at(heap, resolve, precedence, depth);
        let (text, precedence) = match self.0.as_ref() {
            Node::Name(name) => (name.clone(), ATOM),
            Node::Capture(_, value) if resolve => (heap.annotation_type_repr(value.clone())?, ATOM),
            Node::Capture(name, _) => (name.clone(), ATOM),
            Node::Constant(value) => (constant_repr(heap, value)?, ATOM),
            Node::Attribute(value, name) => (format!("{}.{name}", child(value, ATOM)?), ATOM),
            Node::Subscript(value, index) => {
                let receiver = child(value, ATOM)?;
                let index = match index.0.as_ref() {
                    Node::Tuple(items) if !items.is_empty() => comma_items(items, &mut child)?,
                    _ => child(index, 0)?,
                };
                (format!("{receiver}[{index}]"), ATOM)
            }
            Node::Slice([start, stop, step]) => {
                let mut text = start
                    .as_ref()
                    .map(|item| child(item, 0))
                    .transpose()?
                    .unwrap_or_default();
                text.push(':');
                if let Some(stop) = stop {
                    text.push_str(&child(stop, 0)?);
                }
                if let Some(step) = step {
                    text.push(':');
                    text.push_str(&child(step, 0)?);
                }
                (text, ATOM)
            }
            Node::Call(value, args, keywords) => {
                let receiver = child(value, ATOM)?;
                let mut items = args
                    .iter()
                    .map(|value| child(value, 0))
                    .collect::<RuntimeResult<Vec<_>>>()?;
                for (key, value) in keywords {
                    items.push(format!("{key}={}", child(value, 0)?));
                }
                (format!("{receiver}({})", items.join(", ")), ATOM)
            }
            Node::Binary(operator, left, right) => {
                let (symbol, precedence) = binary_operator(*operator);
                let right_associative = matches!(operator, BinaryOperator::Power);
                let left = child(left, precedence + u8::from(right_associative))?;
                let right = child(right, precedence + u8::from(!right_associative))?;
                (format!("{left} {symbol} {right}"), precedence)
            }
            Node::Compare(operator, left, right) => {
                let symbol = compare_operator(*operator)?;
                let left = child(left, COMPARE + 1)?;
                let right = child(right, COMPARE + 1)?;
                (format!("{left} {symbol} {right}"), COMPARE)
            }
            Node::Unary(operator, value) => {
                let token = match operator {
                    Unary::Positive => '+',
                    Unary::Negative => '-',
                    Unary::Invert => '~',
                };
                (format!("{token}{}", child(value, FACTOR)?), FACTOR)
            }
            Node::Starred(value) => (format!("*{}", child(value, BIT_OR)?), 0),
            Node::List(values) | Node::Set(values) | Node::Tuple(values) => {
                let items = match self.0.as_ref() {
                    Node::Tuple(_) => format!("({})", comma_items(values, &mut child)?),
                    Node::Set(_) if values.is_empty() => "{*()}".into(),
                    Node::Set(_) => format!("{{{}}}", joined_items(values, &mut child)?),
                    _ => format!("[{}]", joined_items(values, &mut child)?),
                };
                (items, ATOM)
            }
            Node::Dict(entries) => {
                let items = entries
                    .iter()
                    .map(|(key, value)| Ok(format!("{}: {}", child(key, 0)?, child(value, 0)?)))
                    .collect::<RuntimeResult<Vec<_>>>()?;
                (format!("{{{}}}", items.join(", ")), ATOM)
            }
        };
        Ok(if precedence < required {
            format!("({text})")
        } else {
            text
        })
    }
}

fn lookup_name(
    heap: &Heap,
    locals: ObjectHandle,
    globals: ObjectHandle,
    name: &str,
) -> RuntimeResult<Value> {
    let key = Value::from(name);
    // A compiled expression uses subscript for local names. Only a missing
    // key should continue to the global and builtin namespaces.
    match crate::get_item(heap, Value::Object(locals), key.clone()) {
        Ok(value) => return Ok(value),
        Err(error) if heap.error_matches(&error, BuiltinType::KeyError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
        }
        Err(error) => return Err(error),
    }
    for dictionary in [globals, heap.builtins()?] {
        if let Some(value) = heap.dict_get(dictionary, &key)? {
            return Ok(value);
        }
    }
    let error = heap.builtin_exception(
        BuiltinType::NameError,
        vec![Value::from(format!("name '{name}' is not defined"))],
        None,
    )?;
    heap.set_attr(error, "name", key)?;
    Err(heap.raise(error)?)
}

fn joined_items(
    values: &[AnnotationExpression],
    render: &mut impl FnMut(&AnnotationExpression, u8) -> RuntimeResult<String>,
) -> RuntimeResult<String> {
    Ok(values
        .iter()
        .map(|value| render(value, 0))
        .collect::<RuntimeResult<Vec<_>>>()?
        .join(", "))
}

fn comma_items(
    values: &[AnnotationExpression],
    render: &mut impl FnMut(&AnnotationExpression, u8) -> RuntimeResult<String>,
) -> RuntimeResult<String> {
    let mut result = joined_items(values, render)?;
    if values.len() == 1 {
        result.push(',');
    }
    Ok(result)
}

pub(super) fn next_depth(heap: &Heap, depth: usize) -> RuntimeResult<usize> {
    if let Some(depth) = depth.checked_sub(1) {
        return Ok(depth);
    }
    let error = heap.builtin_exception(
        BuiltinType::RecursionError,
        vec![Value::from("maximum recursion depth exceeded")],
        None,
    )?;
    Err(heap.raise(error)?)
}

fn constant_repr(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    match value {
        Value::Float(value) if value.is_infinite() => Ok(if value.is_sign_negative() {
            "-1e309"
        } else {
            "1e309"
        }
        .into()),
        Value::Float(value) if value.is_nan() => Ok("(1e309-1e309)".into()),
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::Ellipsis => Ok("...".into()),
        _ => crate::representation_value(heap, value),
    }
}
