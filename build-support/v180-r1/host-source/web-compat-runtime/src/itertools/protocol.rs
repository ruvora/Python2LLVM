use super::*;
fn positional(call: &CallArgs, name: &str) -> RuntimeResult<Vec<Value>> {
    if call
        .arguments
        .iter()
        .any(|arg| matches!(arg, Argument::Keyword(..)))
    {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    Ok(call
        .arguments
        .iter()
        .map(|arg| match arg {
            Argument::Positional(value) => value.clone(),
            _ => unreachable!(),
        })
        .collect())
}
pub(super) fn named(call: &CallArgs, name: &str, names: &[&str]) -> RuntimeResult<Vec<Option<Value>>> {
    let positional = call
        .arguments
        .iter()
        .filter_map(|arg| {
            if let Argument::Positional(value) = arg {
                Some(value.clone())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    if positional.len() > names.len() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes at most {} arguments ({} given)",
            names.len(),
            positional.len()
        )));
    }
    let mut values = vec![None; names.len()];
    for (index, value) in positional.into_iter().enumerate() {
        values[index] = Some(value);
    }
    for arg in &call.arguments {
        if let Argument::Keyword(key, value) = arg {
            let Some(index) = names.iter().position(|name| name == key) else {
                return Err(RuntimeError::TypeError(format!(
                    "{name}() got an unexpected keyword argument '{key}'"
                )));
            };
            if values[index].is_some() {
                return Err(RuntimeError::TypeError(format!(
                    "argument for {name}() given by name ('{key}') and position ({})",
                    index + 1
                )));
            }
            values[index] = Some(value.clone());
        }
    }
    Ok(values)
}
fn args(call: BoundCall, name: &str, count: usize) -> RuntimeResult<Vec<Value>> {
    let call = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .map(Argument::Positional)
            .chain(call.varkw.into_iter().map(|(k, v)| Argument::Keyword(k, v)))
            .collect(),
    };
    let values = positional(&call, name)?;
    if values.len() != count {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes exactly {} argument{} ({} given)",
            if count == 1 {
                "one".into()
            } else {
                count.to_string()
            },
            if count == 1 { "" } else { "s" },
            values.len()
        )));
    }
    Ok(values)
}
fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("invalid itertools receiver".into()))
}

impl Heap {
    pub(crate) fn itertools_missing_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let error = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(format!(
                "'itertools.{}' object has no attribute '{name}'",
                self.itertools_kind(h)?.builtin().name()
            ))],
            None,
        )?;
        self.exception_store_attribute_context(error, "name", Some(Value::from(name)))?;
        self.exception_store_attribute_context(error, "obj", Some(Value::Object(h)))?;
        Err(self.raise(error)?)
    }
    pub(crate) fn construct_itertools_builtin(
        &self,
        class: ObjectHandle,
        call: &CallArgs,
    ) -> RuntimeResult<Option<RootGuard>> {
        let kind = match self.cached_builtin_kind(class)? {
            Some(BuiltinType::ItertoolsCount) => ItertoolsKind::Count,
            Some(BuiltinType::ItertoolsRepeat) => ItertoolsKind::Repeat,
            Some(BuiltinType::ItertoolsCycle) => ItertoolsKind::Cycle,
            Some(BuiltinType::ItertoolsChain) => ItertoolsKind::Chain,
            Some(BuiltinType::ItertoolsIslice) => ItertoolsKind::Islice,
            Some(BuiltinType::ItertoolsStarmap) => ItertoolsKind::Starmap,
            Some(BuiltinType::ItertoolsFilterFalse) => ItertoolsKind::FilterFalse,
            Some(BuiltinType::ItertoolsBatched) => ItertoolsKind::Batched,
            Some(BuiltinType::ItertoolsZipLongest) => ItertoolsKind::ZipLongest,
            Some(BuiltinType::ItertoolsPermutations) => ItertoolsKind::Permutations,
            Some(BuiltinType::ItertoolsProduct) => ItertoolsKind::Product,
            Some(BuiltinType::ItertoolsAccumulate) => ItertoolsKind::Accumulate,
            Some(BuiltinType::ItertoolsTee) => ItertoolsKind::Tee,
            Some(BuiltinType::ItertoolsGroupBy) => ItertoolsKind::GroupBy,
            Some(BuiltinType::ItertoolsGrouper) => ItertoolsKind::Grouper,
            _ => return Ok(None),
        };
        let _roots = call
            .values()
            .cloned()
            .map(|v| self.root(v))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let value = match kind {
            ItertoolsKind::GroupBy => {
                let count = call.arguments.len();
                if count > 2 {
                    return Err(RuntimeError::TypeError(format!(
                        "groupby() takes at most 2 arguments ({count} given)"
                    )));
                }
                let values = named(call, "groupby", &["iterable", "key"])?;
                let iterable = values[0].clone().ok_or_else(|| RuntimeError::TypeError(
                    "groupby() missing required argument 'iterable' (pos 1)".into(),
                ))?;
                self.itertools_groupby(iterable, values[1].clone().unwrap_or(Value::None))?
            }
            ItertoolsKind::Grouper => {
                let values = positional(call, "_grouper")?;
                let [parent, target] = values.as_slice() else {
                    return Err(RuntimeError::TypeError(format!(
                        "_grouper expected 2 arguments, got {}", values.len()
                    )));
                };
                if let Some(handle) = parent.object()
                    && self.kind(handle)? == ObjectKind::ItertoolsIterator
                    && self.itertools_kind(handle)? == ItertoolsKind::GroupBy
                {
                    self.itertools_grouper(handle, target.clone())?
                } else {
                    let name = self.type_metadata(self.type_of(parent)?)?.name;
                    return Err(RuntimeError::TypeError(format!(
                        "_grouper() argument 1 must be itertools.groupby, not {name}"
                    )));
                }
            }
            ItertoolsKind::Tee => {
                let values = positional(call, "_tee")?;
                let [iterable] = values.as_slice() else {
                    return Err(RuntimeError::TypeError(format!(
                        "_tee expected 1 argument, got {}", values.len()
                    )));
                };
                self.itertools_tee_branch(iterable.clone())?
            }
            ItertoolsKind::Accumulate => {
                let count = call.arguments.len();
                if count > 3 {
                    return Err(RuntimeError::TypeError(format!(
                        "accumulate() takes at most 3 arguments ({count} given)",
                    )));
                }
                let positional = call
                    .arguments
                    .iter()
                    .filter(|arg| matches!(arg, Argument::Positional(_)))
                    .count();
                if positional > 2 {
                    return Err(RuntimeError::TypeError(format!(
                        "accumulate() takes at most 2 positional arguments ({positional} given)",
                    )));
                }
                let missing_iterable = || {
                    RuntimeError::TypeError(
                        "accumulate() missing required argument 'iterable' (pos 1)".into(),
                    )
                };
                if positional == 0 && !call.arguments.iter().any(|arg| {
                    matches!(arg, Argument::Keyword(name, _) if name == "iterable")
                }) {
                    return Err(missing_iterable());
                }
                let mut values = named(call, "accumulate", &["iterable", "func", "initial"])?;
                self.itertools_accumulate(
                    values[0].take().ok_or_else(missing_iterable)?,
                    values[1].take().unwrap_or(Value::None),
                    values[2].take().unwrap_or(Value::None),
                )?
            }
            ItertoolsKind::Count => {
                let mut values = named(call, "count", &["start", "step"])?;
                let step = values[1].take().unwrap_or(Value::from(1));
                let start = values[0].take().unwrap_or(Value::from(0));
                self.itertools_count(start, step)?
            }
            ItertoolsKind::Repeat => {
                let mut values = named(call, "repeat", &["object", "times"])?;
                let object = values[0].take().ok_or_else(|| {
                    RuntimeError::TypeError(
                        "repeat() missing required argument 'object' (pos 1)".into(),
                    )
                })?;
                self.itertools_repeat(object, values[1].take())?
            }
            ItertoolsKind::Chain => self.itertools_chain(positional(call, "chain")?)?,
            ItertoolsKind::Cycle => {
                let values = positional(call, "cycle")?;
                let [iterable] = values.as_slice() else {
                    return Err(RuntimeError::TypeError(format!(
                        "cycle expected 1 argument, got {}", values.len(),
                    )));
                };
                self.itertools_cycle(iterable.clone())?
            }
            ItertoolsKind::Product => {
                let mut iterables = Vec::new();
                let mut keywords = Vec::new();
                for arg in &call.arguments {
                    match arg {
                        Argument::Positional(value) => iterables.push(value.clone()),
                        Argument::Keyword(name, value) => keywords.push((name.as_str(), value.clone())),
                    }
                }
                let repeat = match keywords.as_slice() {
                    [] => Value::from(1),
                    [("repeat", value)] => value.clone(),
                    [(name, _)] => return Err(RuntimeError::TypeError(format!(
                        "product() got an unexpected keyword argument '{name}'",
                    ))),
                    many => return Err(RuntimeError::TypeError(format!(
                        "product() takes at most 1 keyword argument ({} given)", many.len(),
                    ))),
                };
                self.itertools_product(iterables, repeat)?
            }
            ItertoolsKind::Permutations => {
                if call.arguments.len() > 2 {
                    return Err(RuntimeError::TypeError(format!(
                        "permutations() takes at most 2 arguments ({} given)",
                        call.arguments.len()
                    )));
                }
                let mut values = named(call, "permutations", &["iterable", "r"])?;
                let iterable = values[0].take().ok_or_else(|| {
                    RuntimeError::TypeError(
                        "permutations() missing required argument 'iterable' (pos 1)".into(),
                    )
                })?;
                self.itertools_permutations(iterable, values[1].take().unwrap_or(Value::None))?
            }
            ItertoolsKind::Starmap => {
                let values = positional(call, "starmap")?;
                if values.len() != 2 {
                    return Err(RuntimeError::TypeError(format!(
                        "starmap expected 2 arguments, got {}",
                        values.len()
                    )));
                }
                self.itertools_starmap(values[0].clone(), values[1].clone())?
            }
            ItertoolsKind::FilterFalse => {
                let values = positional(call, "filterfalse")?;
                let [function, iterable] = values.as_slice() else {
                    return Err(RuntimeError::TypeError(format!(
                        "filterfalse expected 2 arguments, got {}",
                        values.len()
                    )));
                };
                self.itertools_filterfalse(function.clone(), iterable.clone())?
            }
            ItertoolsKind::Batched => batched::construct(self, call)?,
            ItertoolsKind::ZipLongest => {
                let mut iterables = Vec::new();
                let mut fill = None;
                for argument in &call.arguments {
                    match argument {
                        Argument::Positional(value) => iterables.push(value.clone()),
                        Argument::Keyword(name, value) if name == "fillvalue" && fill.is_none() => {
                            fill = Some(value.clone());
                        }
                        Argument::Keyword(..) => {
                            return Err(RuntimeError::TypeError(
                                "zip_longest() got an unexpected keyword argument".into(),
                            ));
                        }
                    }
                }
                self.itertools_zip_longest(iterables, fill.unwrap_or(Value::None))?
            }
            ItertoolsKind::Islice => {
                let values = positional(call, "islice")?;
                if values.len() < 2 {
                    return Err(RuntimeError::TypeError(format!(
                        "islice expected at least 2 arguments, got {}",
                        values.len()
                    )));
                }
                if values.len() > 4 {
                    return Err(RuntimeError::TypeError(format!(
                        "islice expected at most 4 arguments, got {}",
                        values.len()
                    )));
                }
                let (start, stop) = if values.len() == 2 {
                    (Value::None, values[1].clone())
                } else {
                    (values[1].clone(), values[2].clone())
                };
                self.itertools_islice(
                    values[0].clone(),
                    start,
                    stop,
                    values.get(3).cloned().unwrap_or(Value::None),
                )?
            }
        };
        self.root(Value::Object(value)).map(Some)
    }
    pub(crate) fn initialize_itertools_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if !matches!(
            kind,
            BuiltinType::ItertoolsCount
                | BuiltinType::ItertoolsRepeat
                | BuiltinType::ItertoolsCycle
                | BuiltinType::ItertoolsChain
                | BuiltinType::ItertoolsIslice
                | BuiltinType::ItertoolsStarmap
                | BuiltinType::ItertoolsFilterFalse
                | BuiltinType::ItertoolsBatched
                | BuiltinType::ItertoolsZipLongest
                | BuiltinType::ItertoolsPermutations
                | BuiltinType::ItertoolsProduct
                | BuiltinType::ItertoolsAccumulate
                | BuiltinType::ItertoolsTee
                | BuiltinType::ItertoolsGroupBy
                | BuiltinType::ItertoolsGrouper
        ) {
            return Ok(());
        }
        for (name, code) in [("__iter__", iter as NativeCode), ("__next__", next)] {
            let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        if matches!(
            kind,
            BuiltinType::ItertoolsCount | BuiltinType::ItertoolsRepeat
        ) {
            let descriptor = self.slot_wrapper_descriptor(class, "__repr__", None, repr)?;
            self.set_attr(class, "__repr__", Value::Object(descriptor))?;
        }
        if kind == BuiltinType::ItertoolsRepeat {
            let descriptor = self.method_descriptor(class, "__length_hint__", None, length_hint)?;
            self.set_attr(class, "__length_hint__", Value::Object(descriptor))?;
        }
        if kind == BuiltinType::ItertoolsCycle {
            self.set_attr(class, "__doc__", Value::from(
                "Return elements from the iterable until it is exhausted. Then repeat the sequence indefinitely.",
            ))?;
        }
        if kind == BuiltinType::ItertoolsChain {
            let descriptor =
                self.class_method_descriptor(class, "from_iterable", None, from_iterable)?;
            self.set_attr(class, "from_iterable", Value::Object(descriptor))?;
        }
        if kind == BuiltinType::ItertoolsTee {
            let descriptor = self.method_descriptor(class, "__copy__", None, tee_copy)?;
            self.set_attr(class, "__copy__", Value::Object(descriptor))?;
        }
        let new = self.builtin_function(NativeFunction {
            code: new,
            environment: Some(class),
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: format!("{}.__new__", kind.name()),
                module: "itertools".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.set_attr(class, "__new__", Value::Object(new))?;
        Ok(())
    }
    pub(crate) fn itertools_attribute(
        &mut self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let kind = self.itertools_kind(h)?;
        let class = self.builtin_type(kind.builtin())?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if matches!(
            name,
            "__reduce__" | "__reduce_ex__" | "__setstate__" | "__deepcopy__"
        ) || name == "__copy__" && kind != ItertoolsKind::Tee {
            return Err(RuntimeError::Unsupported(
                "native itertools serialization/copy state protocols are not implemented",
            ));
        }
        if let Some(attr) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(attr, Some(Value::Object(h)), class);
        }
        self.itertools_missing_attribute(h, name)
    }
}
fn iter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env)?;
    args(call, "__iter__", 0)?;
    Ok(Value::Object(h))
}
fn next(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env)?;
    args(call, "__next__", 0)?;
    heap.itertools_next(h)?.get()
}
fn tee_copy(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    args(call, "_tee.__copy__", 0)?;
    Ok(Value::Object(heap.itertools_tee_copy(receiver(heap, env)?)?))
}
fn repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env)?;
    args(call, "__repr__", 0)?;
    Ok(Value::from(heap.itertools_repr(h)?))
}
fn length_hint(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env)?;
    args(call, "__length_hint__", 0)?;
    match heap.itertools_snapshot(h)?.state {
        ItertoolsState::Repeat {
            remaining: Some(n), ..
        } => Ok(Value::Int(n.into())),
        ItertoolsState::Repeat {
            remaining: None, ..
        } => Err(RuntimeError::TypeError("len() of unsized object".into())),
        _ => Err(RuntimeError::TypeError("expected itertools.repeat".into())),
    }
}
fn from_iterable(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let class = receiver(heap, env)?;
    if heap.cached_builtin_type(BuiltinType::ItertoolsChain)? != Some(class) {
        return Err(RuntimeError::Unsupported(
            "native itertools subtype allocation is not implemented",
        ));
    }
    let a = args(call, "chain.from_iterable", 1)?;
    Ok(Value::Object(
        heap.itertools_chain_from_iterable(a[0].clone())?,
    ))
}
fn new(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = env.expect("itertools constructor class");
    if call.varargs.first() != Some(&Value::Object(class)) {
        return Err(RuntimeError::Unsupported(
            "native itertools subtype allocation is not implemented",
        ));
    }
    let a = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .skip(1)
            .map(Argument::Positional)
            .chain(call.varkw.into_iter().map(|(k, v)| Argument::Keyword(k, v)))
            .collect(),
    };
    heap.construct_itertools_builtin(class, &a)?
        .expect("native itertools type")
        .get()
}
fn module_getattr(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let Value::Unicode(name) = call.get("name").expect("bound name") else {
        return Err(RuntimeError::TypeError("attribute name must be str".into()));
    };
    let feature = match name.as_ref() {
        "__all__" => Some(
            "itertools star-import requires the complete native export set, which is not implemented",
        ),
        "combinations" => Some("itertools.combinations is not implemented"),
        "combinations_with_replacement" => {
            Some("itertools.combinations_with_replacement is not implemented")
        }
        "compress" => Some("itertools.compress is not implemented"),
        "dropwhile" => Some("itertools.dropwhile is not implemented"),
        "pairwise" => Some("itertools.pairwise is not implemented"),
        "takewhile" => Some("itertools.takewhile is not implemented"),
        _ => None,
    };
    if let Some(feature) = feature {
        return Err(RuntimeError::Unsupported(feature));
    }
    let error = heap.builtin_exception(
        BuiltinType::AttributeError,
        vec![Value::from(format!(
            "module 'itertools' has no attribute '{name}'"
        ))],
        None,
    )?;
    Err(heap.raise(error)?)
}
pub fn initialize_itertools(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module =
        env.ok_or_else(|| RuntimeError::RuntimeError("missing itertools module".into()))?;
    for kind in [
        BuiltinType::ItertoolsCount,
        BuiltinType::ItertoolsRepeat,
        BuiltinType::ItertoolsCycle,
        BuiltinType::ItertoolsChain,
        BuiltinType::ItertoolsIslice,
        BuiltinType::ItertoolsStarmap,
        BuiltinType::ItertoolsFilterFalse,
        BuiltinType::ItertoolsBatched,
        BuiltinType::ItertoolsZipLongest,
        BuiltinType::ItertoolsPermutations,
        BuiltinType::ItertoolsProduct,
        BuiltinType::ItertoolsAccumulate,
        BuiltinType::ItertoolsTee,
        BuiltinType::ItertoolsGroupBy,
        BuiltinType::ItertoolsGrouper,
    ] {
        heap.set_attr(module, kind.name(), Value::Object(heap.builtin_type(kind)?))?;
    }
    let tee = heap.builtin_function(NativeFunction {
        code: tee::tee,
        environment: None,
        metadata: FunctionMetadata {
            name: "tee".into(),
            qualname: "tee".into(),
            module: "itertools".into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(module, "tee", Value::Object(tee))?;
    let missing = heap.builtin_function(NativeFunction {
        code: module_getattr,
        environment: None,
        metadata: FunctionMetadata {
            name: "__getattr__".into(),
            qualname: "__getattr__".into(),
            module: "itertools".into(),
            signature: Signature {
                parameters: vec![Parameter::required("name", ParameterKind::PositionalOnly)],
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(module, "__getattr__", Value::Object(missing))?;
    Ok(Value::None)
}
pub(crate) fn itertools_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "itertools".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_itertools,
        provenance: ModuleProvenance::default(),
    }
}
