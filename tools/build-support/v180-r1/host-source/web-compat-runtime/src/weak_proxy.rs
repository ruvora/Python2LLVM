//! Real weak proxies: only each operation roots the referent. No referent edge
//! is retained by the proxy, its cache, or a bound proxy slot.
use crate::*;

#[derive(Clone, Debug)]
pub(crate) struct NativeWeakProxyInfo {
    pub reference: NativeWeakReference,
    pub callable: bool,
}
impl Heap {
    pub fn weak_proxy(&self, target: ObjectHandle) -> RuntimeResult<RootGuard> {
        let _target = self.root(Value::Object(target))?;
        self.check_weak_reference_target(target)?;
        if let Some(proxy) = self.cached_weak_proxy(target)? {
            return self.root(Value::Object(proxy));
        }
        let class = self.type_of(&Value::Object(target))?;
        let callable = matches!(
            self.kind(target)?,
            ObjectKind::Function | ObjectKind::BoundMethod | ObjectKind::Type
        ) || self.lookup_type_attr(class, "__call__")?.is_some();
        self.builtin_type(if callable {
            BuiltinType::CallableProxyType
        } else {
            BuiltinType::ProxyType
        })?;
        let proxy = self.allocate_weak_proxy(target, callable, None)?;
        let root = self.root(Value::Object(proxy))?;
        self.cache_weak_proxy(target, proxy)?;
        Ok(root)
    }
    #[cfg(test)]
    pub(crate) fn weak_proxy_native_callback(
        &self,
        target: ObjectHandle,
        callback: ObjectHandle,
    ) -> RuntimeResult<RootGuard> {
        let _roots = [
            self.root(Value::Object(target))?,
            self.root(Value::Object(callback))?,
        ];
        self.check_weak_reference_target(target)?;
        if self.kind(callback)? != ObjectKind::Function || !self.function_is_builtin(callback)? {
            return Err(RuntimeError::Unsupported(
                "weakref proxy callbacks currently require a trusted native builtin function",
            ));
        }
        let class = self.type_of(&Value::Object(target))?;
        let callable = matches!(
            self.kind(target)?,
            ObjectKind::Function | ObjectKind::BoundMethod | ObjectKind::Type
        ) || self.lookup_type_attr(class, "__call__")?.is_some();
        self.builtin_type(if callable {
            BuiltinType::CallableProxyType
        } else {
            BuiltinType::ProxyType
        })?;
        self.root(Value::Object(self.allocate_weak_proxy(
            target,
            callable,
            Some(Value::Object(callback)),
        )?))
    }
    pub(crate) fn weak_proxy_with_callback(
        &self,
        target: ObjectHandle,
        callback: Option<Value>,
    ) -> RuntimeResult<RootGuard> {
        let callback = callback.filter(|value| *value != Value::None);
        let Some(callback) = callback else { return self.weak_proxy(target); };
        let _roots = [self.root(Value::Object(target))?, self.root(callback.clone())?];
        self.check_weak_reference_target(target)?;
        let class = self.type_of(&Value::Object(target))?;
        let callable = matches!(self.kind(target)?, ObjectKind::Function | ObjectKind::BoundMethod | ObjectKind::Type)
            || self.lookup_type_attr(class, "__call__")?.is_some();
        self.builtin_type(if callable {BuiltinType::CallableProxyType} else {BuiltinType::ProxyType})?;
        self.root(Value::Object(self.allocate_weak_proxy(target, callable, Some(callback))?))
    }
    pub fn weak_proxy_target(&self, proxy: ObjectHandle) -> RuntimeResult<RootGuard> {
        let info = self.weak_proxy_info(proxy)?;
        if !info.reference.cleared {
            match self.validate(&Value::Object(info.reference.target)) {
                Ok(()) => return self.root(Value::Object(info.reference.target)),
                Err(RuntimeError::StaleHandle(_)) => {}
                Err(error) => return Err(error),
            }
        }
        let error = self.builtin_exception(
            BuiltinType::ReferenceError,
            vec![Value::from("weakly-referenced object no longer exists")],
            None,
        )?;
        Err(self.raise(error)?)
    }
    pub(crate) fn unproxy(&self, value: &Value) -> RuntimeResult<RootGuard> {
        match value.object() {
            Some(h) if self.kind(h)? == ObjectKind::WeakProxy => self.weak_proxy_target(h),
            _ => self.root(value.clone()),
        }
    }
    pub(crate) fn call_weak_proxy(
        &mut self,
        proxy: ObjectHandle,
        call: CallArgs,
    ) -> RuntimeResult<RootGuard> {
        if !self.weak_proxy_info(proxy)?.callable {
            return Err(RuntimeError::TypeError(
                "'weakref.ProxyType' object is not callable".into(),
            ));
        }
        let target = self.weak_proxy_target(proxy)?;
        self.call(target.get()?.object().unwrap(), call)
    }
    pub(crate) fn initialize_weak_proxy_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if !matches!(
            kind,
            BuiltinType::ProxyType | BuiltinType::CallableProxyType
        ) {
            return Ok(());
        }
        self.set_attr(class, "__hash__", Value::None)?;
        let slots: &[(&str, NativeCode)] = &[
            ("__str__", proxy_str),
            ("__len__", proxy_len),
            ("__bool__", proxy_bool),
            ("__iter__", proxy_iter),
            ("__next__", proxy_next),
            ("__contains__", proxy_contains),
            ("__getitem__", proxy_getitem),
            ("__setitem__", proxy_setitem),
            ("__delitem__", proxy_delitem),
            ("__int__", proxy_int),
            ("__float__", proxy_float),
            ("__index__", proxy_index),
            ("__neg__", proxy_neg),
            ("__pos__", proxy_pos),
            ("__abs__", proxy_abs),
            ("__invert__", proxy_invert),
            ("__add__", proxy_add),
            ("__radd__", proxy_radd),
            ("__sub__", proxy_sub),
            ("__rsub__", proxy_rsub),
            ("__mul__", proxy_mul),
            ("__rmul__", proxy_rmul),
            ("__mod__", proxy_mod),
            ("__rmod__", proxy_rmod),
            ("__truediv__", proxy_div),
            ("__rtruediv__", proxy_rdiv),
            ("__floordiv__", proxy_floor),
            ("__rfloordiv__", proxy_rfloor),
            ("__pow__", proxy_pow),
            ("__rpow__", proxy_rpow),
            ("__lshift__", proxy_shl),
            ("__rlshift__", proxy_rshl),
            ("__rshift__", proxy_shr),
            ("__rrshift__", proxy_rshr),
            ("__or__", proxy_or),
            ("__ror__", proxy_ror),
            ("__and__", proxy_and),
            ("__rand__", proxy_rand),
            ("__xor__", proxy_xor),
            ("__rxor__", proxy_rxor),
            ("__matmul__", proxy_matmul),
            ("__rmatmul__", proxy_rmatmul),
            ("__eq__", proxy_eq),
            ("__ne__", proxy_ne),
            ("__lt__", proxy_lt),
            ("__le__", proxy_le),
            ("__gt__", proxy_gt),
            ("__ge__", proxy_ge),
            ("__iadd__", proxy_iadd),
            ("__isub__", proxy_isub),
            ("__imul__", proxy_imul),
            ("__imod__", proxy_imod),
            ("__itruediv__", proxy_idiv),
            ("__ifloordiv__", proxy_ifloor),
            ("__ipow__", proxy_ipow),
            ("__ilshift__", proxy_ishl),
            ("__irshift__", proxy_ishr),
            ("__ior__", proxy_ior),
            ("__iand__", proxy_iand),
            ("__ixor__", proxy_ixor),
            ("__imatmul__", proxy_imatmul),
            ("__divmod__", proxy_divmod),
            ("__rdivmod__", proxy_rdivmod),
        ];
        for &(name, code) in slots {
            let d = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(d))?;
        }
        if kind == BuiltinType::CallableProxyType {
            let d = self.slot_wrapper_descriptor(class, "__call__", None, proxy_call)?;
            self.set_attr(class, "__call__", Value::Object(d))?;
        }
        Ok(())
    }
}
fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<RootGuard> {
    let receiver = heap.native_method_receiver(env)?;
    let h = receiver
        .object()
        .ok_or_else(|| RuntimeError::TypeError("weak proxy slot requires proxy".into()))?;
    heap.weak_proxy_target(h)
}
fn arity(call: &BoundCall, n: usize) -> RuntimeResult<()> {
    if !call.varkw.is_empty() || call.varargs.len() != n {
        Err(RuntimeError::TypeError(format!(
            "expected {n} arguments, got {}",
            call.varargs.len()
        )))
    } else {
        Ok(())
    }
}
fn proxy_str(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 0)?;
    let t = receiver(h, e)?;
    crate::string_value(h, &t.get()?).map(Value::from)
}
fn proxy_len(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 0)?;
    let t = receiver(h, e)?;
    Ok(Value::Int(crate::length(h, &t.get()?)?.into()))
}
fn proxy_bool(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 0)?;
    let t = receiver(h, e)?;
    Ok(Value::Bool(crate::truthy(h, &t.get()?)?))
}
fn proxy_iter(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 0)?;
    let t = receiver(h, e)?;
    crate::iter_value(h, &t.get()?)?.get()
}
fn proxy_next(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 0)?;
    let t = receiver(h, e)?;
    let value = t.get()?;
    let kind = h.kind(value.object().unwrap())?;
    if !matches!(
        kind,
        ObjectKind::Iterator
            | ObjectKind::Generator
            | ObjectKind::CoroutineWrapper
            | ObjectKind::AsyncGeneratorASend
            | ObjectKind::AsyncGeneratorAThrow
            | ObjectKind::AnextAwaitable
    ) && h
        .lookup_type_attr(h.type_of(&value)?, "__next__")?
        .is_none()
    {
        return Err(RuntimeError::TypeError(format!(
            "Weakref proxy referenced a non-iterator '{}' object",
            h.type_metadata(h.type_of(&value)?)?.name
        )));
    }
    match crate::iterator_next(h, &value)? {
        Some(v) => v.get(),
        None => {
            let error = h.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
            Err(h.raise(error)?)
        }
    }
}
fn proxy_contains(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 1)?;
    let t = receiver(h, e)?;
    Ok(Value::Bool(crate::contains_value(
        h,
        &t.get()?,
        &c.varargs[0],
    )?))
}
fn proxy_getitem(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 1)?;
    let t = receiver(h, e)?;
    let key = h.unproxy(&c.varargs[0])?;
    crate::get_item(h, t.get()?, key.get()?)
}
fn proxy_setitem(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 2)?;
    let t = receiver(h, e)?;
    crate::set_item(h, t.get()?, c.varargs[0].clone(), c.varargs[1].clone())?;
    Ok(Value::None)
}
fn proxy_delitem(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 1)?;
    let t = receiver(h, e)?;
    crate::delete_item(h, t.get()?, c.varargs[0].clone())?;
    Ok(Value::None)
}
fn proxy_call(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    let p = h.native_method_receiver(e)?.object().unwrap();
    let mut arguments = c
        .varargs
        .into_iter()
        .map(Argument::Positional)
        .collect::<Vec<_>>();
    arguments.extend(c.varkw.into_iter().map(|(k, v)| Argument::Keyword(k, v)));
    h.call_weak_proxy(p, CallArgs { arguments })?.get()
}
macro_rules! binary {
    ($name:ident,$op:ident,$reverse:expr,$inplace:expr) => {
        fn $name(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
            arity(&c, 1)?;
            let a = receiver(h, e)?;
            let b = h.unproxy(&c.varargs[0])?;
            let (a, b) = if $reverse {
                (b.get()?, a.get()?)
            } else {
                (a.get()?, b.get()?)
            };
            if $inplace {
                crate::inplace_operation(h, a, b, BinaryOperator::$op)
            } else {
                crate::binary_operation(h, a, b, BinaryOperator::$op)
            }
        }
    };
}
binary!(proxy_add, Add, false, false);
binary!(proxy_radd, Add, true, false);
binary!(proxy_iadd, Add, false, true);
binary!(proxy_sub, Subtract, false, false);
binary!(proxy_rsub, Subtract, true, false);
binary!(proxy_isub, Subtract, false, true);
binary!(proxy_mul, Multiply, false, false);
binary!(proxy_rmul, Multiply, true, false);
binary!(proxy_imul, Multiply, false, true);
binary!(proxy_mod, Modulo, false, false);
binary!(proxy_rmod, Modulo, true, false);
binary!(proxy_imod, Modulo, false, true);
binary!(proxy_div, TrueDivide, false, false);
binary!(proxy_rdiv, TrueDivide, true, false);
binary!(proxy_idiv, TrueDivide, false, true);
binary!(proxy_floor, FloorDivide, false, false);
binary!(proxy_rfloor, FloorDivide, true, false);
binary!(proxy_ifloor, FloorDivide, false, true);
binary!(proxy_pow, Power, false, false);
binary!(proxy_rpow, Power, true, false);
binary!(proxy_ipow, Power, false, true);
binary!(proxy_shl, LeftShift, false, false);
binary!(proxy_rshl, LeftShift, true, false);
binary!(proxy_ishl, LeftShift, false, true);
binary!(proxy_shr, RightShift, false, false);
binary!(proxy_rshr, RightShift, true, false);
binary!(proxy_ishr, RightShift, false, true);
binary!(proxy_or, BitOr, false, false);
binary!(proxy_ror, BitOr, true, false);
binary!(proxy_ior, BitOr, false, true);
binary!(proxy_and, BitAnd, false, false);
binary!(proxy_rand, BitAnd, true, false);
binary!(proxy_iand, BitAnd, false, true);
binary!(proxy_xor, BitXor, false, false);
binary!(proxy_rxor, BitXor, true, false);
binary!(proxy_ixor, BitXor, false, true);
binary!(proxy_matmul, MatrixMultiply, false, false);
binary!(proxy_rmatmul, MatrixMultiply, true, false);
binary!(proxy_imatmul, MatrixMultiply, false, true);
macro_rules! comparison {
    ($name:ident,$op:ident) => {
        fn $name(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
            arity(&c, 1)?;
            let a = receiver(h, e)?;
            let b = h.unproxy(&c.varargs[0])?;
            crate::compare_values(h, a.get()?, b.get()?, Comparison::$op)
        }
    };
}
comparison!(proxy_eq, Equal);
comparison!(proxy_ne, NotEqual);
comparison!(proxy_lt, Less);
comparison!(proxy_le, LessEqual);
comparison!(proxy_gt, Greater);
comparison!(proxy_ge, GreaterEqual);
macro_rules! unary {
    ($name:ident,$function:ident) => {
        fn $name(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
            arity(&c, 0)?;
            let t = receiver(h, e)?;
            crate::$function(h, t.get()?)
        }
    };
}
unary!(proxy_neg, negate);
unary!(proxy_pos, positive);
unary!(proxy_invert, invert);
fn proxy_abs(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 0)?;
    let t = receiver(h, e)?;
    crate::native_operator_call(h, "abs", &[t.get()?])
}
fn conversion(h: &Heap, e: Option<ObjectHandle>, c: BoundCall, slot: &str) -> RuntimeResult<Value> {
    arity(&c, 0)?;
    let t = receiver(h, e)?;
    if let Some(v) = invoke_special(h, &t.get()?, slot, &[])? {
        return v.get();
    }
    Err(RuntimeError::TypeError(format!(
        "'{}' object has no {slot}",
        h.type_metadata(h.type_of(&t.get()?)?)?.name
    )))
}
fn proxy_int(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 0)?;
    let t = receiver(h, e)?;
    let mut call = CallArgs::default();
    call.positional(t.get()?);
    h.construct_integer_value(h.builtin_type(BuiltinType::Int)?, &call)?
        .get()
}
fn proxy_float(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    conversion(h, e, c, "__float__")
}
fn proxy_index(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    arity(&c, 0)?;
    let t = receiver(h, e)?;
    crate::native_operator_index(h, &t.get()?)
}
fn divmod(h: &Heap, e: Option<ObjectHandle>, c: BoundCall, reverse: bool) -> RuntimeResult<Value> {
    arity(&c, 1)?;
    let a = receiver(h, e)?;
    let b = h.unproxy(&c.varargs[0])?;
    if reverse {
        crate::native_divmod(h, b.get()?, a.get()?)
    } else {
        crate::native_divmod(h, a.get()?, b.get()?)
    }
}
fn proxy_divmod(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    divmod(h, e, c, false)
}
fn proxy_rdivmod(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    divmod(h, e, c, true)
}

#[cfg(test)]
mod callback_tests {
    use super::*;
    fn notify(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
        let env = env.unwrap();
        let tag = heap.get_attr(env, "tag")?.unwrap();
        let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
        let p = call.varargs[0].object().unwrap();
        assert!(if heap.kind(p)? == ObjectKind::WeakReference {
            heap.weak_reference_info(p)?.cleared
        } else {
            heap.weak_proxy_info(p)?.reference.cleared
        });
        heap.collect()?;
        heap.list_append(log, tag)?;
        Ok(Value::None)
    }
    fn callback(heap: &Heap, log: ObjectHandle, tag: &str) -> ObjectHandle {
        let env = heap.module("callback").unwrap();
        heap.set_attr(env, "log", Value::Object(log)).unwrap();
        heap.set_attr(env, "tag", Value::from(tag)).unwrap();
        heap.builtin_function(NativeFunction {
            code: notify,
            environment: Some(env),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap()
    }
    #[test]
    fn mixed_proxy_ref_callback_queue_is_weak_ordered_and_reentrantly_rooted() {
        let heap = Heap::new();
        let target = heap.module("target").unwrap();
        let strong = heap.root(Value::Object(target)).unwrap();
        let log = heap.list(vec![]).unwrap();
        let _log = heap.root(Value::Object(log)).unwrap();
        let ref_cb = heap
            .weak_reference_native_callback(target, callback(&heap, log, "ref"))
            .unwrap();
        let proxy_cb = heap
            .weak_proxy_native_callback(target, callback(&heap, log, "proxy"))
            .unwrap();
        let proxy = heap.weak_proxy(target).unwrap();
        let reference = heap.weak_reference(target).unwrap();
        assert_eq!(
            heap.weak_references_for(&Value::Object(target)).unwrap(),
            vec![
                reference.get().unwrap(),
                proxy.get().unwrap(),
                proxy_cb.get().unwrap(),
                ref_cb.get().unwrap()
            ]
        );
        drop(strong);
        heap.collect().unwrap();
        assert_eq!(
            heap.list_items(log).unwrap(),
            vec![Value::from("proxy"), Value::from("ref")]
        );
        heap.collect().unwrap();
        assert_eq!(heap.list_items(log).unwrap().len(), 2);
        assert!(heap
            .weak_proxy_info(proxy_cb.get().unwrap().object().unwrap())
            .unwrap()
            .reference
            .callback
            .is_none());
    }
}
