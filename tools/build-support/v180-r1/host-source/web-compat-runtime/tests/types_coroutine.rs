use pyrustc_web_compat_runtime::*;

fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn metadata() -> NativeCodeMetadata {
    let mut code =
        NativeCodeMetadata::new("iterable_coroutine_fixture.py", "generator", "generator", 1);
    code.flags = 35;
    code.native_key = "native-test/iterable-coroutine/generator".into();
    code
}
fn resume(
    heap: &mut Heap,
    owner: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    let value = resume_input_value(heap, input)?;
    match heap.resumable_pc(owner)? {
        0 => {
            heap.resumable_set_pc(owner, 1)?;
            Ok(ResumeOutcome::Yield(Value::None))
        }
        _ => Ok(ResumeOutcome::Return(value)),
    }
}
fn factory(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let globals = env.unwrap();
    let locals = heap.locals_storage(vec![])?;
    heap.set_frame_code(
        metadata(),
        1,
        0,
        Value::Object(heap.module_dict(globals)?),
        Value::Object(locals),
    )?;
    Ok(Value::Object(heap.generator_new_resumable(
        resume,
        metadata(),
        globals,
        locals,
        0,
        0,
    )?))
}
fn function(heap: &Heap) -> RuntimeResult<ObjectHandle> {
    let globals = heap.module("iterable_coroutine_fixture")?;
    let function = heap.source_function(
        NativeFunction {
            code: factory,
            environment: Some(globals),
            metadata: FunctionMetadata {
                name: "generator".into(),
                qualname: "generator".into(),
                ..Default::default()
            },
        },
        globals,
        None,
    )?;
    let code = heap.native_code(metadata())?;
    heap.attach_function_code(function, code)?;
    Ok(function)
}
fn decorate(heap: &mut Heap, function: Value) -> RuntimeResult<Value> {
    let module = heap.import_module("types")?;
    let coroutine = heap.get_attribute(module.get()?, "coroutine")?;
    heap.call_value(coroutine.get()?, args(vec![function]))?
        .get()
}
fn stopped(heap: &Heap, error: RuntimeError) -> RuntimeResult<Value> {
    let RuntimeError::Raised(exception) = error else {
        panic!()
    };
    assert!(heap.exception_matches(exception, heap.builtin_type(BuiltinType::StopIteration)?)?);
    let result = heap.exception_info(exception)?.value;
    heap.clear_exception(exception)?;
    Ok(result)
}

#[test]
fn code_replacement_is_per_function_and_await_uses_the_real_generator_and_code_identity() {
    Heap::new()
        .native_host_scope(|heap| {
            let function = function(heap)?;
            let old_code = heap
                .get_attribute(Value::Object(function), "__code__")?
                .get()?
                .object()
                .unwrap();
            let old = heap.call(function, CallArgs::default())?;
            assert_eq!(
                decorate(heap, Value::Object(function))?,
                Value::Object(function)
            );
            let new_code = heap
                .get_attribute(Value::Object(function), "__code__")?
                .get()?
                .object()
                .unwrap();
            assert_ne!(old_code, new_code);
            assert_eq!(heap.code_info(old_code)?.flags & 0x100, 0);
            assert_ne!(heap.code_info(new_code)?.flags & 0x100, 0);
            assert_eq!(
                decorate(heap, Value::Object(function))?,
                Value::Object(function)
            );
            assert_eq!(
                heap.get_attribute(Value::Object(function), "__code__")?
                    .get()?,
                Value::Object(new_code)
            );
            let generator = heap.call(function, CallArgs::default())?;
            let handle = generator.get()?.object().unwrap();
            assert_eq!(
                heap.generator_info(old.get()?.object().unwrap())?.code,
                old_code
            );
            assert_eq!(heap.generator_info(handle)?.code, new_code);
            let frame = heap.generator_info(handle)?.frame.unwrap();
            assert_eq!(heap.frame_info(frame)?.code, new_code);
            assert_eq!(
                get_await_iterator(heap, generator.get()?)?.get()?,
                generator.get()?
            );
            assert!(get_await_iterator(heap, old.get()?).is_err());
            assert_eq!(heap.generator_next(handle)?.get()?, Value::None);
            heap.collect()?;
            assert_eq!(
                stopped(
                    heap,
                    heap.generator_send(handle, Value::from(7)).err().unwrap()
                )?,
                Value::from(7)
            );
            Ok(())
        })
        .unwrap();
}

fn normal(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.get_attr(env.unwrap(), "result")?
        .ok_or(RuntimeError::RuntimeError("missing result".into()))
}
#[test]
fn ordinary_wrappers_preserve_scalar_results_and_wrap_plain_generators_without_changing_their_flags()
 {
    Heap::new()
        .native_host_scope(|heap| {
            let globals = heap.module("ordinary_coroutine_fixture")?;
            heap.set_attr(globals, "result", Value::from(8))?;
            let original = heap.function_with_globals(
                NativeFunction {
                    code: normal,
                    environment: Some(globals),
                    metadata: FunctionMetadata {
                        name: "normal".into(),
                        qualname: "normal".into(),
                        ..Default::default()
                    },
                },
                globals,
                None,
            )?;
            heap.set_attribute(Value::Object(original), "marker", Value::from("copied"))?;
            let wrapped = decorate(heap, Value::Object(original))?;
            assert_ne!(wrapped, Value::Object(original));
            assert_eq!(
                heap.get_attribute(wrapped.clone(), "__wrapped__")?.get()?,
                Value::Object(original)
            );
            assert_eq!(
                heap.get_attribute(wrapped.clone(), "marker")?.get()?,
                Value::from("copied")
            );
            assert_eq!(
                heap.call_value(wrapped.clone(), CallArgs::default())?
                    .get()?,
                Value::from(8)
            );
            let generator_function = function(heap)?;
            let generator = heap.call(generator_function, CallArgs::default())?;
            heap.set_attr(globals, "result", generator.get()?)?;
            let value = heap.call_value(wrapped, CallArgs::default())?;
            assert_eq!(
                heap.type_metadata(heap.type_of(&value.get()?)?)?.name,
                "_GeneratorWrapper"
            );
            let iterator = get_await_iterator(heap, value.get()?)?;
            assert_eq!(iterator.get()?, generator.get()?);
            assert_eq!(
                heap.code_info(
                    heap.generator_info(generator.get()?.object().unwrap())?
                        .code
                )?
                .flags
                    & 0x100,
                0
            );
            assert_eq!(next_value(heap, &iterator.get()?)?.get()?, Value::None);
            assert_eq!(
                stopped(heap, next_value(heap, &iterator.get()?).err().unwrap())?,
                Value::None
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn iterable_coroutine_throw_uses_existing_native_exception_and_suspension_state() {
    Heap::new()
        .native_host_scope(|heap| {
            let function = function(heap)?;
            decorate(heap, Value::Object(function))?;
            let generator = heap.call(function, CallArgs::default())?;
            let handle = generator.get()?.object().unwrap();
            heap.generator_next(handle)?;
            let exception =
                heap.builtin_exception(BuiltinType::ValueError, vec![Value::from("sent")], None)?;
            let result = heap
                .generator_throw(handle, Value::Object(exception))
                .err()
                .unwrap();
            assert!(matches!(result, RuntimeError::Raised(error) if error == exception));
            heap.clear_exception(exception)?;
            assert_eq!(heap.generator_info(handle)?.state, GeneratorState::Closed);
            Ok(())
        })
        .unwrap();
}
