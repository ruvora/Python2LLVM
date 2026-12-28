use crate::*;
use std::collections::HashSet;

/// Rooted synchronous `except*` selection/merge state. Every source handler
/// remains ordinary AOT Rust. Suspended handlers use separate continuation data.
pub struct ExceptStar {
    heap: Heap,
    original: RootGuard,
    remaining: Option<RootGuard>,
    current: Option<RootGuard>,
    raised: Vec<RootGuard>,
    active: Option<ActiveExceptionGuard>,
    naked: bool,
    matched: bool,
}
impl Heap {
    pub fn begin_except_star(&self, error: RuntimeError) -> RuntimeResult<ExceptStar> {
        let error = self.prepare_error(error)?;
        let RuntimeError::Raised(original) = error else {
            return Err(error);
        };
        let original_root = self.root(Value::Object(original))?;
        let naked = !self.is_exception_group(original)?;
        let remaining = Some(self.root(Value::Object(original))?);
        let active = Some(self.enter_exception(original)?);
        Ok(ExceptStar {
            heap: self.clone(),
            original: original_root,
            remaining,
            current: None,
            raised: vec![],
            active,
            naked,
            matched: false,
        })
    }
    pub fn validate_except_star_selector(&self, selector: &Value) -> RuntimeResult<()> {
        // CPython evaluates and validates every selector even after the entire
        // incoming exception has already been handled by an earlier clause.
        let classes = match selector.object() {
            Some(h) if self.kind(h)? == ObjectKind::Tuple => self.tuple_items(h)?,
            _ => vec![selector.clone()],
        };
        let base = self.builtin_type(BuiltinType::BaseException)?;
        let group = self.builtin_type(BuiltinType::BaseExceptionGroup)?;
        for value in classes {
            let Some(class) = value
                .object()
                .filter(|h| self.kind(*h) == Ok(ObjectKind::Type))
            else {
                return Err(RuntimeError::TypeError(
                    "catching classes that do not inherit from BaseException is not allowed".into(),
                ));
            };
            if !self.is_subclass(class, base)? {
                return Err(RuntimeError::TypeError(
                    "catching classes that do not inherit from BaseException is not allowed".into(),
                ));
            }
            if self.is_subclass(class, group)? {
                return Err(RuntimeError::TypeError(
                    "catching ExceptionGroup with except* is not allowed. Use except instead."
                        .into(),
                ));
            }
        }
        Ok(())
    }
}
impl ExceptStar {
    pub fn select(&mut self, selector: Value) -> RuntimeResult<Option<RootGuard>> {
        let _selector = self.heap.root(selector.clone())?;
        self.heap.validate_except_star_selector(&selector)?;
        let Some(rest) = self.remaining.as_ref() else {
            return Ok(None);
        };
        let original = rest.get()?.object().unwrap();
        let (matched, remaining) = if self
            .heap
            .matches_exception(&RuntimeError::Raised(original), &selector)?
        {
            let matched = if self.heap.is_exception_group(original)? {
                original
            } else {
                let children = self.heap.tuple(vec![Value::Object(original)])?;
                let _children = self.heap.root(Value::Object(children))?;
                let wrapper = self.heap.builtin_exception(
                    BuiltinType::BaseExceptionGroup,
                    vec![Value::from(""), Value::Object(children)],
                    None,
                )?;
                let mut trace = self.heap.exception_info(wrapper)?.trace_state;
                trace.context_ready = true;
                self.heap.set_exception_trace_state(wrapper, trace)?;
                self.heap.trace_error_here(RuntimeError::Raised(wrapper))?;
                wrapper
            };
            (Some(self.heap.root(Value::Object(matched))?), None)
        } else if self.heap.is_exception_group(original)? {
            let mut heap = self.heap.clone();
            let split = heap.get_attribute(Value::Object(original), "split")?;
            let pair = crate::contexts::call_bound(&heap, &split, vec![selector])?;
            let pair_value = pair.get()?;
            let name = heap
                .type_metadata(heap.type_of(&Value::Object(original))?)?
                .name;
            let Some(tuple) = pair_value
                .object()
                .filter(|h| heap.kind(*h) == Ok(ObjectKind::Tuple))
            else {
                return Err(RuntimeError::TypeError(format!(
                    "{name}.split must return a tuple, not {}",
                    heap.type_metadata(heap.type_of(&pair_value)?)?.name
                )));
            };
            if heap.tuple_native_class(tuple)?.is_some() {
                return Err(RuntimeError::TypeError(format!(
                    "{name}.split must return a tuple, not {}",
                    heap.type_metadata(heap.type_of(&pair_value)?)?.name
                )));
            }
            let parts = heap.tuple_items(tuple)?;
            if parts.len() < 2 {
                return Err(RuntimeError::TypeError(format!(
                    "{name}.split must return a 2-tuple, got tuple of size {}",
                    parts.len()
                )));
            }
            let mut values = Vec::new();
            for part in parts.into_iter().take(2) {
                if part == Value::None {
                    values.push(None);
                } else {
                    let Some(h) = part
                        .object()
                        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Exception))
                    else {
                        return Err(RuntimeError::Unsupported(
                            "except* split results must be exceptions or None",
                        ));
                    };
                    values.push(Some(heap.root(Value::Object(h))?));
                }
            }
            (values.remove(0), values.remove(0))
        } else {
            (None, Some(self.heap.root(Value::Object(original))?))
        };
        self.remaining = remaining;
        if let Some(matched) = matched {
            let handle = matched.get()?.object().unwrap();
            self.active.take();
            self.active = Some(self.heap.enter_exception(handle)?);
            self.current = Some(matched);
            self.matched = true;
            return self.heap.root(Value::Object(handle)).map(Some);
        }
        Ok(None)
    }
    pub fn record_handler(&mut self, flow: CapturedFlow) -> RuntimeResult<()> {
        match flow.outcome {
            Ok(Flow::Next) => Ok(()),
            Ok(_) => Err(RuntimeError::Unsupported(
                "an except* handler cannot leave with return, break, or continue",
            )),
            Err(error) => {
                let error = self.heap.prepare_error(error)?;
                let RuntimeError::Raised(exception) = error else {
                    return Err(error);
                };
                self.raised.push(self.heap.root(Value::Object(exception))?);
                self.heap.clear_exception(exception)?;
                Ok(())
            }
        }
    }
    pub fn finish(mut self) -> RuntimeResult<CapturedFlow> {
        let original = self.original.get()?.object().unwrap();
        let mut raised = self
            .raised
            .iter()
            .map(|v| v.get().map(|v| v.object().unwrap()))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let merged = (|| -> RuntimeResult<Option<(ObjectHandle, bool)>> {
            Ok(if self.naked {
                if let Some(exception) = raised.first() {
                    Some((*exception, false))
                } else if !self.matched {
                    Some((original, false))
                } else {
                    None
                }
            } else {
                if let Some(rest) = &self.remaining {
                    raised.push(rest.get()?.object().unwrap());
                }
                if raised.is_empty() {
                    return Ok(None);
                }
                let mut new = Vec::new();
                let mut keep = HashSet::new();
                for exception in raised {
                    if self
                        .heap
                        .same_exception_group_metadata(exception, original)?
                    {
                        self.heap.collect_group_leaf_ids(exception, &mut keep)?;
                    } else {
                        new.push(Value::Object(exception));
                    }
                }
                let projected = self.heap.project_exception_group(original, keep)?;
                let _projected = projected
                    .map(|v| self.heap.root(Value::Object(v)))
                    .transpose()?;
                if let Some(group) = projected {
                    new.push(Value::Object(group));
                }
                if new.is_empty() {
                    None
                } else if new.len() == 1 {
                    Some((new[0].object().unwrap(), false))
                } else {
                    let list = self.heap.list(new)?;
                    let _list = self.heap.root(Value::Object(list))?;
                    let group = self.heap.builtin_exception(
                        BuiltinType::BaseExceptionGroup,
                        vec![Value::from(""), Value::Object(list)],
                        None,
                    )?;
                    Some((group, true))
                }
            })
        })();
        let result = match merged {
            Ok(result) => result,
            Err(error) => return Err(self.heap.contextual_error(error)),
        };
        let root = result
            .map(|(h, _)| self.heap.root(Value::Object(h)))
            .transpose()?;
        self.active.take();
        let outcome = match result {
            None => Ok(Flow::Next),
            Some((h, true)) => {
                // PREP_RERAISE_STAR synthesizes a container without raising it
                // at the handler location. Only subsequent caller unwinding
                // contributes a traceback frame to this new outer group.
                let error = self.heap.raise_prepared(h)?;
                Err(self.heap.trace_bare_raise(error)?)
            }
            Some((h, false)) => Err(self.heap.raise_preserved(h)?),
        };
        let _root = root;
        CapturedFlow::new(&self.heap, outcome)
    }
}
