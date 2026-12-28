use super::*;

pub(super) const DEFAULT_RECURSION_LIMIT: i32 = 1000;

impl Heap {
    pub(crate) fn recursion_limit(&self) -> RuntimeResult<i32> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.recursion_limit)
    }

    pub(crate) fn set_recursion_limit(&self, limit: i32) -> RuntimeResult<()> {
        if limit < 1 {
            return Err(RuntimeError::ValueError(
                "recursion limit must be greater or equal than 1".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let depth = state.source_frame_depth;
        if depth >= limit as usize {
            drop(state);
            return Err(self.source_recursion_error(&format!(
                "cannot set the recursion limit to {limit} at the recursion depth {depth}: the limit is too low",
            ))?);
        }
        state.recursion_limit = limit;
        Ok(())
    }

    fn source_recursion_error(&self, message: &str) -> RuntimeResult<RuntimeError> {
        let error = self.builtin_exception(
            BuiltinType::RecursionError,
            vec![Value::from(message)],
            None,
        )?;
        self.raise(error)
    }

    pub(super) fn exceeded_source_recursion_limit(&self) -> RuntimeResult<RuntimeError> {
        self.source_recursion_error("maximum recursion depth exceeded")
    }

    pub(crate) fn cached_native_class(
        &self,
        key: &'static str,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.native_classes.get(key).copied())
    }
    pub(crate) fn cache_native_class(
        &self,
        key: &'static str,
        handle: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(handle)? != ObjectKind::Type {
            return Err(RuntimeError::TypeError(
                "native class cache requires type".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        if state
            .native_classes
            .get(key)
            .is_some_and(|old| *old != handle)
        {
            return Err(RuntimeError::RuntimeError(
                "canonical native class cannot be replaced".into(),
            ));
        }
        state.native_classes.insert(key, handle);
        Ok(())
    }
    pub fn is_traceback(&self, handle: ObjectHandle) -> RuntimeResult<bool> {
        Ok(self.kind(handle)? == ObjectKind::Traceback)
    }

    pub fn native_code(&self, metadata: NativeCodeMetadata) -> RuntimeResult<ObjectHandle> {
        {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            if let Some(code) = state.code_objects.get(&metadata) {
                return Ok(*code);
            }
        }
        let code = self.allocate_native_code(metadata.clone())?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.code_objects.insert(metadata, code);
        Ok(code)
    }

    pub(crate) fn allocate_native_code(
        &self,
        metadata: NativeCodeMetadata,
    ) -> RuntimeResult<ObjectHandle> {
        if metadata.first_lineno == 0 || metadata.posonlyargcount > metadata.argcount {
            return Err(RuntimeError::ValueError(
                "invalid native code source/argument metadata".into(),
            ));
        }
        let parameters = usize::try_from(metadata.argcount).unwrap()
            + usize::try_from(metadata.kwonlyargcount).unwrap()
            + usize::from(metadata.flags & 4 != 0)
            + usize::from(metadata.flags & 8 != 0);
        if parameters > metadata.varnames.len() {
            return Err(RuntimeError::ValueError(
                "native code varnames omit declared parameters".into(),
            ));
        }
        let names = |values: &[String]| {
            values
                .iter()
                .map(|value| Value::from(value.clone()))
                .collect()
        };
        let varnames = self.tuple(names(&metadata.varnames))?;
        let cellvars = self.tuple(names(&metadata.cellvars))?;
        let freevars = self.tuple(names(&metadata.freevars))?;
        self.allocate(Object::Code(Box::new(CodeObject {
            name:Value::from(metadata.name.clone()),
            qualname:Value::from(metadata.qualname.clone()),
            entry:None,
            entry_conflict:false,
            metadata,
            varnames,
            cellvars,
            freevars,
        })))
    }

    fn source_namespace(&self, value: Value) -> RuntimeResult<ObjectHandle> {
        let handle = value.object().ok_or_else(|| {
            RuntimeError::TypeError("frame namespace must be a dictionary".into())
        })?;
        match self.kind(handle)? {
            ObjectKind::Dict | ObjectKind::LocalsStorage => Ok(handle),
            ObjectKind::Module => self.module_dict(handle),
            _ => Err(RuntimeError::Unsupported(
                "this native locals backend is not implemented",
            )),
        }
    }
    pub fn set_frame_code(
        &self,
        metadata: NativeCodeMetadata,
        lineno: u32,
        offset: u32,
        globals: Value,
        locals: Value,
    ) -> RuntimeResult<()> {
        if lineno == 0 {
            return Err(RuntimeError::ValueError(
                "native frame line must be positive".into(),
            ));
        }
        let globals = self.source_namespace(globals)?;
        if self.kind(globals)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "frame globals must be a dictionary".into(),
            ));
        }
        let annotation_context = self.current_annotation_context()?;
        let globals = match annotation_context {
            Some(context) => self.annotation_context_info(context)?.lookup_dict,
            None => globals,
        };
        let locals = self.source_namespace(locals)?;
        let optimized = metadata.flags & 1 != 0;
        let code = match self.executing_function_code(&metadata)? {
            Some(code) => code,
            None => self.native_code(metadata)?,
        };
        let module_snapshot = self
            .dict_get(globals, &Value::from("__name__"))?
            .unwrap_or(Value::None);
        let source = FrameSource {
            code,
            globals,
            locals,
            lineno,
            offset,
            optimized,
        };
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let entering_source = state
            .frames
            .last()
            .ok_or_else(|| RuntimeError::RuntimeError("there is no native call frame to instrument".into()))?
            .source
            .is_none();
        if entering_source {
            if state.source_frame_limit_reached() {
                drop(state);
                return Err(self.exceeded_source_recursion_limit()?);
            }
            state.source_frame_depth += 1;
        }
        let request_phase = if entering_source { state.request_phase_for_code(code) } else { None };
        let frame = state.frames.last_mut().expect("checked native call frame");
        if entering_source {
            frame.module_snapshot = module_snapshot.clone();
            frame.values.push(module_snapshot);
            frame.request_phase = request_phase;
        }
        frame.source = Some(source.clone());
        let materialized = frame.materialized;
        if entering_source {
            state.record_frame_pins(1);
        }
        if let Some(handle) = materialized {
            let index = state.validate_handle(handle)?;
            if let Some(Object::Frame(frame)) = state.slots[index].object.as_mut() {
                if frame.code != code {
                    frame.fast_locals = None;
                }
                frame.code = code;
                frame.globals = globals;
                frame.locals = locals;
                frame.annotation_context = annotation_context;
                frame.lineno = lineno;
                frame.source_offset = offset;
                frame.optimized = optimized;
            }
        }
        Ok(())
    }
    pub fn set_frame_source(
        &self,
        filename: &str,
        qualname: &str,
        firstlineno: u32,
        lineno: u32,
        globals: Value,
        locals: Value,
    ) -> RuntimeResult<()> {
        let name = qualname.rsplit('.').next().unwrap_or(qualname);
        self.set_frame_code(
            NativeCodeMetadata::new(filename, name, qualname, firstlineno),
            lineno,
            0,
            globals,
            locals,
        )
    }
    pub fn set_frame_line(&self, line: u32, offset: u32) -> RuntimeResult<()> {
        if line == 0 {
            return Err(RuntimeError::ValueError(
                "native frame line must be positive".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let frame = state.frames.last_mut().ok_or_else(|| {
            RuntimeError::RuntimeError("there is no native call frame to instrument".into())
        })?;
        let source = frame.source.as_mut().ok_or(RuntimeError::Unsupported(
            "this native call has no AOT source metadata",
        ))?;
        source.lineno = line;
        source.offset = offset;
        let materialized = frame.materialized;
        if let Some(handle) = materialized {
            let index = state.validate_handle(handle)?;
            if let Some(Object::Frame(frame)) = state.slots[index].object.as_mut() {
                frame.lineno = line;
                frame.source_offset = offset;
            }
        }
        Ok(())
    }

    fn materialize_frame(&self, id: u64) -> RuntimeResult<ObjectHandle> {
        let frames = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            let end = state
                .frames
                .iter()
                .position(|frame| frame.id == id)
                .ok_or_else(|| {
                    RuntimeError::ValueError("native frame is no longer active".into())
                })?;
            state.frames[..=end]
                .iter()
                .filter_map(|frame| {
                    frame.source.clone().map(|source| {
                        (
                            frame.id,
                            source,
                            frame.materialized,
                            frame.builtins.clone(),
                            frame.annotation_context,
                            frame.callee,
                            frame.module_snapshot.clone(),
                        )
                    })
                })
                .collect::<Vec<_>>()
        };
        let mut back = None;
        for (
            frame_id,
            source,
            materialized,
            captured_builtins,
            annotation_context,
            callee,
            module_snapshot,
        ) in frames
        {
            let handle = if let Some(handle) = materialized {
                handle
            } else {
                let builtins = match captured_builtins {
                    Some(Value::Object(handle)) if self.kind(handle)? == ObjectKind::Module => {
                        Value::Object(self.module_dict(handle)?)
                    }
                    Some(value) => value,
                    None => Value::Object(self.builtins()?),
                };
                let handle = self.allocate(Object::Frame(NativeFrameInfo {
                    callee,
                    module_snapshot,
                    id: frame_id,
                    code: source.code,
                    globals: source.globals,
                    locals: source.locals,
                    fast_locals: None,
                    annotation_context,
                    builtins,
                    back,
                    lineno: source.lineno,
                    source_offset: source.offset,
                    optimized: source.optimized,
                    active: true,
                }))?;
                let mut state = self
                    .state
                    .try_borrow_mut()
                    .map_err(|_| RuntimeError::BorrowConflict)?;
                let frame = state
                    .frames
                    .iter_mut()
                    .find(|frame| frame.id == frame_id)
                    .ok_or_else(|| {
                        RuntimeError::RuntimeError(
                            "frame disappeared during materialization".into(),
                        )
                    })?;
                frame.materialized = Some(handle);
                handle
            };
            back = Some(handle);
        }
        back.ok_or_else(|| RuntimeError::ValueError("native frame has no source metadata".into()))
    }
    /// sys._getframe-compatible visible stack. Native builtin/internal frames
    /// without AOT metadata are not fabricated as Python source frames.
    pub fn get_frame(&self, depth: usize) -> RuntimeResult<RootGuard> {
        let id = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            state
                .frames
                .iter()
                .rev()
                .filter(|frame| frame.source.is_some())
                .nth(depth)
                .map(|frame| frame.id)
                .ok_or_else(|| RuntimeError::ValueError("call stack is not deep enough".into()))?
        };
        self.root(Value::Object(self.materialize_frame(id)?))
    }
    pub fn frame_info(&self, handle: ObjectHandle) -> RuntimeResult<NativeFrameInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let frame = match state.slots[index].object.as_ref().unwrap() {
            Object::Frame(frame) => frame.clone(),
            _ => return Err(RuntimeError::TypeError("expected frame".into())),
        };
        drop(state);
        self.pin_values(
            &[frame.code, frame.globals, frame.locals]
                .into_iter()
                .chain(frame.back)
                .chain(frame.fast_locals)
                .chain(frame.annotation_context)
                .chain(frame.callee)
                .map(Value::Object)
                .chain(std::iter::once(frame.module_snapshot.clone()))
                .chain(std::iter::once(frame.builtins.clone()))
                .collect::<Vec<_>>(),
        )?;
        Ok(frame)
    }
    pub fn code_info(&self, handle: ObjectHandle) -> RuntimeResult<NativeCodeMetadata> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::Code(code) => Ok(code.metadata.clone()),
            _ => Err(RuntimeError::TypeError("expected native code".into())),
        }
    }
    pub fn traceback_info(&self, handle: ObjectHandle) -> RuntimeResult<NativeTracebackInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let traceback = match state.slots[index].object.as_ref().unwrap() {
            Object::Traceback(traceback) => traceback.clone(),
            _ => return Err(RuntimeError::TypeError("expected traceback".into())),
        };
        drop(state);
        self.pin_values(
            &std::iter::once(traceback.frame)
                .chain(traceback.next)
                .map(Value::Object)
                .collect::<Vec<_>>(),
        )?;
        Ok(traceback)
    }
    pub fn frame_locals(&self, frame: ObjectHandle) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(frame))?;
        let info = self.frame_info(frame)?;
        if info.optimized {
            let proxy = self.allocate(Object::FrameLocalsProxy(frame))?;
            self.root(Value::Object(proxy))
        } else {
            self.root(Value::Object(info.locals))
        }
    }
    fn frame_locals_backend(&self, proxy: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(proxy)?;
        let frame = match state.slots[index].object.as_ref().unwrap() {
            Object::FrameLocalsProxy(frame) => *frame,
            _ => return Err(RuntimeError::TypeError("expected FrameLocalsProxy".into())),
        };
        drop(state);
        let info = self.frame_info(frame)?;
        let locals = info.fast_locals.unwrap_or(info.locals);
        self.pin_values(&[Value::Object(locals)])?;
        Ok(locals)
    }
    /// Returns an actual dict only for dict-backed frames. A cell-backed frame
    /// cannot expose a snapshot under an API that promises shared mutation.
    pub fn frame_locals_dictionary(&self, proxy: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let locals = self.frame_locals_backend(proxy)?;
        if self.kind(locals)? != ObjectKind::Dict {
            return Err(RuntimeError::Unsupported(
                "cell-backed frame locals do not have an actual dictionary alias",
            ));
        }
        Ok(locals)
    }
    fn frame_local_lookup(&self, proxy: ObjectHandle, key: &Value) -> RuntimeResult<Option<Value>> {
        let locals = self.frame_locals_backend(proxy)?;
        match self.kind(locals)? {
            ObjectKind::Dict => self.dict_get(locals, key),
            ObjectKind::LocalsStorage => self.locals_view_get(locals, key),
            _ => Err(RuntimeError::Unsupported(
                "this live frame locals backend is not implemented",
            )),
        }
    }

    fn proxy_frame(&self, proxy: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(proxy)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::FrameLocalsProxy(frame) => Ok(*frame),
            _ => Err(RuntimeError::TypeError("expected FrameLocalsProxy".into())),
        }
    }
    pub fn frame_locals_pairs(&self, proxy: ObjectHandle) -> RuntimeResult<Vec<(Value, Value)>> {
        let _root = self.root(Value::Object(proxy))?;
        let frame = self.frame_info(self.proxy_frame(proxy)?)?;
        let metadata = self.code_info(frame.code)?;
        let locals = self.frame_locals_backend(proxy)?;
        let pairs = match self.kind(locals)? {
            ObjectKind::Dict => self.dict_items(locals)?,
            ObjectKind::LocalsStorage => self.locals_view_items(locals)?,
            _ => {
                return Err(RuntimeError::Unsupported(
                    "this live frame locals backend is not implemented",
                ));
            }
        };
        let mut result = Vec::new();
        let mut used = vec![false; pairs.len()];
        for name in metadata
            .varnames
            .iter()
            .chain(&metadata.cellvars)
            .chain(&metadata.freevars)
        {
            if let Some(index) = pairs
                .iter()
                .enumerate()
                .position(|(index, (key, _))| !used[index] && key == &Value::from(name.clone()))
            {
                used[index] = true;
                result.push(pairs[index].clone());
            }
        }
        result.extend(
            pairs
                .into_iter()
                .enumerate()
                .filter_map(|(index, pair)| (!used[index]).then_some(pair)),
        );
        Ok(result)
    }
    pub fn frame_local_get(&self, proxy: ObjectHandle, key: &Value) -> RuntimeResult<Value> {
        let _roots = [self.root(Value::Object(proxy))?, self.root(key.clone())?];
        if let Some(value) = self.frame_local_lookup(proxy, key)? {
            return Ok(value);
        }
        let message = format!(
            "local variable '{}' is not defined",
            crate::representation_value(self, key)?
        );
        let error =
            self.builtin_exception(BuiltinType::KeyError, vec![Value::from(message)], None)?;
        Err(self.raise(error)?)
    }
    pub fn frame_local_set(
        &self,
        proxy: ObjectHandle,
        key: Value,
        value: Value,
    ) -> RuntimeResult<()> {
        let _roots = [
            self.root(Value::Object(proxy))?,
            self.root(key.clone())?,
            self.root(value.clone())?,
        ];
        let locals = self.frame_locals_backend(proxy)?;
        match self.kind(locals)? {
            ObjectKind::Dict => self.dict_set(locals, key, value),
            ObjectKind::LocalsStorage => self.locals_view_set(locals, key, value),
            _ => Err(RuntimeError::Unsupported(
                "this live frame locals backend is not implemented",
            )),
        }
    }
    pub fn delete_frame_local(&self, proxy: ObjectHandle, key: &Value) -> RuntimeResult<()> {
        let _roots = [self.root(Value::Object(proxy))?, self.root(key.clone())?];
        let frame = self.frame_info(self.proxy_frame(proxy)?)?;
        let code = self.code_info(frame.code)?;
        if let Value::Unicode(name) = key {
            if code
                .varnames
                .iter()
                .chain(&code.cellvars)
                .chain(&code.freevars)
                .any(|local| local == name.as_ref())
            {
                return Err(RuntimeError::ValueError(
                    "cannot remove local variables from FrameLocalsProxy".into(),
                ));
            }
        }
        let locals = self.frame_locals_backend(proxy)?;
        let removed = match self.kind(locals)? {
            ObjectKind::Dict => self.dict_remove(locals, key)?,
            ObjectKind::LocalsStorage => self.locals_view_remove(locals, key)?,
            _ => {
                return Err(RuntimeError::Unsupported(
                    "this live frame locals backend is not implemented",
                ));
            }
        };
        if removed.is_some() {
            return Ok(());
        }
        let error = self.builtin_exception(BuiltinType::KeyError, vec![key.clone()], None)?;
        Err(self.raise(error)?)
    }
    pub fn frame_locals_copy(&self, proxy: ObjectHandle) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(proxy))?;
        let dictionary = self.dict()?;
        let result = self.root(Value::Object(dictionary))?;
        for (key, value) in self.frame_locals_pairs(proxy)? {
            self.dict_set(dictionary, key, value)?;
        }
        Ok(result)
    }
    pub fn frame_locals_keys(&self, proxy: ObjectHandle) -> RuntimeResult<RootGuard> {
        let keys = self
            .frame_locals_pairs(proxy)?
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        let list = self.list(keys)?;
        self.root(Value::Object(list))
    }
    fn proxy_method(
        &self,
        proxy: ObjectHandle,
        name: &str,
        code: crate::NativeCode,
    ) -> RuntimeResult<RootGuard> {
        let function = self.builtin_function(NativeFunction {
            code,
            environment: Some(proxy),
            metadata: crate::FunctionMetadata {
                name: name.into(),
                qualname: format!("FrameLocalsProxy.{name}"),
                module: "builtins".into(),
                signature: crate::Signature {
                    varargs: Some("arguments".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.root(Value::Object(function))
    }

    pub(crate) fn native_debug_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(handle))?;
        if name == "__class__" {
            return self.root(Value::Object(self.type_of(&Value::Object(handle))?));
        }
        match self.kind(handle)? {
            ObjectKind::Frame => {
                let frame = self.frame_info(handle)?;
                let value = match name {
                    "f_code" => Value::Object(frame.code),
                    "f_globals" => Value::Object(frame.globals),
                    "f_builtins" => frame.builtins,
                    "f_back" => frame.back.map(Value::Object).unwrap_or(Value::None),
                    "f_lineno" => Value::from(i64::from(frame.lineno)),
                    "f_locals" => return self.frame_locals(handle),
                    "f_lasti" | "f_trace" | "f_trace_lines" | "f_trace_opcodes" => {
                        return Err(RuntimeError::Unsupported(
                            "Python bytecode/tracing frame fields are not implemented",
                        ));
                    }
                    _ => {
                        return Err(RuntimeError::AttributeMissing {
                            object: handle,
                            name: name.into(),
                        });
                    }
                };
                self.root(value)
            }
            ObjectKind::Traceback => {
                let traceback = self.traceback_info(handle)?;
                let value = match name {
                    "tb_frame" => Value::Object(traceback.frame),
                    "tb_next" => traceback.next.map(Value::Object).unwrap_or(Value::None),
                    "tb_lineno" => Value::from(i64::from(traceback.lineno)),
                    "tb_lasti" => {
                        return Err(RuntimeError::Unsupported(
                            "Python bytecode traceback offsets are not implemented",
                        ));
                    }
                    _ => {
                        return Err(RuntimeError::AttributeMissing {
                            object: handle,
                            name: name.into(),
                        });
                    }
                };
                self.root(value)
            }
            ObjectKind::Code => {
                let code = {
                    let state = self
                        .state
                        .try_borrow()
                        .map_err(|_| RuntimeError::BorrowConflict)?;
                    let index = state.validate_handle(handle)?;
                    let Object::Code(code) = state.slots[index].object.as_ref().unwrap() else {
                        unreachable!()
                    };
                    code.as_ref().clone()
                };
                let value = match name {
                    "co_filename" => Value::from(code.metadata.filename),
                    "co_name" => code.name,
                    "co_qualname" => code.qualname,
                    "co_firstlineno" => Value::from(i64::from(code.metadata.first_lineno)),
                    "co_argcount" => Value::from(i64::from(code.metadata.argcount)),
                    "co_posonlyargcount" => Value::from(i64::from(code.metadata.posonlyargcount)),
                    "co_kwonlyargcount" => Value::from(i64::from(code.metadata.kwonlyargcount)),
                    "co_flags" => Value::from(i64::from(code.metadata.flags)),
                    "co_nlocals" => Value::Int(code.metadata.varnames.len().into()),
                    "co_varnames" => Value::Object(code.varnames),
                    "co_cellvars" => Value::Object(code.cellvars),
                    "co_freevars" => Value::Object(code.freevars),
                    "co_code" | "co_linetable" | "co_exceptiontable" | "co_stacksize"
                    | "co_consts" | "co_names" | "co_positions" | "co_lines" => {
                        return Err(RuntimeError::Unsupported(
                            "this Python bytecode code field is not implemented",
                        ));
                    }
                    _ => {
                        return Err(RuntimeError::AttributeMissing {
                            object: handle,
                            name: name.into(),
                        });
                    }
                };
                self.root(value)
            }
            ObjectKind::FrameLocalsProxy => match name {
                "keys" => self.proxy_method(handle, name, proxy_keys),
                "values" => self.proxy_method(handle, name, proxy_values),
                "items" => self.proxy_method(handle, name, proxy_items),
                "copy" => self.proxy_method(handle, name, proxy_copy),
                "get" => self.proxy_method(handle, name, proxy_get),
                _ => Err(RuntimeError::AttributeMissing {
                    object: handle,
                    name: name.into(),
                }),
            },
            _ => Err(RuntimeError::TypeError(
                "expected native frame/code/traceback".into(),
            )),
        }
    }
    pub(crate) fn set_native_debug_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        match self.kind(handle)? {
            ObjectKind::Frame if name == "f_lineno" => {
                return Err(RuntimeError::ValueError(
                    if matches!(value, Value::Int(_) | Value::Bool(_)) {
                        "f_lineno can only be set by a trace function"
                    } else {
                        "lineno must be an integer"
                    }
                    .into(),
                ));
            }
            ObjectKind::Traceback if name == "tb_next" => {
                let next = match value {
                    Value::None => None,
                    Value::Object(next) if self.is_traceback(next)? => Some(next),
                    _ => {
                        return Err(RuntimeError::TypeError(
                            "tb_next must be a traceback or None".into(),
                        ));
                    }
                };
                let mut current = next;
                let mut visited = HashSet::new();
                while let Some(node) = current {
                    if node == handle || !visited.insert(node) {
                        return Err(RuntimeError::ValueError("traceback loop detected".into()));
                    }
                    current = self.traceback_info(node)?.next;
                }
                let mut state = self
                    .state
                    .try_borrow_mut()
                    .map_err(|_| RuntimeError::BorrowConflict)?;
                let index = state.validate_handle(handle)?;
                let Some(Object::Traceback(traceback)) = state.slots[index].object.as_mut() else {
                    unreachable!()
                };
                traceback.next = next;
                return Ok(());
            }
            _ => {}
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }

    fn source_frame_for_trace(&self) -> RuntimeResult<Option<(u64, FrameSource)>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state
            .frames
            .last()
            .and_then(|frame| frame.source.clone().map(|source| (frame.id, source))))
    }
    pub fn trace_error_here(&self, error: RuntimeError) -> RuntimeResult<RuntimeError> {
        let RuntimeError::Raised(exception) = &error else {
            return Ok(error);
        };
        let info = self.exception_info(*exception)?;
        let Some((id, source)) = self.source_frame_for_trace()? else {
            return Ok(error);
        };
        if info.trace_state.bare_frame == Some(id)
            || info.trace_state.recorded == Some((id, info.trace_state.step))
        {
            return Ok(error);
        }
        let frame = self.materialize_frame(id)?;
        let traceback = self.allocate(Object::Traceback(NativeTracebackInfo {
            frame,
            next: info.traceback,
            lineno: source.lineno,
            source_offset: source.offset,
        }))?;
        self.set_exception_traceback(*exception, Some(traceback))?;
        let mut state = info.trace_state;
        state.recorded = Some((id, state.step));
        self.set_exception_trace_state(*exception, state)?;
        Ok(error)
    }
    pub fn trace_explicit_raise(&self, error: RuntimeError) -> RuntimeResult<RuntimeError> {
        if let RuntimeError::Raised(exception) = &error {
            let mut state = self.exception_info(*exception)?.trace_state;
            state.step = state.step.checked_add(1).ok_or(RuntimeError::Unsupported(
                "exception trace event identity exhausted",
            ))?;
            state.recorded = None;
            state.bare_frame = None;
            self.set_exception_trace_state(*exception, state)?;
        }
        self.trace_error_here(error)
    }
    pub fn trace_bare_raise(&self, error: RuntimeError) -> RuntimeResult<RuntimeError> {
        if let RuntimeError::Raised(exception) = &error {
            let mut state = self.exception_info(*exception)?.trace_state;
            state.bare_frame = self.source_frame_for_trace()?.map(|(id, _)| id);
            self.set_exception_trace_state(*exception, state)?;
        }
        Ok(error)
    }
    fn trace_selected_exception(&self, frame: &FrameSource, info: &ExceptionInfo) {
        use std::io::Write;
        static TARGET: std::sync::OnceLock<Option<(String, String)>> = std::sync::OnceLock::new();
        let target = TARGET.get_or_init(|| {
            let value = std::env::var("PYRUSTC_TRACE_CAUGHT_IN").ok()?;
            let (file, function) = value.rsplit_once(':')?;
            if file.is_empty() || function.is_empty() {
                return None;
            }
            Some((file.to_owned(), function.to_owned()))
        });
        let Some((file, function)) = target else {
            return;
        };
        let Ok(code) = self.code_info(frame.code) else {
            return;
        };
        if !code.filename.ends_with(file.as_str()) || &code.qualname != function {
            return;
        }

        let mut stderr = std::io::stderr().lock();
        let _ = writeln!(stderr, "pyrustc raised {}: {}", info.type_name, info.message);
        let mut seen = HashSet::new();
        let mut current = info.traceback;
        while let Some(handle) = current {
            if !seen.insert(handle) {
                break;
            }
            let Ok(traceback) = self.traceback_info(handle) else {
                break;
            };
            let Ok(frame) = self.frame_info(traceback.frame) else {
                break;
            };
            let Ok(code) = self.code_info(frame.code) else {
                break;
            };
            let _ = writeln!(stderr, "  {}:{} in {}", code.filename, traceback.lineno, code.qualname);
            current = traceback.next;
        }
    }

    /// Called while the callee frame is still alive, immediately before its
    /// native call/import guard is dropped on an Err return.
    pub fn propagate_frame_error(&self, error: RuntimeError) -> RuntimeError {
        let result = (|| {
            let source = self.source_frame_for_trace()?;
            if let (RuntimeError::Unsupported(operation), Some((_, frame))) = (&error, &source)
                && std::env::var_os("PYRUSTC_TRACE_UNSUPPORTED").as_deref()
                    == Some(std::ffi::OsStr::new("1"))
                && let Ok(code) = self.code_info(frame.code)
            {
                use std::io::Write;
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "pyrustc unsupported at {}:{} in {}: {operation}",
                    code.filename,
                    frame.lineno,
                    code.qualname,
                );
            }
            let error = if source.is_some() {
                self.trace_error_here(self.prepare_error(error)?)?
            } else {
                // Preserve the host NativeCode ABI. Internal/builtin callbacks
                // do not become Python frames merely by returning an error.
                match error {
                    RuntimeError::Raised(exception) => self.raise_preserved(exception)?,
                    other => other,
                }
            };
            if let RuntimeError::Raised(exception) = &error {
                let info = self.exception_info(*exception)?;
                if let Some((_, frame)) = &source {
                    self.trace_selected_exception(frame, &info);
                }
                let mut state = info.trace_state;
                state.step = state.step.checked_add(1).ok_or(RuntimeError::Unsupported(
                    "exception propagation identity exhausted",
                ))?;
                state.recorded = None;
                state.bare_frame = None;
                self.set_exception_trace_state(*exception, state)?;
            }
            Ok(error)
        })();
        match result {
            Ok(error) | Err(error) => error,
        }
    }
}

fn proxy_arity(arguments: &crate::BoundCall, min: usize, max: usize) -> RuntimeResult<()> {
    if (min..=max).contains(&arguments.varargs.len()) {
        Ok(())
    } else {
        Err(RuntimeError::TypeError(
            "incorrect FrameLocalsProxy method argument count".into(),
        ))
    }
}

#[cfg(test)]
mod recursion_limit_tests {
    use super::*;

    fn attach(heap: &Heap, namespace: ObjectHandle) -> RuntimeResult<()> {
        let namespace = Value::Object(namespace);
        heap.set_frame_source("recursion.py", "body", 1, 1, namespace.clone(), namespace)
    }

    fn assert_recursion_error(heap: &Heap, error: RuntimeError, message: &str) {
        assert!(heap.error_matches(&error, BuiltinType::RecursionError).unwrap());
        let RuntimeError::Raised(exception) = error else {
            panic!("expected a real RecursionError instance");
        };
        assert_eq!(heap.exception_info(exception).unwrap().arguments, [Value::from(message)]);
        heap.clear_exception(exception).unwrap();
    }

    #[test]
    fn recursion_limit_counts_source_frames_once_and_recovers_after_removal() {
        let heap = Heap::new();
        let other_heap = Heap::new();
        let namespace = heap.dict().unwrap();
        let _namespace = heap.root(Value::Object(namespace)).unwrap();
        let outer = heap.begin_frame().unwrap();
        attach(&heap, namespace).unwrap();
        assert_eq!(heap.recursion_limit().unwrap(), 1000);
        assert_recursion_error(
            &heap,
            heap.set_recursion_limit(1).unwrap_err(),
            "cannot set the recursion limit to 1 at the recursion depth 1: the limit is too low",
        );
        heap.set_recursion_limit(2).unwrap();
        assert_eq!(other_heap.recursion_limit().unwrap(), 1000);

        let _native_scope = heap.begin_frame().unwrap();
        let inner = heap.begin_frame().unwrap();
        attach(&heap, namespace).unwrap();
        attach(&heap, namespace).unwrap();
        let denied = heap.begin_frame().unwrap();
        assert_recursion_error(&heap, attach(&heap, namespace).unwrap_err(), "maximum recursion depth exceeded");
        drop(denied);

        drop(outer);
        assert_eq!(heap.state.borrow().source_frame_depth, 1);
        drop(inner);
        assert_eq!(heap.state.borrow().source_frame_depth, 0);
        heap.set_recursion_limit(1).unwrap();
        let recovered = heap.begin_frame().unwrap();
        attach(&heap, namespace).unwrap();
        drop(recovered);
        assert!(!heap.has_source_execution_frame().unwrap());
    }

    fn generator_step(_: &mut Heap, _: ObjectHandle) -> RuntimeResult<Option<Value>> {
        Ok(Some(Value::from(7)))
    }

    #[test]
    fn recursion_limit_counts_active_generator_frames_and_closes_a_denied_resume() {
        let heap = Heap::new();
        let globals = heap.module("recursion_fixture").unwrap();
        let _globals = heap.root(Value::Object(globals)).unwrap();
        let namespace = heap.module_dict(globals).unwrap();
        let mut metadata = NativeCodeMetadata::new("recursion.py", "generator", "generator", 1);
        metadata.flags = 0x0023;
        let generator = heap.generator_new(generator_step, metadata, globals, namespace, Value::None, 0).unwrap();
        let _generator = heap.root(Value::Object(generator)).unwrap();
        assert_eq!(heap.state.borrow().source_frame_depth, 0);

        let outer = heap.begin_frame().unwrap();
        attach(&heap, namespace).unwrap();
        heap.set_recursion_limit(2).unwrap();
        let mut resumed = heap.resume_generator(generator).unwrap();
        assert_eq!(heap.state.borrow().source_frame_depth, 2);
        resumed.suspend();
        drop(resumed);
        assert_eq!(heap.state.borrow().source_frame_depth, 1);

        let inner = heap.begin_frame().unwrap();
        attach(&heap, namespace).unwrap();
        let error = heap.resume_generator(generator).err().unwrap();
        assert_recursion_error(&heap, error, "maximum recursion depth exceeded");
        let info = heap.generator_info(generator).unwrap();
        assert_eq!(info.state, crate::GeneratorState::Closed);
        assert!(info.frame.is_none());
        drop(inner);
        drop(outer);
        assert_eq!(heap.state.borrow().source_frame_depth, 0);
    }
}

#[cfg(test)]
mod annotation_context_tests {
    use super::*;
    fn step(heap: &mut Heap, _: ObjectHandle) -> RuntimeResult<Option<Value>> {
        let ctx = heap.current_annotation_context()?.unwrap();
        let frame = heap.get_frame(0)?;
        assert_eq!(
            heap.frame_info(frame.get()?.object().unwrap())?
                .annotation_context,
            Some(ctx)
        );
        heap.collect()?;
        Ok(Some(Value::Object(ctx)))
    }
    fn body(heap: &mut Heap, _: ObjectHandle) -> RuntimeResult<Value> {
        let ctx = heap.current_annotation_context()?.unwrap();
        let frame = heap.frame_info(heap.get_frame(0)?.get()?.object().unwrap())?;
        assert_eq!(frame.annotation_context, Some(ctx));
        assert_eq!(
            frame.globals,
            heap.annotation_context_info(ctx)?.lookup_dict
        );
        heap.collect()?;
        Ok(Value::Object(ctx))
    }
    #[test]
    fn explicit_annotation_context_is_non_inheriting_traced_and_captured_by_lazy_frames() {
        let heap = Heap::new();
        let globals = heap.module("annotation_frame_fixture").unwrap();
        let lookup = heap.dict().unwrap();
        heap.dict_set(lookup, Value::from("symbol"), Value::from("fake"))
            .unwrap();
        let locals = heap.locals_storage(vec![]).unwrap();
        let context = heap
            .annotation_context(crate::AnnotationContextSpec {
                mode: crate::AnnotationMode::ForwardRef,
                allow_evaluation: true,
                owner: Value::None,
                lookup_dict: lookup,
                origin_globals: Some(globals),
                captured_builtins: Value::None,
                original_closure: None,
                fake_closure: None,
                override_locals: None,
                type_params: None,
                extra_names: None,
            })
            .unwrap();
        let (generator, coroutine) = {
            let _frame = heap
                .begin_frame_with_annotation_context(None, Some(context))
                .unwrap();
            assert_eq!(heap.current_annotation_context().unwrap(), Some(context));
            let mut code =
                NativeCodeMetadata::new("annotation_frame_fixture.py", "factory", "factory", 1);
            code.flags = 3;
            heap.set_frame_code(code, 1, 0, Value::Object(globals), Value::Object(locals))
                .unwrap();
            let frame = heap.get_frame(0).unwrap();
            assert_eq!(
                heap.frame_info(frame.get().unwrap().object().unwrap())
                    .unwrap()
                    .globals,
                lookup
            );
            {
                let _ordinary = heap.begin_frame_with_builtins(None).unwrap();
                assert_eq!(heap.current_annotation_context().unwrap(), None);
                let mut code = NativeCodeMetadata::new(
                    "annotation_frame_fixture.py",
                    "ordinary",
                    "ordinary",
                    2,
                );
                code.flags = 3;
                heap.set_frame_code(code, 2, 0, Value::Object(globals), Value::Object(locals))
                    .unwrap();
                let frame = heap.get_frame(0).unwrap();
                let frame = heap
                    .frame_info(frame.get().unwrap().object().unwrap())
                    .unwrap();
                assert!(frame.annotation_context.is_none());
                assert_eq!(frame.globals, heap.module_dict(globals).unwrap());
            }
            assert_eq!(heap.current_annotation_context().unwrap(), Some(context));
            let mut code =
                NativeCodeMetadata::new("annotation_frame_fixture.py", "generator", "generator", 3);
            code.flags = 35;
            let generator = heap
                .generator_new(step, code, globals, locals, Value::None, 0)
                .unwrap();
            let mut code =
                NativeCodeMetadata::new("annotation_frame_fixture.py", "coroutine", "coroutine", 4);
            code.flags = 131;
            let coroutine = heap.coroutine_new(body, code, globals, locals, 0).unwrap();
            (
                heap.root(Value::Object(generator)).unwrap(),
                heap.root(Value::Object(coroutine)).unwrap(),
            )
        };
        assert_eq!(heap.current_annotation_context().unwrap(), None);
        heap.collect().unwrap();
        assert_eq!(
            heap.annotation_context_info(context).unwrap().lookup_dict,
            lookup
        );
        let g = generator.get().unwrap().object().unwrap();
        let c = coroutine.get().unwrap().object().unwrap();
        let gframe = heap.generator_info(g).unwrap().frame.unwrap();
        let cframe = heap.coroutine_info(c).unwrap().frame.unwrap();
        assert_eq!(
            heap.frame_info(gframe).unwrap().annotation_context,
            Some(context)
        );
        assert_eq!(heap.frame_info(cframe).unwrap().globals, lookup);
        let yielded = heap.generator_next(g).unwrap();
        assert_eq!(yielded.get().unwrap(), Value::Object(context));
        drop(yielded);
        heap.generator_close(g).unwrap();
        let returned = crate::await_no_suspend(&heap, Value::Object(c)).unwrap();
        assert_eq!(returned, Value::Object(context));
        assert_eq!(heap.current_annotation_context().unwrap(), None);
        drop(generator);
        drop(coroutine);
        heap.collect().unwrap();
        assert!(matches!(
            heap.kind(context),
            Err(RuntimeError::StaleHandle(_))
        ));
    }
    #[test]
    fn foreign_annotation_context_is_rejected_before_frame_registration() {
        let heap = Heap::new();
        let foreign = Heap::new().module("foreign").unwrap();
        assert!(matches!(
            heap.begin_frame_with_annotation_context(None, Some(foreign)),
            Err(RuntimeError::ForeignHeap { .. })
        ));
        assert_eq!(heap.collect().unwrap().frames, 0);
    }
}
fn proxy_keys(
    heap: &mut Heap,
    proxy: Option<ObjectHandle>,
    arguments: crate::BoundCall,
) -> RuntimeResult<Value> {
    proxy_arity(&arguments, 0, 0)?;
    heap.frame_locals_keys(proxy.unwrap())?.get()
}
fn proxy_values(
    heap: &mut Heap,
    proxy: Option<ObjectHandle>,
    arguments: crate::BoundCall,
) -> RuntimeResult<Value> {
    proxy_arity(&arguments, 0, 0)?;
    let values = heap
        .frame_locals_pairs(proxy.unwrap())?
        .into_iter()
        .map(|(_, value)| value)
        .collect();
    Ok(Value::Object(heap.list(values)?))
}
fn proxy_items(
    heap: &mut Heap,
    proxy: Option<ObjectHandle>,
    arguments: crate::BoundCall,
) -> RuntimeResult<Value> {
    proxy_arity(&arguments, 0, 0)?;
    let mut values = Vec::new();
    for (key, value) in heap.frame_locals_pairs(proxy.unwrap())? {
        values.push(Value::Object(heap.tuple(vec![key, value])?));
    }
    Ok(Value::Object(heap.list(values)?))
}
fn proxy_copy(
    heap: &mut Heap,
    proxy: Option<ObjectHandle>,
    arguments: crate::BoundCall,
) -> RuntimeResult<Value> {
    proxy_arity(&arguments, 0, 0)?;
    heap.frame_locals_copy(proxy.unwrap())?.get()
}
fn proxy_get(
    heap: &mut Heap,
    proxy: Option<ObjectHandle>,
    arguments: crate::BoundCall,
) -> RuntimeResult<Value> {
    proxy_arity(&arguments, 1, 2)?;
    Ok(heap
        .frame_local_lookup(proxy.unwrap(), &arguments.varargs[0])?
        .unwrap_or_else(|| arguments.varargs.get(1).cloned().unwrap_or(Value::None)))
}
