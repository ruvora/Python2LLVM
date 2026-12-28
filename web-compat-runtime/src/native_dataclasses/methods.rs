//! Native bodies for the finite method forms emitted by CPython 3.14.8
//! Lib/dataclasses.py. Field discovery, selection flags, decoration and method
//! installation remain the original builder's work; no generated text is run.
//!
//! Captures are a traced tuple: (field_names, exec_global_module, frozen_owner,
//! frozen_error, frozen_field_set). The last three are None for ordinary bodies.
//! Callback-bearing field-selection flags are deliberately not re-evaluated:
//! they need a snapshot from the earlier original builder selection instead.
use super::{Factory, FieldKind};
use crate::*;

fn signature(names: &[&str]) -> Signature {
    Signature {
        parameters: names
            .iter()
            .map(|name| Parameter::required(name, ParameterKind::PositionalOrKeyword))
            .collect(),
        ..Default::default()
    }
}

fn argument(call: &BoundCall, name: &str) -> RuntimeResult<Value> {
    call.get(name).cloned().ok_or(RuntimeError::Unsupported(
        "generated dataclass method is missing a bound parameter",
    ))
}

fn selection_flag(value: Value) -> RuntimeResult<bool> {
    match value {
        Value::Bool(value) => Ok(value),
        _ => Err(RuntimeError::Unsupported(
            "dataclass callback-bearing/non-bool field flags require original selection snapshots",
        )),
    }
}

fn selected_names(
    heap: &mut Heap,
    factory: &Factory<'_>,
    method: &str,
) -> RuntimeResult<Vec<Value>> {
    let mut names = Vec::new();
    for field in &factory.fields {
        if field.kind != FieldKind::Real {
            continue;
        }
        let selected = match method {
            "__setattr__" | "__delattr__" => true,
            "__repr__" => selection_flag(heap.get_attribute(field.value.clone(), "repr")?.get()?)?,
            "__hash__" => {
                let hash = heap.get_attribute(field.value.clone(), "hash")?;
                match hash.get()? {
                    Value::None => {
                        selection_flag(heap.get_attribute(field.value.clone(), "compare")?.get()?)?
                    }
                    value => selection_flag(value)?,
                }
            }
            _ => selection_flag(heap.get_attribute(field.value.clone(), "compare")?.get()?)?,
        };
        if selected {
            names.push(Value::from(field.name.clone()));
        }
    }
    Ok(names)
}

pub(super) fn build(heap: &mut Heap, factory: &Factory<'_>, name: &str) -> RuntimeResult<Value> {
    let (code, parameters): (NativeCode, &[&str]) = match name {
        "__repr__" => (repr, &["self"]),
        "__eq__" => (equal, &["self", "other"]),
        "__hash__" => (hash, &["self"]),
        "__lt__" => (less, &["self", "other"]),
        "__le__" => (less_equal, &["self", "other"]),
        "__gt__" => (greater, &["self", "other"]),
        "__ge__" => (greater_equal, &["self", "other"]),
        "__setattr__" => (frozen_set, &["self", "name", "value"]),
        "__delattr__" => (frozen_del, &["self", "name"]),
        _ => {
            return Err(RuntimeError::Unsupported(
                "this generated dataclass method form is not implemented",
            ));
        }
    };
    let names = selected_names(heap, factory, name)?;
    let names_tuple = heap.tuple(names.clone())?;
    let _names = heap.root(Value::Object(names_tuple))?;
    let frozen = matches!(name, "__setattr__" | "__delattr__");
    let owner = if frozen {
        factory
            .locals
            .get("__class__")
            .cloned()
            .ok_or(RuntimeError::Unsupported(
                "frozen dataclass builder omitted its actual class capture",
            ))?
    } else {
        Value::None
    };
    let error = if frozen {
        factory
            .locals
            .get("FrozenInstanceError")
            .cloned()
            .ok_or(RuntimeError::Unsupported(
                "frozen dataclass builder omitted FrozenInstanceError",
            ))?
    } else {
        Value::None
    };
    let _owner = heap.root(owner.clone())?;
    let _error = heap.root(error.clone())?;
    let members = if frozen && !names.is_empty() {
        Value::Object(heap.frozenset_from_values(names)?)
    } else {
        Value::None
    };
    let _members = heap.root(members.clone())?;
    // A decorator expression is evaluated before its function object exists.
    let decorator = if name == "__repr__" {
        let decorator_factory = factory
            .locals
            .get("__dataclasses_recursive_repr")
            .cloned()
            .ok_or(RuntimeError::Unsupported(
                "dataclass repr requires the actual recursive_repr decorator",
            ))?;
        Some(heap.call_value(decorator_factory, CallArgs::default())?)
    } else {
        None
    };
    let function = factory.function(
        heap,
        name,
        code,
        signature(parameters),
        vec![
            Value::Object(names_tuple),
            Value::Object(factory.global_namespace),
            owner,
            error,
            members,
        ],
    )?;
    if let Some(decorator) = decorator {
        let mut arguments = CallArgs::default();
        arguments.positional(function.get()?);
        return heap.call_value(decorator.get()?, arguments)?.get();
    }
    function.get()
}

struct Captures {
    names: Vec<String>,
    globals: ObjectHandle,
    owner: Value,
    error: Value,
    members: Value,
    _root: RootGuard,
}
fn captures(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Captures> {
    let env = env.ok_or(RuntimeError::Unsupported(
        "generated dataclass method requires its captures",
    ))?;
    let root = heap.root(Value::Object(env))?;
    let values = heap.tuple_items(env)?;
    let [names, globals, owner, error, members] = values.as_slice() else {
        return Err(RuntimeError::Unsupported(
            "invalid generated dataclass capture layout",
        ));
    };
    let names = heap
        .tuple_items(
            names
                .object()
                .ok_or(RuntimeError::Unsupported("invalid dataclass field names"))?,
        )?
        .into_iter()
        .map(|name| match name {
            Value::Unicode(name) => Ok(name.to_string()),
            _ => Err(RuntimeError::Unsupported(
                "generated dataclass field name must be exact text",
            )),
        })
        .collect::<RuntimeResult<Vec<_>>>()?;
    Ok(Captures {
        names,
        globals: globals
            .object()
            .ok_or(RuntimeError::Unsupported("missing dataclass exec globals"))?,
        owner: owner.clone(),
        error: error.clone(),
        members: members.clone(),
        _root: root,
    })
}

fn same(heap: &Heap, left: Value, right: Value) -> RuntimeResult<bool> {
    truthy(heap, &compare_values(heap, left, right, Comparison::Is)?)
}

fn same_class(heap: &mut Heap, this: &Value, other: &Value) -> RuntimeResult<bool> {
    // This order is observable through user __getattribute__ hooks.
    let other_class = heap.get_attribute(other.clone(), "__class__")?;
    let this_class = heap.get_attribute(this.clone(), "__class__")?;
    same(heap, other_class.get()?, this_class.get()?)
}

fn field_tuple(heap: &mut Heap, this: &Value, names: &[String]) -> RuntimeResult<RootGuard> {
    let mut fields = Vec::with_capacity(names.len());
    let mut roots = Vec::with_capacity(names.len());
    for name in names {
        let field = heap.get_attribute(this.clone(), name)?;
        fields.push(field.get()?);
        roots.push(field);
    }
    heap.root(Value::Object(heap.tuple(fields)?))
}

fn repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let captures = captures(heap, env)?;
    let this = argument(&call, "self")?;
    let class = heap.get_attribute(this.clone(), "__class__")?;
    let qualname = heap.get_attribute(class.get()?, "__qualname__")?;
    let mut output = format_value(heap, &qualname.get()?, "")?;
    output.push('(');
    for (index, name) in captures.names.iter().enumerate() {
        if index != 0 {
            output.push_str(", ");
        }
        output.push_str(name);
        output.push('=');
        let field = heap.get_attribute(this.clone(), name)?;
        let representation = heap.root(crate::formatting::representation_result(
            heap,
            &field.get()?,
        )?)?;
        output.push_str(&format_value(heap, &representation.get()?, "")?);
    }
    output.push(')');
    Ok(Value::from(output))
}

fn equal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let captures = captures(heap, env)?;
    let this = argument(&call, "self")?;
    let other = argument(&call, "other")?;
    if same(heap, this.clone(), other.clone())? {
        return Ok(Value::Bool(true));
    }
    if !same_class(heap, &this, &other)? {
        return heap.source_load_global(captures.globals, "NotImplemented");
    }
    let mut result = Value::Bool(true);
    for (index, name) in captures.names.iter().enumerate() {
        let left = heap.get_attribute(this.clone(), name)?;
        let right = heap.get_attribute(other.clone(), name)?;
        result = compare_values(heap, left.get()?, right.get()?, Comparison::Equal)?;
        let _result = heap.root(result.clone())?;
        // Python `and` returns its actual last operand and truth-tests only
        // earlier operands. It does not force every field result to bool.
        if index + 1 < captures.names.len() && !truthy(heap, &result)? {
            return Ok(result);
        }
    }
    Ok(result)
}

fn order(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    operation: Comparison,
) -> RuntimeResult<Value> {
    let captures = captures(heap, env)?;
    let this = argument(&call, "self")?;
    let other = argument(&call, "other")?;
    if !same_class(heap, &this, &other)? {
        return heap.source_load_global(captures.globals, "NotImplemented");
    }
    let left = field_tuple(heap, &this, &captures.names)?;
    let right = field_tuple(heap, &other, &captures.names)?;
    compare_values(heap, left.get()?, right.get()?, operation)
}
fn less(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    order(heap, env, call, Comparison::Less)
}
fn less_equal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    order(heap, env, call, Comparison::LessEqual)
}
fn greater(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    order(heap, env, call, Comparison::Greater)
}
fn greater_equal(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    order(heap, env, call, Comparison::GreaterEqual)
}

fn hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let captures = captures(heap, env)?;
    let this = argument(&call, "self")?;
    // LOAD_GLOBAL hash precedes tuple operand evaluation in the original body.
    let hash = heap.root(heap.source_load_global(captures.globals, "hash")?)?;
    let tuple = field_tuple(heap, &this, &captures.names)?;
    let mut arguments = CallArgs::default();
    arguments.positional(tuple.get()?);
    heap.call_value(hash.get()?, arguments)?.get()
}

fn frozen(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    deleting: bool,
) -> RuntimeResult<Value> {
    let captures = captures(heap, env)?;
    let this = argument(&call, "self")?;
    let name = argument(&call, "name")?;
    let type_fn = heap.root(heap.source_load_global(captures.globals, "type")?)?;
    let mut arguments = CallArgs::default();
    arguments.positional(this.clone());
    let actual_type = heap.call_value(type_fn.get()?, arguments)?;
    let forbidden = same(heap, actual_type.get()?, captures.owner.clone())?
        || (!matches!(captures.members, Value::None)
            && contains_value(heap, &captures.members, &name)?);
    if forbidden {
        let representation = heap.root(crate::formatting::representation_result(heap, &name)?)?;
        let name = format_value(heap, &representation.get()?, "")?;
        let message = if deleting {
            format!("cannot delete field {name}")
        } else {
            format!("cannot assign to field {name}")
        };
        let mut arguments = CallArgs::default();
        arguments.positional(Value::from(message));
        let exception = heap.call_value(captures.error.clone(), arguments)?;
        return Err(heap.raised_value(exception.get()?, None)?);
    }
    let super_fn = heap.root(heap.source_load_global(captures.globals, "super")?)?;
    let mut arguments = CallArgs::default();
    arguments.positional(captures.owner.clone());
    arguments.positional(this);
    let parent = heap.call_value(super_fn.get()?, arguments)?;
    let method = heap.get_attribute(
        parent.get()?,
        if deleting {
            "__delattr__"
        } else {
            "__setattr__"
        },
    )?;
    let mut arguments = CallArgs::default();
    arguments.positional(name);
    if !deleting {
        arguments.positional(argument(&call, "value")?);
    }
    heap.call_value(method.get()?, arguments)?;
    Ok(Value::None)
}
fn frozen_set(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    frozen(heap, env, call, false)
}
fn frozen_del(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    frozen(heap, env, call, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ordinary(heap: &Heap, code: NativeCode, env: ObjectHandle) -> RootGuard {
        let function = heap
            .function(NativeFunction {
                code,
                environment: Some(env),
                metadata: FunctionMetadata {
                    signature: Signature {
                        varargs: Some("args".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        heap.root(Value::Object(function)).unwrap()
    }
    fn class(
        heap: &mut Heap,
        name: &str,
        methods: &[(&str, Value)],
        bases: Vec<ObjectHandle>,
    ) -> RootGuard {
        let namespace = heap.dict().unwrap();
        let _namespace = heap.root(Value::Object(namespace)).unwrap();
        for (name, value) in methods {
            heap.dict_set(namespace, Value::from(*name), value.clone())
                .unwrap();
        }
        heap.type_new(name.into(), "test".into(), bases, namespace, None, vec![])
            .unwrap()
    }
    fn state(heap: &Heap) -> RootGuard {
        let state = heap.module("dataclass_method_test").unwrap();
        let state = heap.root(Value::Object(state)).unwrap();
        let trace = heap.list(vec![]).unwrap();
        heap.set_attr(
            state.get().unwrap().object().unwrap(),
            "trace",
            Value::Object(trace),
        )
        .unwrap();
        state
    }
    fn log(heap: &Heap, state: ObjectHandle, message: String) -> RuntimeResult<()> {
        let trace = heap.get_attr(state, "trace")?.unwrap().object().unwrap();
        heap.list_append(trace, Value::from(message))?;
        heap.collect()?;
        Ok(())
    }
    fn trace(heap: &Heap, state: ObjectHandle) -> Vec<String> {
        let trace = heap
            .get_attr(state, "trace")
            .unwrap()
            .unwrap()
            .object()
            .unwrap();
        heap.list_items(trace)
            .unwrap()
            .into_iter()
            .map(|value| {
                let Value::Unicode(value) = value else {
                    panic!("trace text")
                };
                value.to_string()
            })
            .collect()
    }
    fn clear(heap: &Heap, state: ObjectHandle) {
        heap.set_attr(state, "trace", Value::Object(heap.list(vec![]).unwrap()))
            .unwrap();
    }
    fn get(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
        let this = call.varargs[0].clone();
        let Value::Unicode(name) = &call.varargs[1] else {
            panic!("attribute name")
        };
        let tag = heap.get_attr(this.object().unwrap(), "tag")?.unwrap();
        let Value::Unicode(tag) = tag else {
            panic!("instance tag")
        };
        log(heap, env.unwrap(), format!("{tag}.{name}"))?;
        if name.as_ref() == "a"
            && heap.get_attr(env.unwrap(), "replace_hash")? == Some(Value::Bool(true))
        {
            heap.set_attr(env.unwrap(), "hash", Value::None)?;
        }
        heap.object_getattribute(this, name)?.get()
    }
    fn compared(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        log(heap, env.unwrap(), "compare".into())?;
        Ok(Value::from("last-result"))
    }
    fn old_hash(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        assert_eq!(
            heap.tuple_items(call.varargs[0].object().unwrap())?,
            vec![Value::from(1), Value::from(2)]
        );
        log(heap, env.unwrap(), "old-hash".into())?;
        Ok(Value::from(17))
    }
    fn mutate_repr(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        _: BoundCall,
    ) -> RuntimeResult<Value> {
        let state = env.unwrap();
        let record = heap.get_attr(state, "record")?.unwrap().object().unwrap();
        heap.set_attr(record, "b", Value::from("updated"))?;
        log(heap, state, "repr-element".into())?;
        Ok(Value::from("mutator"))
    }
    fn captures_for(
        heap: &Heap,
        state: ObjectHandle,
        names: &[&str],
        owner: Value,
        error: Value,
    ) -> RootGuard {
        let members = if !matches!(owner, Value::None) && !names.is_empty() {
            Value::Object(
                heap.frozenset_from_values(names.iter().map(|name| Value::from(*name)).collect())
                    .unwrap(),
            )
        } else {
            Value::None
        };
        let _members = heap.root(members.clone()).unwrap();
        let names = heap
            .tuple(names.iter().map(|name| Value::from(*name)).collect())
            .unwrap();
        let _names = heap.root(Value::Object(names)).unwrap();
        let captures = heap
            .tuple(vec![
                Value::Object(names),
                Value::Object(state),
                owner,
                error,
                members,
            ])
            .unwrap();
        heap.root(Value::Object(captures)).unwrap()
    }
    fn bound(rows: &[(&str, Value)]) -> BoundCall {
        BoundCall {
            parameters: rows
                .iter()
                .map(|(name, value)| ((*name).into(), value.clone()))
                .collect(),
            ..Default::default()
        }
    }
    fn instance(heap: &Heap, class: ObjectHandle, tag: &str, a: Value, b: Value) -> RootGuard {
        let instance = heap.instance(class).unwrap();
        let instance = heap.root(Value::Object(instance)).unwrap();
        let handle = instance.get().unwrap().object().unwrap();
        for (name, value) in [("tag", Value::from(tag)), ("a", a), ("b", b)] {
            heap.set_attr(handle, name, value).unwrap();
        }
        instance
    }

    #[test]
    fn dataclass_eq_preserves_short_circuit_final_result_and_gc_lookup_order() {
        let mut heap = Heap::new();
        let state = state(&heap);
        let state_handle = state.get().unwrap().object().unwrap();
        let get = ordinary(&heap, get, state_handle);
        let eq = ordinary(&heap, compared, state_handle);
        let owner = class(
            &mut heap,
            "Record",
            &[("__getattribute__", get.get().unwrap())],
            vec![],
        );
        let element = class(
            &mut heap,
            "Element",
            &[("__eq__", eq.get().unwrap())],
            vec![],
        );
        let left_element = heap
            .instance(element.get().unwrap().object().unwrap())
            .unwrap();
        let _left_element = heap.root(Value::Object(left_element)).unwrap();
        let right_element = heap
            .instance(element.get().unwrap().object().unwrap())
            .unwrap();
        let _right_element = heap.root(Value::Object(right_element)).unwrap();
        let left = instance(
            &heap,
            owner.get().unwrap().object().unwrap(),
            "L",
            Value::from(1),
            Value::Object(left_element),
        );
        let right = instance(
            &heap,
            owner.get().unwrap().object().unwrap(),
            "R",
            Value::from(1),
            Value::Object(right_element),
        );
        let env = captures_for(&heap, state_handle, &["a", "b"], Value::None, Value::None);
        let call = bound(&[
            ("self", left.get().unwrap()),
            ("other", right.get().unwrap()),
        ]);
        assert_eq!(
            equal(&mut heap, env.get().unwrap().object(), call).unwrap(),
            Value::from("last-result")
        );
        assert_eq!(
            trace(&heap, state_handle),
            [
                "R.__class__",
                "L.__class__",
                "L.a",
                "R.a",
                "L.b",
                "R.b",
                "compare"
            ]
        );
        clear(&heap, state_handle);
        heap.set_attr(right.get().unwrap().object().unwrap(), "a", Value::from(0))
            .unwrap();
        let call = bound(&[
            ("self", left.get().unwrap()),
            ("other", right.get().unwrap()),
        ]);
        assert_eq!(
            equal(&mut heap, env.get().unwrap().object(), call).unwrap(),
            Value::Bool(false)
        );
        assert_eq!(
            trace(&heap, state_handle),
            ["R.__class__", "L.__class__", "L.a", "R.a"]
        );
        clear(&heap, state_handle);
        let call = bound(&[
            ("self", left.get().unwrap()),
            ("other", left.get().unwrap()),
        ]);
        assert_eq!(
            equal(&mut heap, env.get().unwrap().object(), call).unwrap(),
            Value::Bool(true)
        );
        assert!(trace(&heap, state_handle).is_empty());
    }

    #[test]
    fn dataclass_order_snapshots_left_then_right_and_hash_roots_original_callee() {
        let mut heap = Heap::new();
        let state = state(&heap);
        let state_handle = state.get().unwrap().object().unwrap();
        let get = ordinary(&heap, get, state_handle);
        let owner = class(
            &mut heap,
            "Record",
            &[("__getattribute__", get.get().unwrap())],
            vec![],
        );
        let left = instance(
            &heap,
            owner.get().unwrap().object().unwrap(),
            "L",
            Value::from(1),
            Value::from(2),
        );
        let right = instance(
            &heap,
            owner.get().unwrap().object().unwrap(),
            "R",
            Value::from(1),
            Value::from(3),
        );
        let env = captures_for(&heap, state_handle, &["a", "b"], Value::None, Value::None);
        let call = bound(&[
            ("self", left.get().unwrap()),
            ("other", right.get().unwrap()),
        ]);
        assert_eq!(
            less(&mut heap, env.get().unwrap().object(), call).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            trace(&heap, state_handle),
            ["R.__class__", "L.__class__", "L.a", "L.b", "R.a", "R.b"]
        );
        clear(&heap, state_handle);
        let hash_fn = ordinary(&heap, old_hash, state_handle);
        heap.set_attr(state_handle, "hash", hash_fn.get().unwrap())
            .unwrap();
        drop(hash_fn);
        heap.set_attr(state_handle, "replace_hash", Value::Bool(true))
            .unwrap();
        let call = bound(&[("self", left.get().unwrap())]);
        assert_eq!(
            hash(&mut heap, env.get().unwrap().object(), call).unwrap(),
            Value::from(17)
        );
        assert_eq!(trace(&heap, state_handle), ["L.a", "L.b", "old-hash"]);
        assert_eq!(
            heap.get_attr(state_handle, "hash").unwrap(),
            Some(Value::None)
        );
    }

    #[test]
    fn dataclass_repr_formats_each_field_before_loading_the_next() {
        let mut heap = Heap::new();
        let state = state(&heap);
        let state_handle = state.get().unwrap().object().unwrap();
        let get = ordinary(&heap, get, state_handle);
        let repr_fn = ordinary(&heap, mutate_repr, state_handle);
        let owner = class(
            &mut heap,
            "Record",
            &[("__getattribute__", get.get().unwrap())],
            vec![],
        );
        let element = class(
            &mut heap,
            "Element",
            &[("__repr__", repr_fn.get().unwrap())],
            vec![],
        );
        let value = heap
            .instance(element.get().unwrap().object().unwrap())
            .unwrap();
        let _value = heap.root(Value::Object(value)).unwrap();
        let record = instance(
            &heap,
            owner.get().unwrap().object().unwrap(),
            "L",
            Value::Object(value),
            Value::from("old"),
        );
        heap.set_attr(state_handle, "record", record.get().unwrap())
            .unwrap();
        let env = captures_for(&heap, state_handle, &["a", "b"], Value::None, Value::None);
        let call = bound(&[("self", record.get().unwrap())]);
        assert_eq!(
            repr(&mut heap, env.get().unwrap().object(), call).unwrap(),
            Value::from("Record(a=mutator, b='updated')")
        );
        assert_eq!(
            trace(&heap, state_handle),
            ["L.__class__", "L.a", "repr-element", "L.b"]
        );
    }

    #[test]
    fn frozen_exact_owner_short_circuits_unhashable_name_and_subclass_uses_super() {
        let mut heap = Heap::new();
        let state = state(&heap);
        let state_handle = state.get().unwrap().object().unwrap();
        let owner = class(&mut heap, "Frozen", &[], vec![]);
        let owner_handle = owner.get().unwrap().object().unwrap();
        let subclass = class(&mut heap, "Child", &[], vec![owner_handle]);
        let error_base = heap.builtin_type(BuiltinType::AttributeError).unwrap();
        let error = class(&mut heap, "FrozenInstanceError", &[], vec![error_base]);
        let exact = instance(&heap, owner_handle, "E", Value::from(1), Value::from(2));
        let child = instance(
            &heap,
            subclass.get().unwrap().object().unwrap(),
            "C",
            Value::from(1),
            Value::from(2),
        );
        let env = captures_for(
            &heap,
            state_handle,
            &["a", "b"],
            owner.get().unwrap(),
            error.get().unwrap(),
        );
        let invalid_name = heap.list(vec![]).unwrap();
        let call = bound(&[
            ("self", exact.get().unwrap()),
            ("name", Value::Object(invalid_name)),
            ("value", Value::None),
        ]);
        let RuntimeError::Raised(raised) =
            frozen_set(&mut heap, env.get().unwrap().object(), call).unwrap_err()
        else {
            panic!("typed frozen error")
        };
        assert_eq!(
            heap.type_of(&Value::Object(raised)).unwrap(),
            error.get().unwrap().object().unwrap()
        );
        assert_eq!(
            heap.exception_info(raised).unwrap().arguments,
            vec![Value::from("cannot assign to field []")]
        );
        heap.clear_exception(raised).unwrap();
        let call = bound(&[
            ("self", child.get().unwrap()),
            ("name", Value::from("extra")),
            ("value", Value::from(9)),
        ]);
        assert_eq!(
            frozen_set(&mut heap, env.get().unwrap().object(), call).unwrap(),
            Value::None
        );
        assert_eq!(
            heap.get_attr(child.get().unwrap().object().unwrap(), "extra")
                .unwrap(),
            Some(Value::from(9))
        );
        let call = bound(&[
            ("self", child.get().unwrap()),
            ("name", Value::from("extra")),
        ]);
        assert_eq!(
            frozen_del(&mut heap, env.get().unwrap().object(), call).unwrap(),
            Value::None
        );
        assert_eq!(
            heap.get_attr(child.get().unwrap().object().unwrap(), "extra")
                .unwrap(),
            None
        );
    }
}
