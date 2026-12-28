//! Native per-Heap Python exit callbacks; no process-global Python values.
use crate::*;
use std::io::Write;

#[derive(Clone)]
pub(crate) struct Entry {
    pub id: u64,
    pub callback: Value,
    pub arguments: CallArgs,
}
impl Entry {
    pub(crate) fn edges(&self) -> impl Iterator<Item = Value> + '_ {
        std::iter::once(self.callback.clone()).chain(self.arguments.values().cloned())
    }
}
#[derive(Default)]
pub(crate) struct AtexitState {
    pub entries: Vec<Entry>,
    pub next_id: u64,
    pub run_depth: usize,
}

fn roots(heap: &Heap, entries: &[Entry]) -> RuntimeResult<Vec<RootGuard>> {
    entries
        .iter()
        .flat_map(Entry::edges)
        .map(|value| heap.root(value))
        .collect()
}
fn no_arguments(call: &BoundCall, name: &str) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "atexit.{name}() takes no keyword arguments"
        )));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "atexit.{name}() takes no arguments ({} given)",
            call.varargs.len()
        )));
    }
    Ok(())
}
fn register(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Some(callback) = call.varargs.first().cloned() else {
        return Err(RuntimeError::TypeError(
            "register() takes at least 1 argument (0 given)".into(),
        ));
    };
    if !heap.annotation_callable(&callback)? {
        return Err(RuntimeError::TypeError(
            "the first argument must be callable".into(),
        ));
    }
    let arguments = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .skip(1)
            .map(Argument::Positional)
            .chain(
                call.varkw
                    .into_iter()
                    .map(|(name, value)| Argument::Keyword(name, value)),
            )
            .collect(),
    };
    heap.atexit_register(callback.clone(), arguments)?;
    Ok(callback)
}
fn unregister(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "atexit.unregister() takes no keyword arguments".into(),
        ));
    }
    let [query] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(format!(
            "atexit.unregister() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    };
    let _query = heap.root(query.clone())?;
    let snapshot = heap.atexit_snapshot()?;
    let _snapshot = roots(heap, &snapshot)?;
    for entry in snapshot {
        let equal = if query.object().is_some() && query.object() == entry.callback.object() {
            true
        } else {
            // unregister uses the query on the left, unlike list.remove().
            let equal = compare_values(heap, query.clone(), entry.callback, Comparison::Equal)?;
            let equal = heap.root(equal)?;
            truthy(heap, &equal.get()?)?
        };
        if equal {
            heap.atexit_remove(entry.id)?;
        }
    }
    Ok(Value::None)
}
fn clear(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "_clear")?;
    heap.atexit_clear()?;
    Ok(Value::None)
}
fn count(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "_ncallbacks")?;
    Ok(Value::Int(heap.atexit_count()?.into()))
}
fn run(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "_run_exitfuncs")?;
    heap.run_atexit()?;
    Ok(Value::None)
}

impl Heap {
    /// Explicit normal-interpreter termination. Heap::drop never calls Python.
    /// A protected snapshot gives CP's reverse order and callback-time mutation
    /// behavior; registrations made during this run are cleared when it ends.
    pub fn run_atexit(&mut self) -> RuntimeResult<()> {
        let (_run, snapshot) = self.atexit_begin_run()?;
        let _snapshot = roots(self, &snapshot)?;
        let mut capability = None;
        for entry in snapshot.into_iter().rev() {
            let _exception_state = self.preserve_weak_callback_exception_state()?;
            let outcome = self.native_host_scope(|heap| {
                match heap.call_value(entry.callback.clone(), entry.arguments) {
                    Ok(_) => Ok(None),
                    Err(error) => report_failure(heap, entry.callback, error),
                }
            });
            match outcome {
                Ok(Some(error)) | Err(error) if capability.is_none() => capability = Some(error),
                _ => {}
            }
        }
        match capability {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

fn report_failure(
    heap: &mut Heap,
    callback: Value,
    error: RuntimeError,
) -> RuntimeResult<Option<RuntimeError>> {
    let prepared = heap.prepare_error(error.clone()).unwrap_or(error);
    let _exception = match &prepared {
        RuntimeError::Raised(error) => Some(heap.root(Value::Object(*error))?),
        _ => None,
    };
    let _exception_state = heap.preserve_weak_callback_exception_state()?;
    let mut capability = (!matches!(prepared, RuntimeError::Raised(_))).then(|| prepared.clone());
    let name = representation_value(heap, &callback)
        .unwrap_or_else(|_| "<atexit callback repr unavailable>".into());
    let rendered = heap
        .format_exception(&prepared)
        .unwrap_or_else(|_| format!("{prepared}\n"));
    let text = format!("Exception ignored in atexit callback {name}:\n{rendered}");
    let reported = (|| -> RuntimeResult<()> {
        let sys = heap.ensure_sys_module()?;
        let module = sys.get()?.object().ok_or(RuntimeError::Unsupported(
            "atexit reporting requires native sys",
        ))?;
        if heap
            .get_attr(module, "unraisablehook")?
            .is_some_and(|hook| hook != Value::None)
        {
            capability = Some(RuntimeError::Unsupported(
                "dynamic sys.unraisablehook requires native UnraisableHookArgs support",
            ));
        }
        let Some(stream) = heap.get_attr(module, "stderr")? else {
            let _ = std::io::stderr().write_all(text.as_bytes());
            return Ok(());
        };
        if stream == Value::None {
            return Ok(());
        }
        let _stream = heap.root(stream.clone())?;
        let write = heap.get_attribute(stream.clone(), "write")?;
        heap.call_value(
            write.get()?,
            CallArgs {
                arguments: vec![Argument::Positional(Value::from(text.clone()))],
            },
        )?;
        match heap.get_attribute(stream, "flush") {
            Ok(flush) => {
                heap.call_value(flush.get()?, CallArgs::default())?;
            }
            Err(error) if heap.import_attribute_missing(&error)? => {}
            Err(error) => return Err(error),
        }
        Ok(())
    })();
    if let Err(error) = reported {
        let detail = heap
            .format_exception(&error)
            .unwrap_or_else(|_| format!("{error}\n"));
        let _ = std::io::stderr()
            .write_all(format!("{text}Native atexit error reporting failed:\n{detail}").as_bytes());
        if matches!(error, RuntimeError::Unsupported(_)) && capability.is_none() {
            capability = Some(error);
        }
    }
    Ok(capability)
}

pub fn initialize_atexit(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module =
        env.ok_or_else(|| RuntimeError::TypeError("atexit initializer requires module".into()))?;
    for (name, code) in [
        ("register", register as NativeCode),
        ("unregister", unregister),
        ("_clear", clear),
        ("_ncallbacks", count),
        ("_run_exitfuncs", run),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: "atexit".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    Ok(Value::None)
}
pub(crate) fn definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "atexit".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_atexit,
        provenance: ModuleProvenance::default(),
    }
}
