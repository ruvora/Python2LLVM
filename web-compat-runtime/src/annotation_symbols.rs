//! Native name stringifiers used inside AOT annotation execution.
use crate::*;
mod expression;
pub(crate) use expression::AnnotationExpression;
use expression::{Node, Unary};

#[derive(Clone, Debug)]
pub struct AnnotationSymbolInfo {
    pub class: ObjectHandle,
    pub context: ObjectHandle,
    pub name: String,
    pub cell: Option<ObjectHandle>,
    pub(crate) expression: Option<AnnotationExpression>,
}
impl AnnotationSymbolInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        [self.class, self.context]
            .into_iter()
            .chain(self.cell)
            .map(Value::Object)
            .chain(self.expression.iter().flat_map(AnnotationExpression::edges))
            .collect()
    }
}
impl Heap {
    /// Internal conditional-annotation guard. A stringifier's one yielded
    /// symbolic element compares truthy with every record id in CPython.
    /// Keep this separate from public compound operator support.
    pub fn annotation_symbol_membership(&self, state: &Value) -> RuntimeResult<Option<bool>> {
        self.validate(state)?;
        Ok(state
            .object()
            .filter(|handle| self.kind(*handle) == Ok(ObjectKind::AnnotationSymbol))
            .map(|_| true))
    }
    pub fn annotation_dictionary_type(&self) -> RuntimeResult<ObjectHandle> {
        if let Some(class) = self.cached_native_class("annotationlib._StringifierDict")? {
            return Ok(class);
        }
        let class = self.type_object(TypeMetadata {
            name: "_StringifierDict".into(),
            module: "annotationlib".into(),
            bases: vec![self.builtin_type(BuiltinType::Dict)?],
        })?;
        let _class = self.root(Value::Object(class))?;
        self.set_metaclass(class, Some(self.builtin_type(BuiltinType::Type)?))?;
        for (name, code) in [
            ("__missing__", dictionary_missing as NativeCode),
            ("__new__", dictionary_new as NativeCode),
        ] {
            let function = self.function(NativeFunction {
                code,
                environment: None,
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: format!("_StringifierDict.{name}"),
                    module: "annotationlib".into(),
                    signature: Signature {
                        varargs: Some("args".into()),
                        varkw: Some("kwargs".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })?;
            self.set_attr(class, name, Value::Object(function))?;
        }
        self.cache_native_class("annotationlib._StringifierDict", class)?;
        Ok(class)
    }
    /// Dictionary subscription invokes __missing__; raw dict.get and global
    /// metadata access deliberately continue to use dict_get.
    pub fn dictionary_subscript(
        &self,
        dictionary: ObjectHandle,
        key: Value,
    ) -> RuntimeResult<Value> {
        let _roots = [
            self.root(Value::Object(dictionary))?,
            self.root(key.clone())?,
        ];
        if let Some(value) = self.dict_get(dictionary, &key)? {
            return Ok(value);
        }
        if let Some(class) = self.dictionary_native_class(dictionary)? {
            if let Some(method) = self.lookup_type_attr(class, "__missing__")? {
                let mut heap = self.clone();
                let method = heap.descriptor_get(method, Some(Value::Object(dictionary)), class)?;
                let callable = method
                    .get()?
                    .object()
                    .ok_or_else(|| RuntimeError::TypeError("__missing__ is not callable".into()))?;
                return heap
                    .call(
                        callable,
                        CallArgs {
                            arguments: vec![Argument::Positional(key)],
                        },
                    )?
                    .get();
            }
        }
        let error = self.builtin_exception(BuiltinType::KeyError, vec![key], None)?;
        Err(self.raise(error)?)
    }
    pub(crate) fn native_dictionary_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let class = self
            .dictionary_native_class(handle)?
            .ok_or_else(|| RuntimeError::TypeError("expected native dict subclass".into()))?;
        let receiver = Value::Object(handle);
        let _receiver = self.root(receiver.clone())?;
        let candidate = self.lookup_type_attr(class, name)?;
        if let Some(value) = &candidate {
            if self.has_get(value)? && self.is_data(value)? {
                return self.descriptor_get(value.clone(), Some(receiver), class);
            }
        }
        if let Some(value) = self.get_attr(handle, name)? {
            return self.root(value);
        }
        if let Some(value) = candidate {
            return self.descriptor_get(value, Some(receiver), class);
        }
        match name {
            "__class__" => self.root(Value::Object(class)),
            "__dict__" => self.root(Value::Object(self.dictionary_attribute_dictionary(handle)?)),
            _ => Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            }),
        }
    }
    pub fn annotation_symbol(
        &self,
        context: ObjectHandle,
        name: &str,
        cell: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        self.annotation_context_info(context)?;
        let class = if let Some(class) = self.cached_native_class("annotationlib._Stringifier")? {
            class
        } else {
            let class = self.type_object(TypeMetadata {
                name: "_Stringifier".into(),
                module: "annotationlib".into(),
                bases: vec![self.builtin_type(BuiltinType::Object)?],
            })?;
            let _class = self.root(Value::Object(class))?;
            self.set_metaclass(class, Some(self.builtin_type(BuiltinType::Type)?))?;
            for (name, code) in [
                ("__repr__", name_repr as NativeCode),
                ("__hash__", name_hash),
            ] {
                let function = self.function(NativeFunction {
                    code,
                    environment: None,
                    metadata: FunctionMetadata {
                        name: name.into(),
                        qualname: format!("_Stringifier.{name}"),
                        module: "annotationlib".into(),
                        signature: Signature {
                            varargs: Some("args".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })?;
                self.set_attr(class, name, Value::Object(function))?;
            }
            for name in [
                "__getitem__",
                "__getattr__",
                "__call__",
                "__iter__",
                "__format__",
                "__add__",
                "__radd__",
                "__sub__",
                "__rsub__",
                "__mul__",
                "__rmul__",
                "__truediv__",
                "__rtruediv__",
                "__floordiv__",
                "__rfloordiv__",
                "__pow__",
                "__rpow__",
                "__mod__",
                "__rmod__",
                "__or__",
                "__ror__",
                "__and__",
                "__rand__",
                "__xor__",
                "__rxor__",
                "__lshift__",
                "__rlshift__",
                "__rshift__",
                "__rrshift__",
                "__matmul__",
                "__rmatmul__",
                "__eq__",
                "__ne__",
                "__lt__",
                "__le__",
                "__gt__",
                "__ge__",
                "__pos__",
                "__neg__",
                "__invert__",
            ] {
                let environment = self.tuple(vec![Value::from(name)])?;
                let _environment = self.root(Value::Object(environment))?;
                let function = self.function(NativeFunction {
                    code: compound,
                    environment: Some(environment),
                    metadata: FunctionMetadata {
                        name: name.into(),
                        qualname: format!("_Stringifier.{name}"),
                        module: "annotationlib".into(),
                        signature: Signature {
                            varargs: Some("args".into()),
                            varkw: Some("kwargs".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })?;
                self.set_attr(class, name, Value::Object(function))?;
            }
            self.cache_native_class("annotationlib._Stringifier", class)?;
            class
        };
        let symbol = self.allocate_annotation_symbol(AnnotationSymbolInfo {
            class,
            context,
            name: name.into(),
            cell,
            expression: None,
        })?;
        self.annotation_track_symbol(context, symbol)?;
        Ok(symbol)
    }
    pub fn annotation_load(&self, context: ObjectHandle, name: &str) -> RuntimeResult<Value> {
        let info = self.annotation_context_info(context)?;
        if let Some(value) = self.dict_get(info.lookup_dict, &Value::from(name))? {
            return Ok(value);
        }
        if info.mode == AnnotationMode::Value {
            let builtins = info.captured_builtins.object().ok_or_else(|| {
                RuntimeError::TypeError("annotation builtins must be dict or module".into())
            })?;
            let value = match self.kind(builtins)? {
                ObjectKind::Dict => self.dict_get(builtins, &Value::from(name))?,
                ObjectKind::Module => self.get_attr(builtins, name)?,
                _ => {
                    return Err(RuntimeError::TypeError(
                        "annotation builtins must be dict or module".into(),
                    ));
                }
            };
            if let Some(value) = value {
                return Ok(value);
            }
            let exception = self.builtin_exception(
                BuiltinType::NameError,
                vec![Value::from(format!("name '{name}' is not defined"))],
                None,
            )?;
            self.set_attr(exception, "name", Value::from(name))?;
            return Err(self.raise(exception)?);
        }
        Ok(Value::Object(self.annotation_symbol(context, name, None)?))
    }
    pub fn annotation_store_global(
        &self,
        context: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        let info = self.annotation_context_info(context)?;
        self.dict_set(info.lookup_dict, Value::from(name), value)
    }
    pub fn annotation_delete_global(&self, context: ObjectHandle, name: &str) -> RuntimeResult<()> {
        let info = self.annotation_context_info(context)?;
        if self
            .dict_remove(info.lookup_dict, &Value::from(name))?
            .is_none()
        {
            let error = self.builtin_exception(
                BuiltinType::NameError,
                vec![Value::from(format!("name '{name}' is not defined"))],
                None,
            )?;
            self.set_attr(error, "name", Value::from(name))?;
            return Err(self.raise(error)?);
        }
        Ok(())
    }
    pub fn annotation_lookup_class(
        &self,
        context: ObjectHandle,
        namespace: Value,
        name: &str,
    ) -> RuntimeResult<Value> {
        if let Some(dictionary) = namespace
            .object()
            .filter(|handle| self.kind(*handle) == Ok(ObjectKind::Dict))
        {
            if let Some(value) = self.dict_get(dictionary, &Value::from(name))? {
                return Ok(value);
            }
        } else if !matches!(&namespace,Value::Object(handle) if self.kind(*handle)==Ok(ObjectKind::AnnotationSymbol))
        {
            return Err(RuntimeError::TypeError(
                "annotation class namespace must be dictionary or class-dictionary stringifier"
                    .into(),
            ));
        }
        self.annotation_load(context, name)
    }
    pub(crate) fn annotation_symbol_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let info = self.annotation_symbol_info(handle)?;
        if name == "__class__" {
            return self.root(Value::Object(info.class));
        }
        if let Some(value) = self.lookup_type_attr(info.class, name)? {
            let mut facade = self.clone();
            return facade.descriptor_get(value, Some(Value::Object(handle)), info.class);
        }
        let expression = Node::Attribute(symbol_expression(&info), name.into());
        self.root(annotation_compound(self, &info, expression)?)
    }
}
fn dictionary_missing(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let [receiver, key] = arguments.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(
            "_StringifierDict.__missing__ requires self and key".into(),
        ));
    };
    let dictionary = receiver
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected annotation dictionary".into()))?;
    let context = heap
        .dictionary_missing_context(dictionary)?
        .ok_or_else(|| RuntimeError::TypeError("expected annotation dictionary".into()))?;
    let Value::Unicode(name) = key else {
        return Err(RuntimeError::Unsupported(
            "non-string annotation symbol names are not implemented",
        ));
    };
    Ok(Value::Object(heap.annotation_symbol(
        context,
        &name.to_string(),
        None,
    )?))
}
fn dictionary_new(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(RuntimeError::Unsupported(
        "direct annotationlib._StringifierDict construction is not implemented",
    ))
}
fn name_repr(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let info = symbol_receiver(heap, &call)?;
    if let Some(expression) = info.expression {
        return Ok(Value::from(expression.render(heap, false)?));
    }
    Ok(Value::from(info.name))
}

fn name_hash(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    symbol_receiver(heap, &call)?;
    let handle = call.varargs[0]
        .object()
        .expect("validated annotation symbol");
    Ok(Value::Int(heap.object_address(handle)?.into()))
}

fn symbol_receiver(heap: &Heap, call: &BoundCall) -> RuntimeResult<AnnotationSymbolInfo> {
    let handle = call
        .varargs
        .first()
        .and_then(Value::object)
        .ok_or_else(|| RuntimeError::TypeError("missing annotation stringifier".into()))?;
    heap.annotation_symbol_info(handle)
}

fn symbol_expression(symbol: &AnnotationSymbolInfo) -> AnnotationExpression {
    symbol
        .expression
        .clone()
        .unwrap_or_else(|| AnnotationExpression::new(Node::Name(symbol.name.clone())))
}

fn annotation_compound(
    heap: &Heap,
    symbol: &AnnotationSymbolInfo,
    node: Node,
) -> RuntimeResult<Value> {
    let expression = AnnotationExpression::new(node);
    let _roots = expression
        .edges()
        .into_iter()
        .map(|value| heap.root(value))
        .collect::<RuntimeResult<Vec<_>>>()?;
    let result = heap.allocate_annotation_symbol(AnnotationSymbolInfo {
        class: symbol.class,
        context: symbol.context,
        name: String::new(),
        cell: None,
        expression: Some(expression),
    })?;
    heap.annotation_track_symbol(symbol.context, result)?;
    Ok(Value::Object(result))
}

struct SymbolOperands<'a> {
    heap: &'a Heap,
    context: ObjectHandle,
    mode: AnnotationMode,
}

impl SymbolOperands<'_> {
    fn convert(&self, value: &Value, depth: usize) -> RuntimeResult<AnnotationExpression> {
        let depth = expression::next_depth(self.heap, depth)?;
        let handle = value.object();
        let kind = handle.map(|handle| self.heap.kind(handle)).transpose()?;
        if kind == Some(ObjectKind::AnnotationSymbol) {
            let symbol = self
                .heap
                .annotation_symbol_info(handle.expect("symbol handle"))?;
            if symbol.context != self.context {
                return Err(RuntimeError::Unsupported(
                    "annotation symbols from different contexts cannot be combined",
                ));
            }
            return Ok(symbol_expression(&symbol));
        }
        if kind == Some(ObjectKind::Template) {
            return Err(RuntimeError::Unsupported(
                "annotation Template AST rendering is not implemented",
            ));
        }
        if self.mode == AnnotationMode::String
            || matches!(
                value,
                Value::None | Value::Unicode(_) | Value::Int(_) | Value::Float(_) | Value::Bool(_)
            )
            || self.heap.type_of(value)? == self.heap.builtin_type(BuiltinType::Complex)?
        {
            return Ok(AnnotationExpression::new(Node::Constant(value.clone())));
        }
        let convert_items = |items: Vec<Value>| {
            items
                .iter()
                .map(|item| self.convert(item, depth))
                .collect::<RuntimeResult<Vec<_>>>()
        };
        let node = match (kind, handle) {
            (Some(ObjectKind::List), Some(handle))
                if self.heap.list_native_class(handle)?.is_none() =>
            {
                Node::List(convert_items(self.heap.list_items(handle)?)?)
            }
            (Some(ObjectKind::Tuple), Some(handle))
                if self.heap.tuple_native_class(handle)?.is_none() =>
            {
                Node::Tuple(convert_items(self.heap.tuple_items(handle)?)?)
            }
            (Some(ObjectKind::Set), Some(handle))
                if self.heap.type_of(value)? == self.heap.builtin_type(BuiltinType::Set)? =>
            {
                Node::Set(convert_items(self.heap.set_items(handle)?)?)
            }
            (Some(ObjectKind::Dict), Some(handle))
                if self.heap.dictionary_native_class(handle)?.is_none() =>
            {
                let entries = self
                    .heap
                    .dict_items(handle)?
                    .iter()
                    .map(|(key, value)| {
                        Ok((self.convert(key, depth)?, self.convert(value, depth)?))
                    })
                    .collect::<RuntimeResult<_>>()?;
                Node::Dict(entries)
            }
            _ => Node::Capture(
                self.heap.annotation_next_extra_name(self.context)?,
                value.clone(),
            ),
        };
        Ok(AnnotationExpression::new(node))
    }

    fn slice_item(&self, value: &Value) -> RuntimeResult<AnnotationExpression> {
        if let Some([start, stop, step]) = crate::slice_objects::item_parts(self.heap, value)? {
            let convert = |part: &Value| {
                if *part == Value::None {
                    return Ok(None);
                }
                self.convert(part, 200).map(Some)
            };
            return Ok(AnnotationExpression::new(Node::Slice([
                convert(&start)?,
                convert(&stop)?,
                convert(&step)?,
            ])));
        }
        self.convert(value, 200)
    }

    fn subscript(&self, value: &Value) -> RuntimeResult<AnnotationExpression> {
        if let Some(handle) = value
            .object()
            .filter(|handle| self.heap.kind(*handle) == Ok(ObjectKind::Tuple))
        {
            let items = self
                .heap
                .tuple_items(handle)?
                .iter()
                .map(|value| self.slice_item(value))
                .collect::<RuntimeResult<_>>()?;
            return Ok(AnnotationExpression::new(Node::Tuple(items)));
        }
        self.slice_item(value)
    }
}

fn compound(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let info = symbol_receiver(heap, &call)?;
    let receiver = symbol_expression(&info);
    let environment = heap.tuple_items(env.expect("stringifier slot environment"))?;
    let [Value::Unicode(slot)] = environment.as_slice() else {
        unreachable!("stringifier environment must contain the slot name");
    };
    let slot = slot.to_string();
    let args = &call.varargs[1..];
    let operand = SymbolOperands {
        heap,
        context: info.context,
        mode: heap.annotation_context_info(info.context)?.mode,
    };
    let argument = || {
        if let [argument] = args {
            if call.varkw.is_empty() {
                return Ok(argument);
            }
        }
        Err(RuntimeError::TypeError(format!(
            "_Stringifier.{slot} expects one operand"
        )))
    };
    let unary = || {
        if args.is_empty() && call.varkw.is_empty() {
            return Ok(());
        }
        Err(RuntimeError::TypeError(format!(
            "_Stringifier.{slot} expects no operands"
        )))
    };
    use BinaryOperator::*;
    let node = match slot.as_str() {
        "__getitem__" => {
            let index = argument()?;
            if info.expression.is_none() && info.name == "__classdict__" {
                let error = heap.builtin_exception(BuiltinType::KeyError, vec![], None)?;
                return Err(heap.raise(error)?);
            }
            Node::Subscript(receiver, operand.subscript(index)?)
        }
        "__getattr__" => {
            let Value::Unicode(name) = argument()? else {
                return Err(RuntimeError::TypeError(
                    "attribute name must be string".into(),
                ));
            };
            Node::Attribute(receiver, name.to_string())
        }
        "__call__" => {
            let args = args
                .iter()
                .map(|value| operand.convert(value, 200))
                .collect::<RuntimeResult<_>>()?;
            let keywords = call
                .varkw
                .iter()
                .map(|(key, value)| Ok((key.clone(), operand.convert(value, 200)?)))
                .collect::<RuntimeResult<_>>()?;
            Node::Call(receiver, args, keywords)
        }
        "__iter__" => {
            unary()?;
            let starred = annotation_compound(heap, &info, Node::Starred(receiver))?;
            let sequence = Value::Object(heap.tuple(vec![starred])?);
            return crate::get_iterator(heap, sequence)?.get();
        }
        "__format__" => {
            argument()?;
            return Err(RuntimeError::TypeError(
                "Cannot stringify annotation containing string formatting".into(),
            ));
        }
        "__pos__" | "__neg__" | "__invert__" => {
            unary()?;
            let operator = match slot.as_str() {
                "__pos__" => Unary::Positive,
                "__neg__" => Unary::Negative,
                _ => Unary::Invert,
            };
            Node::Unary(operator, receiver)
        }
        "__eq__" | "__ne__" | "__lt__" | "__le__" | "__gt__" | "__ge__" => {
            let operator = match slot.as_str() {
                "__eq__" => Comparison::Equal,
                "__ne__" => Comparison::NotEqual,
                "__lt__" => Comparison::Less,
                "__le__" => Comparison::LessEqual,
                "__gt__" => Comparison::Greater,
                _ => Comparison::GreaterEqual,
            };
            Node::Compare(operator, receiver, operand.convert(argument()?, 200)?)
        }
        slot => {
            let operator = match slot {
                "__add__" | "__radd__" => Add,
                "__sub__" | "__rsub__" => Subtract,
                "__mul__" | "__rmul__" => Multiply,
                "__matmul__" | "__rmatmul__" => MatrixMultiply,
                "__truediv__" | "__rtruediv__" => TrueDivide,
                "__floordiv__" | "__rfloordiv__" => FloorDivide,
                "__mod__" | "__rmod__" => Modulo,
                "__pow__" | "__rpow__" => Power,
                "__or__" | "__ror__" => BitOr,
                "__and__" | "__rand__" => BitAnd,
                "__xor__" | "__rxor__" => BitXor,
                "__lshift__" | "__rlshift__" => LeftShift,
                "__rshift__" | "__rrshift__" => RightShift,
                _ => unreachable!("unregistered annotation stringifier slot"),
            };
            let other = operand.convert(argument()?, 200)?;
            if slot.starts_with("__r") && slot != "__rshift__" {
                Node::Binary(operator, other, receiver)
            } else {
                Node::Binary(operator, receiver, other)
            }
        }
    };
    annotation_compound(heap, &info, node)
}
