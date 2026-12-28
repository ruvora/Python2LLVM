//! Unicode translation through the actual native mapping protocol.
//!
//! CPython 3.14.8's observable ASCII cache/relookup and deletion lookahead
//! are retained; a user mapping is never replaced by a snapshot.
use super::*;
use crate::{NativeCode, get_item};

const MAKETRANS_DOC: &str = "Return a translation table usable for str.translate().\n\nIf there is only one argument, it must be a dictionary mapping\nUnicode ordinals (integers) or characters to Unicode ordinals,\nstrings or None.  Character keys will be then converted to ordinals.\nIf there are two arguments, they must be strings of equal length,\nand in the resulting dictionary, each character in x will be mapped\nto the character at the same position in y.  If there is a third\nargument, it must be a string, whose characters will be mapped to\nNone in the result.";
const TRANSLATE_DOC: &str = "Replace each character in the string using the given translation table.\n\n  table\n    Translation table, which must be a mapping of Unicode ordinals\n    to Unicode ordinals, strings, or None.\n\nThe table must implement lookup/indexing via __getitem__, for\ninstance a dictionary or list.  If this operation raises\nLookupError, the character is left untouched.  Characters mapped to\nNone are deleted.";

impl Heap {
    pub(crate) fn initialize_unicode_translation_type(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let function = self.builtin_function(NativeFunction {
            code: maketrans,
            environment: None,
            metadata: FunctionMetadata {
                name: "maketrans".into(),
                qualname: "str.maketrans".into(),
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        let _function = self.root(Value::Object(function))?;
        self.bind_builtin_receiver(function, Value::None)?;
        self.set_function_attribute(function, "__module__", Value::None)?;
        self.store_native_method_doc(function, Some(MAKETRANS_DOC.into()))?;
        let wrapper = self.static_method(function)?;
        self.set_attr(class, "maketrans", Value::Object(wrapper))?;
        let descriptor = self.method_descriptor(
            class,
            "translate",
            Some(TRANSLATE_DOC),
            translate as NativeCode,
        )?;
        self.set_attr(class, "translate", Value::Object(descriptor))
    }

    /// Native Unicode scalar translation. Mapping callbacks run outside heap
    /// borrows, with both the mapping and returned object rooted by call APIs.
    pub fn unicode_translate(&self, text: &str, table: Value) -> RuntimeResult<String> {
        let _table = self.root(table.clone())?;
        let chars = text.chars().collect::<Vec<_>>();
        let mut output = String::with_capacity(text.len());
        let mut position = 0;
        if text.is_ascii() {
            // None = not yet looked up; Some(None) = deletion.
            let mut cache: [Option<Option<char>>; 128] = [None; 128];
            while position < chars.len() {
                let character = chars[position];
                let mapped = match cache[character as usize] {
                    Some(mapped) => mapped,
                    None => {
                        let mapped = match lookup(self, &table, character)? {
                            Replacement::Delete => None,
                            Replacement::Character(value) if value.is_ascii() => Some(value),
                            Replacement::String(value) if value.len() == 1 && value.is_ascii() => {
                                value.chars().next()
                            }
                            // CPython abandons its ASCII fast path here and
                            // looks up this same input character again.
                            _ => break,
                        };
                        cache[character as usize] = Some(mapped);
                        mapped
                    }
                };
                if let Some(mapped) = mapped {
                    output.push(mapped);
                }
                position += 1;
            }
        }
        while position < chars.len() {
            match lookup(self, &table, chars[position])? {
                Replacement::Character(value) => output.push(value),
                Replacement::String(value) => output.push_str(&value),
                Replacement::Delete => {
                    // A deletion run probes the first following non-deletion,
                    // then the ordinary loop looks up that position again.
                    position += 1;
                    while position < chars.len() {
                        if !matches!(lookup(self, &table, chars[position])?, Replacement::Delete) {
                            break;
                        }
                        position += 1;
                    }
                    continue;
                }
            }
            position += 1;
        }
        Ok(output)
    }
}

enum Replacement {
    Delete,
    Character(char),
    String(std::rc::Rc<str>),
}
fn lookup(heap: &Heap, table: &Value, character: char) -> RuntimeResult<Replacement> {
    let mapped = match get_item(heap, table.clone(), Value::from(character as i64)) {
        Ok(value) => value,
        Err(error) if heap.error_matches(&error, BuiltinType::LookupError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            return Ok(Replacement::Character(character));
        }
        Err(error) => return Err(error),
    };
    let _mapped = heap.root(mapped.clone())?;
    if matches!(mapped, Value::None) {
        return Ok(Replacement::Delete);
    }
    if let Some(integer) = heap.native_integer(&mapped)? {
        let ordinal = integer
            .to_u32()
            .filter(|ordinal| *ordinal <= 0x10ffff)
            .ok_or_else(|| {
                RuntimeError::ValueError("character mapping must be in range(0x110000)".into())
            })?;
        let character = char::from_u32(ordinal).ok_or(RuntimeError::Unsupported(
            "lone-surrogate Unicode translation output is not representable",
        ))?;
        return Ok(Replacement::Character(character));
    }
    if let Some(text) = heap.native_unicode(&mapped)? {
        return Ok(Replacement::String(text));
    }
    Err(RuntimeError::TypeError(
        "character mapping must return integer, None or str".into(),
    ))
}
fn translate(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "str.translate() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "str.translate() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    let receiver=heap.native_method_receiver(environment)?;
    let Some(text) = heap.native_unicode(&receiver)? else {
        return Err(RuntimeError::TypeError(
            "str.translate requires a string receiver".into(),
        ));
    };
    heap.unicode_translate(&text, call.varargs[0].clone())
        .map(Value::from)
}
fn argument_text(heap: &Heap, value: &Value, index: usize) -> RuntimeResult<std::rc::Rc<str>> {
    if let Some(text) = heap.native_unicode(value)? {
        return Ok(text);
    }
    Err(RuntimeError::TypeError(format!(
        "maketrans() argument {index} must be str, not {}",
        if matches!(value, Value::None) {
            "None".into()
        } else {
            heap.type_metadata(heap.type_of(value)?)?.name
        }
    )))
}
fn maketrans(
    heap: &mut Heap,
    _environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "str.maketrans() takes no keyword arguments".into(),
        ));
    }
    let args = &call.varargs;
    if args.is_empty() {
        return Err(RuntimeError::TypeError(
            "maketrans expected at least 1 argument, got 0".into(),
        ));
    }
    if args.len() > 3 {
        return Err(RuntimeError::TypeError(format!(
            "maketrans expected at most 3 arguments, got {}",
            args.len()
        )));
    }
    // Clinic validates y and z before entering the implementation.
    let second = args
        .get(1)
        .map(|value| argument_text(heap, value, 2))
        .transpose()?;
    let third = args
        .get(2)
        .map(|value| argument_text(heap, value, 3))
        .transpose()?;
    let dictionary = heap.dict()?;
    let dictionary_root = heap.root(Value::Object(dictionary))?;
    if let Some(second) = second {
        let Some(first) = heap.native_unicode(&args[0])? else {
            return Err(RuntimeError::TypeError(
                "first maketrans argument must be a string if there is a second argument".into(),
            ));
        };
        if first.chars().count() != second.chars().count() {
            return Err(RuntimeError::ValueError(
                "the first two maketrans arguments must have equal length".into(),
            ));
        }
        for (from, to) in first.chars().zip(second.chars()) {
            heap.dict_set(dictionary, Value::from(from as i64), Value::from(to as i64))?;
        }
        if let Some(third) = third {
            for character in third.chars() {
                heap.dict_set(dictionary, Value::from(character as i64), Value::None)?;
            }
        }
    } else {
        let source = args[0]
            .object()
            .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Dict));
        let exact_dictionary = match source {
            Some(source) => heap.dictionary_native_class(source)?.is_none(),
            None => false,
        };
        if !exact_dictionary {
            return Err(RuntimeError::TypeError(
                "if you give only one argument to maketrans it must be a dict".into(),
            ));
        }
        for (key, value) in heap.dict_items(source.unwrap())? {
            let key = if let Some(text) = heap.native_unicode(&key)? {
                let mut chars = text.chars();
                let first = chars.next();
                if first.is_none() || chars.next().is_some() {
                    return Err(RuntimeError::ValueError(
                        "string keys in translatetable must be of length 1".into(),
                    ));
                }
                Value::from(first.unwrap() as i64)
            } else if heap.native_integer(&key)?.is_some() {
                // Keep the original key object, including bool/int subtype.
                key
            } else {
                return Err(RuntimeError::TypeError(
                    "keys in translate table mustbe strings or integers".into(),
                ));
            };
            heap.dict_set(dictionary, key, value)?;
        }
    }
    dictionary_root.get()
}
pub(super) fn attribute(
    heap: &Heap,
    receiver: &Value,
    name: &str,
) -> RuntimeResult<Option<RootGuard>> {
    if name != "maketrans" && name != "translate" {
        return Ok(None);
    }
    let class = heap.builtin_type(BuiltinType::Str)?;
    let descriptor = heap
        .get_attr(class, name)?
        .ok_or_else(|| RuntimeError::RuntimeError(format!("str.{name} descriptor is missing")))?;
    let descriptor = descriptor.object().expect("canonical string descriptor");
    if name == "maketrans" {
        heap.root(heap.decorator_value(descriptor)?).map(Some)
    } else {
        heap.bind_method_descriptor(descriptor, receiver.clone())
            .map(Some)
    }
}
