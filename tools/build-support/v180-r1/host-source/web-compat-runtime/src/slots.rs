//! Physical slot layouts. Class attribute mutation never changes capabilities.
use crate::*;
mod identifiers;
pub(crate) fn valid_identifier(name: &str) -> bool {
    fn contains(ranges: &[(u32, u32)], c: char) -> bool {
        let c = c as u32;
        let i = ranges.partition_point(|(start, _)| *start <= c);
        i > 0 && c <= ranges[i - 1].1
    }
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| contains(identifiers::START, c))
        && chars.all(|c| contains(identifiers::CONTINUE, c))
}
fn mangle(class: &str, name: &str) -> String {
    let class = class.trim_start_matches('_');
    if name.starts_with("__") && !name.ends_with("__") && !class.is_empty() {
        format!("_{class}{name}")
    } else {
        name.into()
    }
}
impl Heap {
    pub(crate) fn configure_type_slots(
        &self,
        class: ObjectHandle,
        namespace: ObjectHandle,
    ) -> RuntimeResult<()> {
        let _roots = [
            self.root(Value::Object(class))?,
            self.root(Value::Object(namespace))?,
        ];
        if self.dict_get(namespace, &Value::from("__eq__"))?.is_some()
            && self.dict_get(namespace, &Value::from("__hash__"))?.is_none()
        {
            self.set_attr(class, "__hash__", Value::None)?;
        }
        let mut layout = crate::heap::slots::NativeSlotLayout {
            dictionary: false,
            weakrefs: false,
            entries: Vec::new(),
            solid_base: None,
        };
        let variable_integer=self.is_subclass(class,self.builtin_type(BuiltinType::Int)?)?;
        let variable_bytes = match self.cached_builtin_type(BuiltinType::Bytes)? {
            Some(bytes) => self.is_subclass(class, bytes)?,
            None => false,
        };
        for base in self.type_metadata(class)?.bases {
            let inherited = self.type_slot_layout(base)?;
            self.merge_slot_solid_base(&mut layout, inherited.solid_base)?;
            layout.dictionary |= inherited.dictionary;
            layout.weakrefs |= inherited.weakrefs;
            if inherited.entries.starts_with(&layout.entries) {
                layout.entries = inherited.entries;
            } else if !layout.entries.starts_with(&inherited.entries) {
                return Err(RuntimeError::TypeError(
                    "multiple bases have instance lay-out conflict".into(),
                ));
            }
        }
        let Some(slots) = self.dict_get(namespace, &Value::from("__slots__"))? else {
            layout.dictionary = true;
            layout.weakrefs = !variable_integer && !variable_bytes && !self.is_subclass(class,self.builtin_type(BuiltinType::Tuple)?)?;
            return self.store_type_slot_layout(class, layout);
        };
        let _slots = self.root(slots.clone())?;
        let names = if self.native_unicode(&slots)?.is_some() {
            vec![slots]
        } else {
            let iterator = get_iterator(self, slots.clone())?;
            let mut names = Vec::new();
            while let Some(value) = iterator_next(self, &iterator.get()?)? {
                names.push(value.get()?);
            }
            names
        };
        if variable_integer {
            if !names.is_empty(){return Err(RuntimeError::TypeError("nonempty __slots__ not supported for subtype of 'int'".into()));}
            layout.weakrefs=false;
            return self.store_type_slot_layout(class,layout);
        }
        if variable_bytes {
            if !names.is_empty() {
                return Err(RuntimeError::TypeError("nonempty __slots__ not supported for subtype of 'bytes'".into()));
            }
            layout.weakrefs = false;
            return self.store_type_slot_layout(class, layout);
        }
        if self.is_subclass(class,self.builtin_type(BuiltinType::Tuple)?)? {
            if !names.is_empty() {return Err(RuntimeError::TypeError("nonempty __slots__ not supported for subtype of 'tuple'".into()));}
            layout.weakrefs=false;
            return self.store_type_slot_layout(class,layout);
        }
        let mut ordinary = Vec::new();
        let class_name = self.type_metadata(class)?.name;
        for name in names {
            let Some(name_text) = self.native_unicode(&name)? else {
                return Err(RuntimeError::TypeError(format!(
                    "__slots__ items must be strings, not '{}'",
                    self.type_metadata(self.type_of(&name)?)?.name
                )));
            };
            let name=name_text;
            if !valid_identifier(&name) {
                return Err(RuntimeError::TypeError(
                    "__slots__ must be identifiers".into(),
                ));
            }
            match name.as_ref() {
                "__dict__" => {
                    if layout.dictionary {
                        return Err(RuntimeError::TypeError(
                            "__dict__ slot disallowed: we already got one".into(),
                        ));
                    }
                    layout.dictionary = true;
                }
                "__weakref__" => {
                    if layout.weakrefs {
                        return Err(RuntimeError::TypeError(
                            "__weakref__ slot disallowed: we already got one".into(),
                        ));
                    }
                    layout.weakrefs = true;
                }
                _ => {
                    let name = mangle(&class_name, &name);
                    if self
                        .dict_get(namespace, &Value::from(name.clone()))?
                        .is_some()
                    {
                        return Err(RuntimeError::ValueError(format!(
                            "'{name}' in __slots__ conflicts with class variable"
                        )));
                    }
                    ordinary.push(name);
                }
            }
        }
        if (!ordinary.is_empty() || !layout.entries.is_empty())
            && self.is_subclass(class, self.builtin_type(BuiltinType::Type)?)?
        {
            return Err(RuntimeError::TypeError(
                "nonempty __slots__ not supported for subtype of 'type'".into(),
            ));
        }

        if !ordinary.is_empty() {
            layout.solid_base = Some(class);
        }
        ordinary.sort();
        for name in ordinary {
            layout.entries.push((class, name));
        }
        self.store_type_slot_layout(class, layout)
    }
    pub(crate) fn install_type_slot_descriptors(
        &self,
        class: ObjectHandle,
        namespace: ObjectHandle,
    ) -> RuntimeResult<()> {
        let layout = self.type_slot_layout(class)?;
        for (index, (owner, name)) in layout.entries.iter().enumerate() {
            if *owner == class {
                let member = self.allocate_member_descriptor(
                    crate::member_descriptors::MemberDescriptorInfo {
                        owner: class,
                        name: name.clone(),
                        name_value: Value::from(name.clone()),
                        storage:crate::member_descriptors::MemberStorage::Slot(index),
                        qualname: None,
                    },
                )?;
                self.set_attr(class, name, Value::Object(member))?;
            }
        }
        let mut inherited_dict = false;
        let mut inherited_weak = false;
        for base in self.type_metadata(class)?.bases {
            let base = self.type_slot_layout(base)?;
            inherited_dict |= base.dictionary;
            inherited_weak |= base.weakrefs;
        }
        for (name, needed, getter, setter) in [
            (
                "__dict__",
                layout.dictionary && !inherited_dict,
                dictionary_get as NativeCode,
                Some(dictionary_set as NativeCode),
            ),
            (
                "__weakref__",
                layout.weakrefs && !inherited_weak,
                weakref_get as NativeCode,
                None,
            ),
        ] {
            if needed && self.dict_get(namespace, &Value::from(name))?.is_none() {
                let d = self.getset_descriptor(class, name, None, Some(getter), setter)?;
                self.set_attr(class, name, Value::Object(d))?;
            }
        }
        Ok(())
    }
}
fn actual_receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("slot access requires an instance".into()))
}
fn dictionary_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = actual_receiver(heap, env)?;
    let h = match heap.kind(receiver)? {
        ObjectKind::Instance | ObjectKind::Exception | ObjectKind::IntSubclass | ObjectKind::UnicodeSubclass => heap.instance_dictionary(receiver)?,
        ObjectKind::Dict => heap.dictionary_attribute_dictionary(receiver)?,
        ObjectKind::Tuple => heap.tuple_dictionary(receiver)?.ok_or(RuntimeError::AttributeMissing{object:receiver,name:"__dict__".into()})?,
        ObjectKind::List => heap.list_dictionary(receiver)?.ok_or(RuntimeError::AttributeMissing{object:receiver,name:"__dict__".into()})?,
        ObjectKind::Set | ObjectKind::FrozenSet => heap.set_instance_dictionary(receiver)?
            .ok_or(RuntimeError::AttributeMissing { object: receiver, name: "__dict__".into() })?,
        ObjectKind::GenericAlias => heap.generic_alias_dictionary(receiver)?.ok_or(RuntimeError::AttributeMissing{object:receiver,name:"__dict__".into()})?,
        ObjectKind::WeakReference => heap.weak_reference_dictionary(receiver)?.ok_or(RuntimeError::AttributeMissing{object:receiver,name:"__dict__".into()})?,
        ObjectKind::Property | ObjectKind::ClassMethod | ObjectKind::StaticMethod => heap
            .descriptor_layout_dictionary(receiver)?
            .ok_or_else(|| RuntimeError::AttributeMissing {
                object: receiver,
                name: "__dict__".into(),
            })?,
        _ => {
            return Err(RuntimeError::Unsupported(
                "dictionary getter for this native layout is not implemented",
            ))
        }
    };
    Ok(Value::Object(h))
}
fn dictionary_set(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = actual_receiver(heap, env)?;
    let dictionary = match call.varargs.first() {
        Some(value) => match value.object() {
            Some(h) if heap.kind(h)? == ObjectKind::Dict => h,
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "__dict__ must be set to a dictionary, not a '{}'",
                    heap.type_metadata(heap.type_of(value)?)?.name
                )))
            }
        },
        None => heap.dict()?,
    };
    heap.replace_slot_dictionary(receiver, dictionary)?;
    Ok(Value::None)
}
fn weakref_get(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let receiver=actual_receiver(heap,env)?;
    if !heap.type_has_weakrefs(heap.type_of(&Value::Object(receiver))?)? {
        let error=heap.builtin_exception(BuiltinType::AttributeError,vec![Value::from("This object has no __weakref__")],None)?;
        return Err(heap.raise(error)?);
    }
    heap.instance_weakref_attribute(receiver)
}
