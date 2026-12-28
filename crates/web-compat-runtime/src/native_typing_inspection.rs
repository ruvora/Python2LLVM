//! Native entries for the two verified typing_inspection 0.4.5 exec templates.
//! This recognizes complete fixed templates, never arbitrary Python expressions.
use crate::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    Identity,
    EitherIdentity,
    Instance,
    Instances,
    False,
}

#[derive(Debug)]
struct Template<'a> {
    name: &'a str,
    return_string: Option<&'a str>,
    check: Check,
}

// The verified upstream callers use ASCII public typing names. Other identifier
// spellings are outside this small factory, not silently reparsed or executed.
fn identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first == b'_' || first.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
        && !matches!(
            name,
            "False"
                | "None"
                | "True"
                | "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "try"
                | "while"
                | "with"
                | "yield"
        )
}

fn template(source: &str) -> RuntimeResult<Template<'_>> {
    let invalid = || {
        RuntimeError::Unsupported(
            "typing_inspection exec source is outside the verified fixed templates",
        )
    };
    let source = source.strip_prefix("\ndef ").ok_or_else(invalid)?;
    let (name, source) = source.split_once("(obj: Any, /) -> ").ok_or_else(invalid)?;
    if !identifier(name) {
        return Err(invalid());
    }
    let (annotation, body) = source.split_once(":\n    return ").ok_or_else(invalid)?;
    let body = body.strip_suffix('\n').ok_or_else(invalid)?;
    let return_string = if annotation == "bool" {
        None
    } else {
        let member = annotation
            .strip_prefix("'TypeIs[")
            .and_then(|value| value.strip_suffix("]'"))
            .filter(|member| identifier(member))
            .ok_or_else(invalid)?;
        Some(&annotation[1..annotation.len() - 1]).filter(|_| !member.is_empty())
    };
    let check = match (return_string.is_some(), body) {
        (false, "obj is _obj") => Check::Identity,
        (false, "obj is _t_obj or obj is _te_obj") => Check::EitherIdentity,
        (true, "isinstance(obj, _obj)") => Check::Instance,
        (true, "isinstance(obj, _objs)") => Check::Instances,
        (_, "False") => Check::False,
        _ => return Err(invalid()),
    };
    Ok(Template {
        name,
        return_string,
        check,
    })
}

impl Heap {
    /// Called only at the two SHA-verified original factory sites. A shadowed
    /// exec still receives the three original operands and owns their effects.
    pub fn source_exec_typing_inspection(
        &mut self,
        module_globals: ObjectHandle,
        source: Value,
        supplied_globals: Value,
        supplied_locals: Value,
    ) -> RuntimeResult<Value> {
        let _roots = [
            self.root(Value::Object(module_globals))?,
            self.root(source.clone())?,
            self.root(supplied_globals.clone())?,
            self.root(supplied_locals.clone())?,
        ];
        let builtins = self
            .current_frame_builtins()?
            .unwrap_or(Value::Object(self.builtins()?));
        let _builtins = self.root(builtins.clone())?;
        if let Some(exec) = exec_override(self, module_globals, &builtins)? {
            let mut arguments = CallArgs::default();
            arguments.positional(source);
            arguments.positional(supplied_globals);
            arguments.positional(supplied_locals);
            return self.call_value(exec, arguments)?.get();
        }
        let text = self.native_unicode(&source)?.ok_or_else(|| {
            RuntimeError::TypeError("exec() arg 1 must be a string, bytes or code object".into())
        })?;
        let plan = template(&text)?;
        let globals = if supplied_globals == Value::None {
            self.module_dict(module_globals)?
        } else if let Some(handle) = supplied_globals
            .object()
            .filter(|handle| self.kind(*handle) == Ok(ObjectKind::Dict))
        {
            handle
        } else {
            return Err(RuntimeError::TypeError(format!(
                "exec() globals must be a dict, not {}",
                self.type_metadata(self.type_of(&supplied_globals)?)?.name
            )));
        };
        let locals = if supplied_locals == Value::None {
            Value::Object(globals)
        } else {
            supplied_locals
        };
        let locals_kind = locals
            .object()
            .map(|handle| self.kind(handle))
            .transpose()?;
        if !matches!(
            locals_kind,
            Some(ObjectKind::Dict | ObjectKind::MappingProxy | ObjectKind::FrameLocalsProxy)
        ) && self
            .lookup_type_attr(self.type_of(&locals)?, "__getitem__")?
            .is_none()
        {
            return Err(RuntimeError::TypeError(format!(
                "exec() locals must be a mapping or None, not {}",
                self.type_metadata(self.type_of(&locals)?)?.name
            )));
        }
        if self
            .dict_get(globals, &Value::from("__builtins__"))?
            .is_none()
        {
            self.dict_set(globals, Value::from("__builtins__"), builtins)?;
        }
        let namespace = self.function_globals_namespace(globals)?;
        let _namespace = self.root(Value::Object(namespace))?;
        let code = match plan.check {
            Check::Identity => identity as NativeCode,
            Check::EitherIdentity => either_identity,
            Check::Instance => instance,
            Check::Instances => instances,
            Check::False => always_false,
        };
        let function = make_function(
            self,
            namespace,
            Some(namespace),
            plan.name,
            plan.name,
            code,
            "obj",
            2,
            &format!("typing_inspection:body:{text}"),
        )?;
        let annotation_environment = if let Some(annotation) = plan.return_string {
            self.tuple(vec![Value::Object(namespace), Value::from(annotation)])?
        } else {
            namespace
        };
        let _annotation_environment = self.root(Value::Object(annotation_environment))?;
        let annotation_code = if plan.return_string.is_some() {
            annotate_string as NativeCode
        } else {
            annotate_bool
        };
        let annotation = make_function(
            self,
            namespace,
            Some(annotation_environment),
            "__annotate__",
            &format!("{}.__annotate__", plan.name),
            annotation_code,
            "format",
            2,
            &format!("typing_inspection:annotations:{text}"),
        )?;
        self.set_function_attribute(
            function.get()?.object().unwrap(),
            "__annotate__",
            annotation.get()?,
        )?;
        // STORE_NAME honors a supplied mapping (including a dict subclass's
        // actual __setitem__), while the function keeps the original globals.
        crate::set_item(self, locals, Value::from(plan.name), function.get()?)?;
        Ok(Value::None)
    }
}

fn exec_override(
    heap: &Heap,
    module: ObjectHandle,
    builtins: &Value,
) -> RuntimeResult<Option<Value>> {
    if let Some(value) = heap.get_attr(module, "exec")? {
        return Ok(Some(value));
    }
    if let Some(handle) = builtins.object() {
        match heap.kind(handle)? {
            ObjectKind::Module => return heap.get_attr(handle, "exec"),
            ObjectKind::Dict if heap.dictionary_native_class(handle)?.is_none() => {
                return heap.dict_get(handle, &Value::from("exec"));
            }
            _ => {}
        }
    }
    match crate::get_item(heap, builtins.clone(), Value::from("exec")) {
        Ok(value) => Ok(Some(value)),
        Err(error) if heap.error_matches(&error, BuiltinType::KeyError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[allow(clippy::too_many_arguments)]
fn make_function(
    heap: &Heap,
    globals: ObjectHandle,
    environment: Option<ObjectHandle>,
    name: &str,
    qualname: &str,
    code: NativeCode,
    parameter: &str,
    line: u32,
    key: &str,
) -> RuntimeResult<RootGuard> {
    let function = heap.function_with_globals(
        NativeFunction {
            code,
            environment,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: qualname.into(),
                signature: Signature {
                    parameters: vec![Parameter::required(
                        parameter,
                        ParameterKind::PositionalOnly,
                    )],
                    ..Default::default()
                },
                ..Default::default()
            },
        },
        globals,
        None,
    )?;
    let function = heap.root(Value::Object(function))?;
    let mut metadata = NativeCodeMetadata::new("<string>", name, qualname, line);
    metadata.native_key = key.into();
    metadata.flags = 3;
    metadata.argcount = 1;
    metadata.posonlyargcount = 1;
    metadata.varnames = vec![parameter.into()];
    let code = heap.allocate_native_code(metadata)?;
    heap.attach_function_code(function.get()?.object().unwrap(), code)?;
    Ok(function)
}

fn namespace(heap: &Heap, environment: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    let environment = environment.ok_or(RuntimeError::Unsupported(
        "missing typing_inspection function globals",
    ))?;
    if heap.kind(environment)? != ObjectKind::Module {
        return Err(RuntimeError::Unsupported(
            "invalid typing_inspection function globals",
        ));
    }
    Ok(environment)
}
fn argument(call: &BoundCall, name: &str) -> RuntimeResult<Value> {
    call.get(name).cloned().ok_or(RuntimeError::Unsupported(
        "invalid typing_inspection bound call",
    ))
}
fn identical(heap: &Heap, left: Value, right: Value) -> RuntimeResult<Value> {
    crate::compare_values(heap, left, right, Comparison::Is)
}
fn identity(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let globals = namespace(heap, env)?;
    identical(
        heap,
        argument(&call, "obj")?,
        heap.source_load_global(globals, "_obj")?,
    )
}
fn either_identity(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let globals = namespace(heap, env)?;
    let obj = argument(&call, "obj")?;
    let first = identical(
        heap,
        obj.clone(),
        heap.source_load_global(globals, "_t_obj")?,
    )?;
    if crate::truthy(heap, &first)? {
        return Ok(first);
    }
    identical(heap, obj, heap.source_load_global(globals, "_te_obj")?)
}
fn check_instance(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    classes: &str,
) -> RuntimeResult<Value> {
    let globals = namespace(heap, env)?;
    // LOAD_GLOBAL occurs before loading the obj and cached class arguments.
    let callable = heap.source_load_global(globals, "isinstance")?;
    let _callable = heap.root(callable.clone())?;
    let mut arguments = CallArgs::default();
    arguments.positional(argument(&call, "obj")?);
    arguments.positional(heap.source_load_global(globals, classes)?);
    heap.call_value(callable, arguments)?.get()
}
fn instance(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    check_instance(heap, env, call, "_obj")
}
fn instances(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    check_instance(heap, env, call, "_objs")
}
fn always_false(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(false))
}
fn annotations(
    heap: &Heap,
    globals: ObjectHandle,
    return_value: Option<Value>,
) -> RuntimeResult<Value> {
    let obj = heap.source_load_global(globals, "Any")?;
    let _obj = heap.root(obj.clone())?;
    let returns = match return_value {
        Some(value) => value,
        None => heap.source_load_global(globals, "bool")?,
    };
    let _returns = heap.root(returns.clone())?;
    let annotations = heap.dict()?;
    let _annotations = heap.root(Value::Object(annotations))?;
    heap.dict_set(annotations, Value::from("obj"), obj)?;
    heap.dict_set(annotations, Value::from("return"), returns)?;
    Ok(Value::Object(annotations))
}
fn annotate_bool(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.check_annotation_format(argument(&call, "format")?)?;
    annotations(heap, namespace(heap, env)?, None)
}
fn annotate_string(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.check_annotation_format(argument(&call, "format")?)?;
    let environment = env.ok_or(RuntimeError::Unsupported(
        "missing typing_inspection annotation captures",
    ))?;
    if heap.kind(environment)? != ObjectKind::Tuple {
        return Err(RuntimeError::Unsupported(
            "typing_inspection literal annotation cloning requires its native captures",
        ));
    }
    let captures = heap.tuple_items(environment)?;
    let [Value::Object(globals), returns @ Value::Unicode(_)] = captures.as_slice() else {
        return Err(RuntimeError::Unsupported(
            "invalid typing_inspection annotation captures",
        ));
    };
    annotations(heap, *globals, Some(returns.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_complete_upstream_templates_are_accepted() {
        for (annotation, body) in [
            ("bool", "obj is _obj"),
            ("bool", "obj is _t_obj or obj is _te_obj"),
            ("bool", "False"),
            ("'TypeIs[TypeVar]'", "isinstance(obj, _obj)"),
            ("'TypeIs[TypeVar]'", "isinstance(obj, _objs)"),
            ("'TypeIs[Missing]'", "False"),
        ] {
            assert!(
                template(&format!(
                    "\ndef is_typing(obj: Any, /) -> {annotation}:\n    return {body}\n"
                ))
                .is_ok()
            );
        }
        for source in [
            "def f(obj: Any, /) -> bool:\n    return False\n",
            "\ndef f(obj: Any, /) -> bool:\n    return False\nprint(1)\n",
            "\ndef f(obj: Any, /) -> bool:\n    return isinstance(obj, _obj)\n",
            "\ndef f(obj: Any, /) -> 'TypeIs[X]':\n    return obj is _obj\n",
            "\ndef f(obj: Any, /) -> bool:\n    return bool(obj)\n",
        ] {
            assert!(template(source).is_err(), "{source}");
        }
    }

    fn args(values: Vec<Value>) -> CallArgs {
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        }
    }
    fn compile(
        heap: &mut Heap,
        module: ObjectHandle,
        globals: ObjectHandle,
        source: &str,
    ) -> RuntimeResult<Value> {
        let locals = heap.dict()?;
        let _locals = heap.root(Value::Object(locals))?;
        heap.source_exec_typing_inspection(
            module,
            Value::from(source),
            Value::Object(globals),
            Value::Object(locals),
        )?;
        heap.dict_get(locals, &Value::from("check"))?
            .ok_or(RuntimeError::Unsupported("missing test function"))
    }
    #[test]
    fn generated_functions_alias_globals_defer_annotations_and_rebind_native_code() {
        Heap::new()
            .native_host_scope(|heap| {
                let module = heap.module("factory")?;
                let globals = heap.dict()?;
                let target = Value::Object(heap.list(vec![])?);
                heap.dict_set(globals, Value::from("_obj"), target.clone())?;
                let function = compile(
                    heap,
                    module,
                    globals,
                    "\ndef check(obj: Any, /) -> bool:\n    return obj is _obj\n",
                )?;
                let _function = heap.root(function.clone())?;
                assert_eq!(
                    heap.type_of(&function)?,
                    heap.builtin_type(BuiltinType::Function)?
                );
                assert_eq!(
                    heap.get_attribute(function.clone(), "__globals__")?.get()?,
                    Value::Object(globals)
                );
                assert_eq!(
                    heap.call_value(function.clone(), args(vec![target.clone()]))?
                        .get()?,
                    Value::Bool(true)
                );
                // Defining the function did not resolve Any. Resolve it lazily now.
                heap.dict_set(globals, Value::from("Any"), Value::from("actual Any"))?;
                let annotations = heap
                    .get_attribute(function.clone(), "__annotations__")?
                    .get()?
                    .object()
                    .unwrap();
                assert_eq!(
                    heap.dict_get(annotations, &Value::from("obj"))?,
                    Some(Value::from("actual Any"))
                );
                assert_eq!(
                    heap.dict_get(annotations, &Value::from("return"))?,
                    Some(Value::Object(heap.builtin_type(BuiltinType::Bool)?))
                );
                heap.dict_set(globals, Value::from("_obj"), Value::None)?;
                assert_eq!(
                    heap.call_value(function.clone(), args(vec![target.clone()]))?
                        .get()?,
                    Value::Bool(false)
                );
                let code = heap.get_attribute(function, "__code__")?.get()?;
                let other_globals = heap.dict()?;
                heap.dict_set(other_globals, Value::from("_obj"), target.clone())?;
                let copied = heap.call(
                    heap.builtin_type(BuiltinType::Function)?,
                    args(vec![code, Value::Object(other_globals)]),
                )?;
                assert_eq!(
                    heap.call_value(copied.get()?, args(vec![target]))?.get()?,
                    Value::Bool(true)
                );
                Ok(())
            })
            .unwrap();
    }
    fn custom_instance(
        heap: &mut Heap,
        _: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        heap.collect()?;
        for value in call.values() {
            heap.validate(value)?;
        }
        Ok(Value::from("custom instance result"))
    }
    #[test]
    fn instance_template_calls_actual_shadowed_isinstance_and_keeps_literal_annotation() {
        Heap::new().native_host_scope(|heap| {
            let module = heap.module("factory")?;
            let globals = heap.dict()?;
            let function = compile(heap, module, globals, "\ndef check(obj: Any, /) -> 'TypeIs[TypeVar]':\n    return isinstance(obj, _objs)\n")?;
            let _function = heap.root(function.clone())?;
            let callable = heap.function(NativeFunction { code: custom_instance, environment: None,
                metadata: FunctionMetadata { name: "instance".into(), signature: Signature { varargs: Some("args".into()), ..Default::default() }, ..Default::default() } })?;
            heap.dict_set(globals, Value::from("isinstance"), Value::Object(callable))?;
            heap.dict_set(globals, Value::from("_objs"), Value::Object(heap.list(vec![])?))?;
            heap.dict_set(globals, Value::from("Any"), Value::None)?;
            let item = Value::Object(heap.list(vec![])?);
            assert_eq!(heap.call_value(function.clone(), args(vec![item]))?.get()?, Value::from("custom instance result"));
            let annotations = heap.get_attribute(function, "__annotations__")?.get()?.object().unwrap();
            assert_eq!(heap.dict_get(annotations, &Value::from("return"))?, Some(Value::from("TypeIs[TypeVar]")));
            Ok(())
        }).unwrap();
    }
    fn overridden_exec(
        heap: &mut Heap,
        _: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        heap.collect()?;
        assert_eq!(call.varargs.len(), 3);
        assert_eq!(call.varargs[0], Value::from("not a template"));
        crate::set_item(
            heap,
            call.varargs[2].clone(),
            Value::from("seen"),
            call.varargs[1].clone(),
        )?;
        Ok(Value::from("exec result"))
    }
    #[test]
    fn actual_exec_override_gets_unchanged_operands_before_template_validation() {
        Heap::new()
            .native_host_scope(|heap| {
                let module = heap.module("factory")?;
                let exec = heap.function(NativeFunction {
                    code: overridden_exec,
                    environment: None,
                    metadata: FunctionMetadata {
                        name: "exec".into(),
                        signature: Signature {
                            varargs: Some("args".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })?;
                heap.set_attr(module, "exec", Value::Object(exec))?;
                let globals = Value::Object(heap.dict()?);
                let locals = heap.dict()?;
                assert_eq!(
                    heap.source_exec_typing_inspection(
                        module,
                        Value::from("not a template"),
                        globals.clone(),
                        Value::Object(locals)
                    )?,
                    Value::from("exec result")
                );
                assert_eq!(heap.dict_get(locals, &Value::from("seen"))?, Some(globals));
                Ok(())
            })
            .unwrap();
    }
}
