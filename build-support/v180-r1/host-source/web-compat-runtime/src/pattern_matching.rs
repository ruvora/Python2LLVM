//! Class-pattern extraction; pattern branches remain statically compiled code.
use crate::*;
use num_traits::{Signed, ToPrimitive};

pub struct ClassPatternValues(Vec<RootGuard>);
impl ClassPatternValues {
    pub fn value(&self, index: usize) -> RuntimeResult<Value> {
        self.0[index].get()
    }
}

pub fn match_class_values(
    heap: &Heap,
    subject: Value,
    class: Value,
    positional: usize,
    keywords: &[&str],
) -> RuntimeResult<Option<ClassPatternValues>> {
    let mut roots = vec![heap.root(subject.clone())?, heap.root(class.clone())?];
    let Some(handle) = class
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
    else {
        return Err(RuntimeError::TypeError(
            "called match pattern must be a class".into(),
        ));
    };
    let mut facade = heap.clone();
    if heap.type_of(&subject)? != handle
        && !truthy(
            heap,
            &crate::builtins::builtin_isinstance(
                &mut facade,
                None,
                BoundCall {
                    varargs: vec![subject.clone(), class.clone()],
                    ..Default::default()
                },
            )?,
        )?
    {
        return Ok(None);
    }
    let name = heap.type_metadata(handle)?.name;
    let mut names = Vec::new();
    let mut values = Vec::new();
    if positional != 0 {
        let match_args = heap.optional_type_attribute(class, "__match_args__")?;
        if let Some(value) = &match_args {
            roots.push(heap.root(value.clone())?);
        }
        let match_self = match_args.is_none()
            && heap.type_mro(handle)?.into_iter().any(|base| {
                matches!(
                    heap.cached_builtin_kind(base),
                    Ok(Some(
                        BuiltinType::Bool
                            | BuiltinType::Bytes
                            | BuiltinType::Dict
                            | BuiltinType::Float
                            | BuiltinType::FrozenSet
                            | BuiltinType::Int
                            | BuiltinType::List
                            | BuiltinType::Set
                            | BuiltinType::Str
                            | BuiltinType::Tuple
                    ))
                )
            });
        let items = match match_args {
            Some(value) => {
                let Some(tuple) = value
                    .object()
                    .filter(|h| heap.kind(*h) == Ok(ObjectKind::Tuple))
                else {
                    return Err(RuntimeError::TypeError(format!(
                        "{name}.__match_args__ must be a tuple (got {})",
                        heap.type_metadata(heap.type_of(&value)?)?.name
                    )));
                };
                heap.tuple_items(tuple)?
            }
            None => vec![],
        };
        let count = if match_self { 1 } else { items.len() };
        if positional > count {
            return Err(RuntimeError::TypeError(format!(
                "{name}() accepts {count} positional sub-pattern{} ({positional} given)",
                if count == 1 { "" } else { "s" }
            )));
        }
        if match_self {
            values.push(heap.root(subject.clone())?);
        } else {
            for item in items.into_iter().take(positional) {
                names.push(item);
            }
        }
    }
    names.extend(keywords.iter().map(|name| Value::from(*name)));
    let mut seen = std::collections::HashSet::new();
    for attribute in names {
        let Value::Unicode(attribute) = attribute else {
            return Err(RuntimeError::TypeError(format!(
                "__match_args__ elements must be strings (got {})",
                heap.type_metadata(heap.type_of(&attribute)?)?.name
            )));
        };
        if !seen.insert(attribute.to_string()) {
            return Err(RuntimeError::TypeError(format!(
                "{name}() got multiple sub-patterns for attribute {}",
                crate::ops::unicode_repr(&attribute)
            )));
        }
        match facade.get_attribute(subject.clone(), &attribute) {
            Ok(value) => values.push(value),
            Err(error) if heap.error_matches(&error, BuiltinType::AttributeError)? => {
                if let RuntimeError::Raised(handle) = error {
                    heap.clear_exception(handle)?;
                }
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(Some(ClassPatternValues(values)))
}

fn pattern_index(heap: &Heap, value: Value) -> RuntimeResult<num_bigint::BigInt> {
    match &value {
        Value::Int(integer) => return Ok(integer.clone()),
        Value::Bool(boolean) => return Ok(i64::from(*boolean).into()),
        _ => {}
    }
    if let Some(index) = invoke_special(heap, &value, "__index__", &[])? {
        return match index.get()? {
            Value::Int(integer) => Ok(integer),
            Value::Bool(boolean) => Ok(i64::from(boolean).into()),
            _ => Err(RuntimeError::TypeError("__index__ returned non-int".into())),
        };
    }
    Err(RuntimeError::TypeError(format!(
        "'{}' object cannot be interpreted as an integer",
        heap.type_metadata(heap.type_of(&value)?)?.name
    )))
}

fn pattern_length(heap: &Heap, subject: &Value) -> RuntimeResult<usize> {
    let customized = match subject
        .object()
        .map(|handle| heap.kind(handle))
        .transpose()?
    {
        Some(ObjectKind::Dict) => heap
            .dictionary_native_class(subject.object().unwrap())?
            .is_some(),
        Some(
            ObjectKind::List
            | ObjectKind::Tuple
            | ObjectKind::StatResult
            | ObjectKind::Range
            | ObjectKind::SysFlags
            | ObjectKind::TimeStruct
            | ObjectKind::MappingProxy,
        ) => false,
        _ => true,
    };
    if customized {
        if let Some(value) = invoke_special(heap, subject, "__len__", &[])? {
            let integer = pattern_index(heap, value.get()?)?;
            if integer.is_negative() {
                return Err(RuntimeError::ValueError(
                    "__len__() should return >= 0".into(),
                ));
            }
            return integer
                .to_usize()
                .filter(|value| *value <= isize::MAX as usize)
                .ok_or_else(|| {
                    RuntimeError::OverflowError(
                        "cannot fit 'int' into an index-sized integer".into(),
                    )
                });
        }
        if !matches!(subject.object(), Some(handle) if heap.kind(handle) == Ok(ObjectKind::Dict)) {
            return Err(RuntimeError::TypeError(format!(
                "object of type '{}' has no len()",
                heap.type_metadata(heap.type_of(subject)?)?.name
            )));
        }
    }
    length(heap, subject)
}

enum SequenceExtraction {
    Empty,
    Unpacked(UnpackedValues),
    Wildcard {
        subject: RootGuard,
        count: usize,
        star: usize,
    },
}
/// Extraction follows CPython's ordinary unpacking path, except `*_`, which
/// deliberately uses lazy indexed access and never drains an iterator.
pub struct SequencePatternValues(SequenceExtraction);
fn collection_flags(heap: &Heap, subject: &Value) -> RuntimeResult<u8> {
    // Builtin iterator layouts never carry collection flags. Pattern matching
    // does not require exposing their still-pending concrete Python type.
    if matches!(subject.object(), Some(handle) if heap.kind(handle) == Ok(ObjectKind::Iterator)) {
        return Ok(0);
    }
    heap.type_pattern_flags(heap.type_of(subject)?)
}
impl SequencePatternValues {
    pub fn value(&self, heap: &Heap, index: usize) -> RuntimeResult<Value> {
        match &self.0 {
            SequenceExtraction::Empty => {
                Err(RuntimeError::IndexError("empty sequence pattern".into()))
            }
            SequenceExtraction::Unpacked(values) => values.get(index as i64),
            SequenceExtraction::Wildcard {
                subject,
                count,
                star,
            } => {
                let subject = subject.get()?;
                let index = if index < *star {
                    index as i64
                } else {
                    pattern_length(heap, &subject)? as i64 - (count - index) as i64
                };
                get_item(heap, subject, Value::from(index))
            }
        }
    }
}
pub fn match_sequence_values(
    heap: &Heap,
    subject: Value,
    count: usize,
    star: Option<usize>,
    wildcard: bool,
    only_wildcards: bool,
) -> RuntimeResult<Option<SequencePatternValues>> {
    let root = heap.root(subject.clone())?;
    if collection_flags(heap, &subject)? & (1 << 5) == 0 {
        return Ok(None);
    }
    let required = count - usize::from(star.is_some());
    if required != 0 || star.is_none() {
        let length = pattern_length(heap, &subject)?;
        if if star.is_some() {
            length < required
        } else {
            length != required
        } {
            return Ok(None);
        }
    }
    let extracted = match star {
        _ if only_wildcards => SequenceExtraction::Empty,
        Some(star) if wildcard => SequenceExtraction::Wildcard {
            subject: root,
            count,
            star,
        },
        Some(star) => SequenceExtraction::Unpacked(unpack_extended(
            heap,
            subject,
            star as i64,
            (count - star - 1) as i64,
        )?),
        None if count == 0 => SequenceExtraction::Empty,
        None => SequenceExtraction::Unpacked(unpack_sequence(heap, subject, count as i64)?),
    };
    Ok(Some(SequencePatternValues(extracted)))
}

pub struct MappingPattern {
    subject: RootGuard,
}
pub struct MappingPatternValues {
    subject: RootGuard,
    keys: Vec<RootGuard>,
    values: Vec<RootGuard>,
}
pub fn match_mapping_start(
    heap: &Heap,
    subject: Value,
    count: usize,
) -> RuntimeResult<Option<MappingPattern>> {
    let subject = heap.root(subject)?;
    let value = subject.get()?;
    if collection_flags(heap, &value)? & (1 << 6) == 0 {
        return Ok(None);
    }
    if count != 0 && pattern_length(heap, &value)? < count {
        return Ok(None);
    }
    Ok(Some(MappingPattern { subject }))
}
impl MappingPattern {
    pub fn extract(
        &self,
        heap: &Heap,
        keys: Vec<Value>,
    ) -> RuntimeResult<Option<MappingPatternValues>> {
        let subject = self.subject.get()?;
        let subject_root = heap.root(subject.clone())?;
        let keys = keys
            .into_iter()
            .map(|key| heap.root(key))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let mut values = Vec::new();
        if !keys.is_empty() {
            let mut facade = heap.clone();
            let getter = facade.get_attribute(subject.clone(), "get")?;
            let sentinel = heap.instance(heap.builtin_type(BuiltinType::Object)?)?;
            let sentinel = heap.root(Value::Object(sentinel))?;
            let seen = heap.dict()?;
            let _seen = heap.root(Value::Object(seen))?;
            for key in &keys {
                let key = key.get()?;
                if let Some(handle) = key.object() {
                    let class = match heap.kind(handle)? {
                        ObjectKind::Instance | ObjectKind::Exception => {
                            Some(heap.instance_class(handle)?)
                        }
                        ObjectKind::Type => heap.metaclass(handle)?,
                        _ => None,
                    };
                    if let Some(class) = class {
                        if !heap.uses_object_identity_slots(class)? {
                            return Err(RuntimeError::Unsupported(
                                "custom mapping-pattern key hashing/equality is not implemented",
                            ));
                        }
                    }
                }
                if heap.dict_get(seen, &key)?.is_some() {
                    return Err(RuntimeError::ValueError(format!(
                        "mapping pattern checks duplicate key ({})",
                        crate::ops::representation(heap, &key)?
                    )));
                }
                heap.dict_set(seen, key.clone(), Value::Bool(true))?;
                let result =
                    crate::contexts::call_bound(heap, &getter, vec![key, sentinel.get()?])?;
                if result.get()? == sentinel.get()? {
                    return Ok(None);
                }
                values.push(result);
            }
        }
        Ok(Some(MappingPatternValues {
            subject: subject_root,
            keys,
            values,
        }))
    }
}
impl MappingPatternValues {
    pub fn value(&self, index: usize) -> RuntimeResult<Value> {
        self.values[index].get()
    }
    /// Copy only after every value subpattern succeeds. Callbacks in an earlier
    /// subpattern can therefore change the mapping before its rest is copied.
    pub fn rest(&self, heap: &Heap) -> RuntimeResult<RootGuard> {
        let dictionary = heap.dict()?;
        let root = heap.root(Value::Object(dictionary))?;
        heap.dictionary_merge_into(dictionary, self.subject.get()?)?;
        for key in &self.keys {
            let key = key.get()?;
            if heap.dict_remove(dictionary, &key)?.is_none() {
                let error = heap.builtin_exception(BuiltinType::KeyError, vec![key], None)?;
                return Err(heap.raise(error)?);
            }
        }
        Ok(root)
    }
}
