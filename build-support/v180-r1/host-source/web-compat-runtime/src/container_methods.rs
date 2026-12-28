//! Canonical native method descriptors over the existing container objects.
use crate::{BuiltinType, Heap, ObjectHandle, ObjectKind, RootGuard, RuntimeResult, Value};
mod descriptors;
pub use descriptors::{MethodDescriptorInfo, MethodWrapperInfo};

mod basic;
mod bytes;
mod dictionary_union;
mod fromkeys;
impl Heap {
    pub(crate) fn initialize_container_type(
        &self,
        class: ObjectHandle,
        kind: BuiltinType,
    ) -> RuntimeResult<()> {
        if kind == BuiltinType::Bytes {
            bytes::initialize(self, class)?;
        }
        if kind == BuiltinType::List {
            let descriptor = self.method_descriptor(
                class,
                "append",
                Some(r#"Append object to the end of the list."#),
                basic::append,
            )?;
            self.set_attr(class, "append", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "extend",
                Some(r#"Extend list by appending elements from the iterable."#),
                basic::extend,
            )?;
            self.set_attr(class, "extend", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "insert",
                Some(r#"Insert object before index."#),
                basic::insert,
            )?;
            self.set_attr(class, "insert", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "pop",
                Some(
                    r#"Remove and return item at index (default last).

Raises IndexError if list is empty or index is out of range."#,
                ),
                basic::pop,
            )?;
            self.set_attr(class, "pop", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "remove",
                Some(
                    r#"Remove first occurrence of value.

Raises ValueError if the value is not present."#,
                ),
                basic::remove,
            )?;
            self.set_attr(class, "remove", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "clear",
                Some(r#"Remove all items from list."#),
                basic::clear,
            )?;
            self.set_attr(class, "clear", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "copy",
                Some(r#"Return a shallow copy of the list."#),
                basic::copy,
            )?;
            self.set_attr(class, "copy", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "reverse",
                Some(r#"Reverse *IN PLACE*."#),
                basic::reverse,
            )?;
            self.set_attr(class, "reverse", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "sort",
                Some("Sort the list in place, preserving the order of equal keys."),
                crate::sorting::list_sort,
            )?;
            self.set_attr(class, "sort", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "count",
                Some(r#"Return number of occurrences of value."#),
                basic::count,
            )?;
            self.set_attr(class, "count", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "index",
                Some(
                    r#"Return first index of value.

Raises ValueError if the value is not present."#,
                ),
                basic::index,
            )?;
            self.set_attr(class, "index", Value::Object(descriptor))?;
        }
        if kind == BuiltinType::Dict {
            dictionary_union::initialize(self, class)?;
            let descriptor = self.class_method_descriptor(
                class,
                "fromkeys",
                Some("Create a new dictionary with keys from iterable and values set to value."),
                fromkeys::fromkeys,
            )?;
            self.set_attr(class, "fromkeys", Value::Object(descriptor))?;
            for (name,code) in [("keys",crate::dictionary_views::dictionary_keys as crate::NativeCode),("values",crate::dictionary_views::dictionary_values),("items",crate::dictionary_views::dictionary_items)] {
                let descriptor=self.method_descriptor(class,name,None,code)?;
                self.set_attr(class,name,Value::Object(descriptor))?;
            }
            let descriptor = self.method_descriptor(
                class,
                "get",
                Some(r#"Return the value for key if key is in the dictionary, else default."#),
                basic::get,
            )?;
            self.set_attr(class, "get", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "setdefault",
                Some(
                    r#"Insert key with a value of default if key is not in the dictionary.

Return the value for key if key is in the dictionary, else default."#,
                ),
                basic::setdefault,
            )?;
            self.set_attr(class, "setdefault", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "pop",
                Some(
                    r#"D.pop(k[,d]) -> v, remove specified key and return the corresponding value.

If the key is not found, return the default if given; otherwise,
raise a KeyError."#,
                ),
                basic::pop,
            )?;
            self.set_attr(class, "pop", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "popitem",
                Some(
                    r#"Remove and return a (key, value) pair as a 2-tuple.

Pairs are returned in LIFO (last-in, first-out) order.
Raises KeyError if the dict is empty."#,
                ),
                basic::popitem,
            )?;
            self.set_attr(class, "popitem", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "clear",
                Some(r#"Remove all items from the dict."#),
                basic::clear,
            )?;
            self.set_attr(class, "clear", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "copy",
                Some(r#"Return a shallow copy of the dict."#),
                basic::copy,
            )?;
            self.set_attr(class, "copy", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "update",
                Some(
                    r#"D.update([E, ]**F) -> None.  Update D from mapping/iterable E and F.
If E is present and has a .keys() method, then does:  for k in E.keys(): D[k] = E[k]
If E is present and lacks a .keys() method, then does:  for k, v in E: D[k] = v
In either case, this is followed by: for k in F:  D[k] = F[k]"#,
                ),
                basic::update,
            )?;
            self.set_attr(class, "update", Value::Object(descriptor))?;
        }
        if kind == BuiltinType::Tuple {
            let descriptor = self.method_descriptor(
                class,
                "count",
                Some(r#"Return number of occurrences of value."#),
                basic::count,
            )?;
            self.set_attr(class, "count", Value::Object(descriptor))?;
            let descriptor = self.method_descriptor(
                class,
                "index",
                Some(
                    r#"Return first index of value.

Raises ValueError if the value is not present."#,
                ),
                basic::index,
            )?;
            self.set_attr(class, "index", Value::Object(descriptor))?;
        }
        Ok(())
    }
}
pub fn builtin_container_attribute(
    heap: &mut Heap,
    receiver: &Value,
    name: &str,
) -> RuntimeResult<Option<RootGuard>> {
    let kind = if matches!(receiver, Value::Bytes(_)) {
        BuiltinType::Bytes
    } else {
        let Some(handle) = receiver.object() else { return Ok(None) };
        match heap.kind(handle)? {
            ObjectKind::List => BuiltinType::List,
            ObjectKind::Dict => BuiltinType::Dict,
            ObjectKind::Tuple => BuiltinType::Tuple,
            _ => return Ok(None),
        }
    };
    let class = heap.builtin_type(kind)?;
    if name == "__class__" {
        return heap.root(Value::Object(class)).map(Some);
    }
    if let Some(descriptor) = heap.get_attr(class, name)? {
        if descriptor.object().is_some_and(|handle| {
            matches!(
                heap.kind(handle),
                Ok(ObjectKind::MethodDescriptor | ObjectKind::ClassMethodDescriptor)
            ) || (kind == BuiltinType::Bytes || (kind == BuiltinType::Dict && matches!(name, "__len__" | "__or__" | "__ror__" | "__ior__")))
                && heap.kind(handle) == Ok(ObjectKind::WrapperDescriptor)
        }) {
            return heap
                .descriptor_get(descriptor, Some(receiver.clone()), class)
                .map(Some);
        }
    }
    Ok(None)
}
