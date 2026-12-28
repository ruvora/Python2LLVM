//! Native SRE-plan bridge. The original Python re compiler remains source AOT code.
mod engine;
pub(crate) mod iteration;
mod findall;
mod scan;
mod split;
mod unicode_data;
mod substitution;
use crate::*;
pub use engine::{MatchResult as RegexMatchResult, Mode as RegexMode, RegexPlan};
use num_traits::ToPrimitive;
use std::sync::Arc;

pub(crate) fn unicode_alphanumeric(character: char) -> bool {
    character != '_' && unicode_data::member(unicode_data::WORD, u32::from(character))
}

pub(crate) fn unicode_is_cased(character: char) -> bool {
    unicode_data::member(unicode_data::CASED, u32::from(character))
}

pub(crate) fn unicode_simple_lower(character: char) -> char {
    char::from_u32(unicode_data::map(unicode_data::LOWER, u32::from(character)))
        .expect("lowercase mapping is a Unicode scalar")
}

pub(crate) fn unicode_isupper(text: &str) -> bool {
    unicode_has_case(text, unicode_data::UPPERCASE)
}

pub(crate) fn unicode_islower(text: &str) -> bool {
    unicode_has_case(text, unicode_data::LOWERCASE)
}

pub(crate) fn unicode_is_digit(character: char) -> bool {
    unicode_data::member(unicode_data::DIGIT, u32::from(character))
}

fn unicode_has_case(text: &str, expected_case: &[(u32, u32)]) -> bool {
    let mut has_case = false;
    for character in text.chars().map(u32::from) {
        if unicode_data::member(expected_case, character) {
            has_case = true;
        } else if unicode_data::member(unicode_data::CASED, character) {
            return false;
        }
    }
    has_case
}

#[derive(Clone, Debug)]
pub struct NativeRegexPatternInfo {
    pub pattern: Value,
    pub flags: u32,
    pub groups: usize,
    pub groupindex: Option<ObjectHandle>,
    pub indexgroup: ObjectHandle,
    pub(crate) plan: Arc<RegexPlan>,
}
impl NativeRegexPatternInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        [self.pattern.clone(), Value::Object(self.indexgroup)]
            .into_iter()
            .chain(self.groupindex.map(Value::Object))
            .collect()
    }
}
#[derive(Clone, Debug)]
pub struct NativeRegexMatchInfo {
    pub pattern: ObjectHandle,
    pub string: Value,
    pub position: usize,
    pub endpos: usize,
    pub result: RegexMatchResult,
    pub(crate) regs_cache: Option<ObjectHandle>,
}
impl NativeRegexMatchInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        [Value::Object(self.pattern), self.string.clone()]
            .into_iter()
            .chain(self.regs_cache.map(Value::Object))
            .collect()
    }
}
fn engine_error(error: engine::Error) -> RuntimeError {
    match error {
        engine::Error::Malformed { .. } => RuntimeError::RuntimeError("invalid SRE code".into()),
        engine::Error::Unsupported { feature, .. } | engine::Error::ResourceLimit(feature) => {
            RuntimeError::Unsupported(feature)
        }
    }
}
fn typename(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}
fn integer(heap: &Heap, value: &Value) -> RuntimeResult<num_bigint::BigInt> {
    if let Some(n) = heap.native_integer(value)? {
        return Ok(n);
    }
    if let Some(result) = invoke_special(heap, value, "__index__", &[])? {
        return heap
            .native_integer(&result.get()?)?
            .ok_or_else(|| RuntimeError::TypeError("__index__ returned non-int".into()));
    }
    Err(RuntimeError::TypeError(format!(
        "'{}' object cannot be interpreted as an integer",
        typename(heap, value)?
    )))
}
fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected native regex receiver".into()))
}
fn arguments(
    call: &BoundCall,
    names: &[&str],
    required: usize,
    function: &str,
) -> RuntimeResult<Vec<Option<Value>>> {
    if call.varargs.len() > names.len() {
        return Err(RuntimeError::TypeError(format!(
            "{function}() takes at most {} {} ({} given)",
            names.len(),
            if names.len() == 1 {
                "argument"
            } else {
                "arguments"
            },
            call.varargs.len()
        )));
    }
    let mut values = vec![None; names.len()];
    for (slot, value) in values.iter_mut().zip(&call.varargs) {
        *slot = Some(value.clone());
    }
    for (name, value) in &call.varkw {
        let Some(i) = names.iter().position(|&n| n == name) else {
            return Err(RuntimeError::TypeError(format!(
                "{function}() got an unexpected keyword argument '{name}'"
            )));
        };
        if values[i].is_some() {
            return Err(RuntimeError::TypeError(format!(
                "argument for {function}() given by name ('{name}') and position ({})",
                i + 1
            )));
        }
        values[i] = Some(value.clone());
    }
    for (i, name) in names.iter().take(required).enumerate() {
        if values[i].is_none() {
            return Err(RuntimeError::TypeError(format!(
                "{function}() missing required argument '{name}' (pos {})",
                i + 1
            )));
        }
    }
    Ok(values)
}
fn no_keywords(call: &BoundCall, name: &str) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    Ok(())
}
fn units(heap: &Heap, value: &Value) -> RuntimeResult<Vec<u32>> {
    match value {
        Value::Unicode(s) => Ok(s.chars().map(u32::from).collect()),
        Value::Bytes(s) => Ok(s.iter().map(|&c| u32::from(c)).collect()),
        _ => Err(RuntimeError::TypeError(format!(
            "expected string or bytes-like object, got '{}'",
            typename(heap, value)?
        ))),
    }
}
fn slice(value: &Value, start: usize, end: usize) -> Value {
    match value {
        Value::Unicode(text) => {
            if start == 0 && end == text.chars().count() {
                return value.clone();
            }
            Value::from(
                text.chars()
                    .skip(start)
                    .take(end - start)
                    .collect::<String>(),
            )
        }
        Value::Bytes(bytes) => {
            if start == 0 && end == bytes.len() {
                return value.clone();
            }
            Value::Bytes(bytes[start..end].into())
        }
        _ => unreachable!("validated regex string"),
    }
}
impl Heap {
    pub fn regex_compile(
        &self,
        pattern: Value,
        flags: u32,
        code: &[u32],
        groups: usize,
        groupindex: ObjectHandle,
        indexgroup: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        let _roots = [
            self.root(pattern.clone())?,
            self.root(Value::Object(groupindex))?,
            self.root(Value::Object(indexgroup))?,
        ];
        if !matches!(pattern, Value::None | Value::Unicode(_) | Value::Bytes(_)) {
            return Err(RuntimeError::TypeError(format!(
                "expected string or bytes-like object, got '{}'",
                typename(self, &pattern)?
            )));
        }
        if self.kind(groupindex)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError("groupindex must be dict".into()));
        }
        if self.kind(indexgroup)? != ObjectKind::Tuple {
            return Err(RuntimeError::TypeError("indexgroup must be tuple".into()));
        }
        let plan = RegexPlan::compile(code, flags, groups).map_err(engine_error)?;
        let groupindex = if self.dict_items(groupindex)?.is_empty() {
            None
        } else {
            Some(groupindex)
        };
        self.allocate_regex_pattern(NativeRegexPatternInfo {
            pattern,
            flags,
            groups,
            groupindex,
            indexgroup,
            plan: Arc::new(plan),
        })
    }
    pub fn regex_execute(
        &self,
        pattern: ObjectHandle,
        string: Value,
        position: isize,
        endpos: isize,
        mode: RegexMode,
    ) -> RuntimeResult<RootGuard> {
        let _roots = [
            self.root(Value::Object(pattern))?,
            self.root(string.clone())?,
        ];
        let info = self.regex_pattern_info(pattern)?;
        let text = units(self, &string)?;
        if matches!(info.pattern, Value::Unicode(_)) && matches!(string, Value::Bytes(_)) {
            return Err(RuntimeError::TypeError(
                "cannot use a string pattern on a bytes-like object".into(),
            ));
        }
        if matches!(info.pattern, Value::Bytes(_)) && matches!(string, Value::Unicode(_)) {
            return Err(RuntimeError::TypeError(
                "cannot use a bytes pattern on a string-like object".into(),
            ));
        }
        let position = (position.max(0) as usize).min(text.len());
        let endpos = (endpos.max(0) as usize).min(text.len());
        match info
            .plan
            .execute(&text, position, endpos, mode)
            .map_err(engine_error)?
        {
            Some(result) => {
                let value = self.allocate_regex_match(NativeRegexMatchInfo {
                    pattern,
                    string,
                    position,
                    endpos,
                    result,
                    regs_cache: None,
                })?;
                self.root(Value::Object(value))
            }
            None => self.root(Value::None),
        }
    }
    pub fn regex_group(
        &self,
        handle: ObjectHandle,
        index: Value,
        default: Value,
    ) -> RuntimeResult<Value> {
        let _roots = [
            self.root(Value::Object(handle))?,
            self.root(index.clone())?,
            self.root(default.clone())?,
        ];
        let info = self.regex_match_info(handle)?;
        let pattern = self.regex_pattern_info(info.pattern)?;
        let i = self.regex_group_index(&pattern, &index)?;
        let span = if i == 0 {
            Some(info.result.span)
        } else {
            info.result.marks[i * 2 - 2].zip(info.result.marks[i * 2 - 1])
        };
        Ok(span
            .map(|(start, end)| slice(&info.string, start, end))
            .unwrap_or(default))
    }
    fn regex_group_index(
        &self,
        pattern: &NativeRegexPatternInfo,
        value: &Value,
    ) -> RuntimeResult<usize> {
        if let Value::Unicode(_) = value {
            if let Some(index) = pattern
                .groupindex
                .and_then(|d| self.dict_get(d, value).transpose())
                .transpose()?
            {
                if let Some(n) = self
                    .native_integer(&index)?
                    .and_then(|n| n.to_usize())
                    .filter(|n| *n <= pattern.groups)
                {
                    return Ok(n);
                }
            }
            return Err(RuntimeError::IndexError("no such group".into()));
        }
        if let Some(n) = self
            .native_integer(value)?
            .and_then(|n| n.to_usize())
            .filter(|n| *n <= pattern.groups)
        {
            return Ok(n);
        }
        // Group indices accept __index__, while arbitrary objects and floats
        // are IndexError rather than a generic sequence conversion TypeError.
        let indexed = if let Some(class) = self.special_class(value)? {
            self.lookup_type_attr(class, "__index__")?.is_some()
        } else {
            false
        };
        if indexed {
            return integer(self, value)?
                .to_usize()
                .filter(|n| *n <= pattern.groups)
                .ok_or_else(|| RuntimeError::IndexError("no such group".into()));
        }
        Err(RuntimeError::IndexError("no such group".into()))
    }
    pub(crate) fn initialize_regex_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let methods: &[(&str, NativeCode)] = match kind {
            BuiltinType::RegexPattern => &[
                ("match", pattern_match),
                ("search", pattern_search),
                ("fullmatch", pattern_fullmatch),
                ("findall", findall::pattern_findall),
                ("finditer", iteration::finditer),
                ("split", split::pattern_split),
                ("sub", substitution::sub),
                ("subn", substitution::subn),
                ("scanner", pending),
            ],
            BuiltinType::RegexMatch => &[
                ("group", group),
                ("groups", groups),
                ("groupdict", groupdict),
                ("start", start),
                ("end", end),
                ("span", span),
                ("__getitem__", group_item),
                ("expand", pending),
            ],
            _ => return Ok(()),
        };
        for &(name, code) in methods {
            let descriptor = self.method_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        let descriptor =
            self.class_method_descriptor(class, "__class_getitem__", None, class_getitem)?;
        self.set_attr(class, "__class_getitem__", Value::Object(descriptor))?;
        Ok(())
    }
    pub(crate) fn regex_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let class = self.type_of(&Value::Object(handle))?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        let value = if self.kind(handle)? == ObjectKind::RegexPattern {
            let info = self.regex_pattern_info(handle)?;
            match name {
                "pattern" => Some(info.pattern),
                "flags" => Some(Value::Int(info.flags.into())),
                "groups" => Some(Value::Int(info.groups.into())),
                "groupindex" => Some(Value::Object(if let Some(dictionary) = info.groupindex {
                    self.mapping_proxy(dictionary)?
                } else {
                    self.dict()?
                })),
                _ => None,
            }
        } else {
            let info = self.regex_match_info(handle)?;
            match name {
                "re" => Some(Value::Object(info.pattern)),
                "string" => Some(info.string),
                "pos" => Some(Value::Int(info.position.into())),
                "endpos" => Some(Value::Int(info.endpos.into())),
                "lastindex" => Some(
                    info.result
                        .lastindex
                        .map(|n| Value::Int(n.into()))
                        .unwrap_or(Value::None),
                ),
                "lastgroup" => {
                    let pattern = self.regex_pattern_info(info.pattern)?;
                    let indices = self.tuple_items(pattern.indexgroup)?;
                    Some(
                        info.result
                            .lastindex
                            .and_then(|n| indices.get(n).cloned())
                            .unwrap_or(Value::None),
                    )
                }
                "regs" => {
                    if let Some(cached) = info.regs_cache {
                        return self.root(Value::Object(cached));
                    }
                    let mut values = vec![Value::Object(self.tuple(vec![
                        Value::Int(info.result.span.0.into()),
                        Value::Int(info.result.span.1.into()),
                    ])?)];
                    for marks in info.result.marks.chunks_exact(2) {
                        values.push(Value::Object(
                            self.tuple(
                                marks
                                    .iter()
                                    .map(|p| {
                                        p.map(|n| Value::Int(n.into()))
                                            .unwrap_or(Value::from(-1i64))
                                    })
                                    .collect(),
                            )?,
                        ));
                    }
                    let tuple = self.tuple(values)?;
                    self.cache_regex_match_regs(handle, tuple)?;
                    Some(Value::Object(tuple))
                }
                _ => None,
            }
        };
        if let Some(value) = value {
            return self.root(value);
        }
        if let Some(value) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(value, Some(Value::Object(handle)), class);
        }
        let label = if self.kind(handle)? == ObjectKind::RegexPattern {
            "re.Pattern"
        } else {
            "re.Match"
        };
        let error = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(format!(
                "'{label}' object has no attribute '{name}'"
            ))],
            None,
        )?;
        self.exception_store_attribute_context(error, "name", Some(Value::from(name)))?;
        self.exception_store_attribute_context(error, "obj", Some(Value::Object(handle)))?;
        Err(self.raise(error)?)
    }
    pub(crate) fn readonly_regex_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        assigned: Option<Value>,
    ) -> RuntimeResult<()> {
        let pattern = self.kind(handle)? == ObjectKind::RegexPattern;
        if name == "__class__" {
            return Err(RuntimeError::TypeError(match assigned {
                None => "can't delete __class__ attribute".into(),
                Some(value)
                    if value
                        .object()
                        .is_none_or(|h| self.kind(h) != Ok(ObjectKind::Type)) =>
                {
                    format!(
                        "__class__ must be set to a class, not '{}' object",
                        typename(self, &value)?
                    )
                }
                Some(_) => {
                    "__class__ assignment only supported for mutable types or ModuleType subclasses"
                        .into()
                }
            }));
        }
        let known = if pattern {
            ["pattern", "flags", "groups", "groupindex"].contains(&name)
        } else {
            [
                "re",
                "string",
                "pos",
                "endpos",
                "lastindex",
                "lastgroup",
                "regs",
            ]
            .contains(&name)
        };
        let label = if pattern { "re.Pattern" } else { "re.Match" };
        let method = self
            .lookup_type_attr(self.type_of(&Value::Object(handle))?, name)?
            .is_some();
        let error = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(
                if (pattern && name == "groupindex")
                    || (!pattern && ["lastindex", "lastgroup", "regs"].contains(&name))
                {
                    format!("attribute '{name}' of '{label}' objects is not writable")
                } else if known {
                    "readonly attribute".into()
                } else if method {
                    format!("'{label}' object attribute '{name}' is read-only")
                } else {
                    format!(
                        "'{label}' object has no attribute '{name}'{}",
                        " and no __dict__ for setting new attributes"
                    )
                },
            )],
            None,
        )?;
        if !known && !method {
            self.exception_store_attribute_context(error, "name", Some(Value::from(name)))?;
            self.exception_store_attribute_context(error, "obj", Some(Value::Object(handle)))?;
        }
        Err(self.raise(error)?)
    }
    pub(crate) fn regex_representation(&self, handle: ObjectHandle) -> RuntimeResult<String> {
        if self.kind(handle)? == ObjectKind::RegexPattern {
            let info = self.regex_pattern_info(handle)?;
            let mut flags = info.flags;
            if matches!(info.pattern, Value::Unicode(_)) {
                flags &= !32;
            }
            let mut names = vec![];
            for (flag, name) in [
                (2, "IGNORECASE"),
                (4, "LOCALE"),
                (8, "MULTILINE"),
                (16, "DOTALL"),
                (32, "UNICODE"),
                (64, "VERBOSE"),
                (128, "DEBUG"),
                (256, "ASCII"),
            ] {
                if flags & flag != 0 {
                    names.push(format!("re.{name}"));
                    flags &= !flag;
                }
            }
            if flags != 0 {
                names.push(format!("0x{flags:x}"));
            }
            Ok(format!(
                "re.compile({}{})",
                crate::representation_value(self, &info.pattern)?,
                if names.is_empty() {
                    String::new()
                } else {
                    format!(", {}", names.join("|"))
                }
            ))
        } else {
            let info = self.regex_match_info(handle)?;
            let value = slice(&info.string, info.result.span.0, info.result.span.1);
            Ok(format!(
                "<re.Match object; span=({}, {}), match={}>",
                info.result.span.0,
                info.result.span.1,
                crate::representation_value(self, &value)?
            ))
        }
    }
}
fn pattern_call(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    name: &str,
    mode: RegexMode,
) -> RuntimeResult<Value> {
    let pattern = receiver(heap, env)?;
    let args = arguments(&call, &["string", "pos", "endpos"], 1, name)?;
    let (position, endpos) = search_bounds(heap, &args)?;
    heap.regex_execute(pattern, args[0].clone().unwrap(), position, endpos, mode)?
        .get()
}
fn search_bounds(heap: &Heap, arguments: &[Option<Value>]) -> RuntimeResult<(isize, isize)> {
    let bound = |value: Option<&Value>, default| match value {
        Some(value) => integer(heap, value)?.to_isize().ok_or_else(|| {
            RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
        }),
        None => Ok(default),
    };
    Ok((bound(arguments[1].as_ref(), 0)?, bound(arguments[2].as_ref(), isize::MAX)?))
}
fn pattern_match(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    pattern_call(h, e, c, "match", RegexMode::Match)
}
fn pattern_search(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    pattern_call(h, e, c, "search", RegexMode::Search)
}
fn pattern_fullmatch(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    pattern_call(h, e, c, "fullmatch", RegexMode::FullMatch)
}
fn group(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_keywords(&call, "group")?;
    let handle = receiver(heap, env)?;
    match call.varargs.as_slice() {
        [] => heap.regex_group(handle, Value::from(0i64), Value::None),
        [one] => heap.regex_group(handle, one.clone(), Value::None),
        many => {
            let mut values = vec![];
            for index in many {
                values.push(heap.regex_group(handle, index.clone(), Value::None)?);
            }
            Ok(Value::Object(heap.tuple(values)?))
        }
    }
}
fn group_item(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_keywords(&call, "__getitem__")?;
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(
            "expected one group argument".into(),
        ));
    }
    heap.regex_group(receiver(heap, env)?, call.varargs[0].clone(), Value::None)
}
fn groups(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let args = arguments(&call, &["default"], 0, "groups")?;
    let handle = receiver(heap, env)?;
    let n = heap
        .regex_pattern_info(heap.regex_match_info(handle)?.pattern)?
        .groups;
    let default = args[0].clone().unwrap_or(Value::None);
    let mut result = vec![];
    for i in 1..=n {
        result.push(heap.regex_group(handle, Value::Int(i.into()), default.clone())?);
    }
    Ok(Value::Object(heap.tuple(result)?))
}
fn groupdict(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let args = arguments(&call, &["default"], 0, "groupdict")?;
    let handle = receiver(heap, env)?;
    let pattern = heap.regex_pattern_info(heap.regex_match_info(handle)?.pattern)?;
    let default = args[0].clone().unwrap_or(Value::None);
    let output = heap.dict()?;
    let _root = heap.root(Value::Object(output))?;
    if let Some(names) = pattern.groupindex {
        for (name, index) in heap.dict_items(names)? {
            let value = heap.regex_group(handle, index, default.clone())?;
            heap.dict_set(output, name, value)?;
        }
    }
    Ok(Value::Object(output))
}
fn position(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    which: usize,
) -> RuntimeResult<Value> {
    let qualified = format!("Match.{}", ["start", "end", "span"][which]);
    no_keywords(&call, &qualified)?;
    let args = arguments(&call, &["group"], 0, ["start", "end", "span"][which])?;
    let handle = receiver(heap, env)?;
    let info = heap.regex_match_info(handle)?;
    let pattern = heap.regex_pattern_info(info.pattern)?;
    let i = heap.regex_group_index(&pattern, &args[0].clone().unwrap_or(Value::from(0i64)))?;
    let pair = if i == 0 {
        (Some(info.result.span.0), Some(info.result.span.1))
    } else {
        (info.result.marks[i * 2 - 2], info.result.marks[i * 2 - 1])
    };
    let values = [pair.0, pair.1].map(|p| {
        p.map(|n| Value::Int(n.into()))
            .unwrap_or(Value::from(-1i64))
    });
    Ok(if which < 2 {
        values[which].clone()
    } else {
        Value::Object(heap.tuple(values.to_vec())?)
    })
}
fn start(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    position(h, e, c, 0)
}
fn end(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    position(h, e, c, 1)
}
fn span(h: &mut Heap, e: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    position(h, e, c, 2)
}
fn class_getitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let class = receiver(heap, env)?;
    if call.varargs.len() != 1 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "__class_getitem__ takes one argument".into(),
        ));
    }
    Ok(Value::Object(heap.generic_alias(
        Value::Object(class),
        call.varargs[0].clone(),
        false,
    )?))
}
fn pending(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(RuntimeError::Unsupported(
        "this native regex method or replacement-template API is not implemented",
    ))
}
fn compile(heap: &mut Heap, _env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let args = arguments(
        &call,
        &[
            "pattern",
            "flags",
            "code",
            "groups",
            "groupindex",
            "indexgroup",
        ],
        6,
        "compile",
    )?;
    let values = args.into_iter().map(Option::unwrap).collect::<Vec<_>>();
    let flags = integer(heap, &values[1])?.to_u32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })?;
    let Some(code) = values[2]
        .object()
        .filter(|&h| heap.kind(h) == Ok(ObjectKind::List))
    else {
        return Err(RuntimeError::TypeError(format!(
            "compile() argument 'code' must be list, not {}",
            typename(heap, &values[2])?
        )));
    };
    let mut words = vec![];
    for value in heap.list_items(code)? {
        words.push(integer(heap, &value)?.to_u32().ok_or_else(|| {
            RuntimeError::OverflowError("regular expression code size limit exceeded".into())
        })?);
    }
    let groups = integer(heap, &values[3])?
        .to_usize()
        .ok_or_else(|| RuntimeError::RuntimeError("invalid SRE code".into()))?;
    let Some(groupindex) = values[4]
        .object()
        .filter(|&h| heap.kind(h) == Ok(ObjectKind::Dict))
    else {
        return Err(RuntimeError::TypeError(format!(
            "compile() argument 'groupindex' must be dict, not {}",
            typename(heap, &values[4])?
        )));
    };
    let Some(indexgroup) = values[5]
        .object()
        .filter(|&h| heap.kind(h) == Ok(ObjectKind::Tuple))
    else {
        return Err(RuntimeError::TypeError(format!(
            "compile() argument 'indexgroup' must be tuple, not {}",
            typename(heap, &values[5])?
        )));
    };
    Ok(Value::Object(heap.regex_compile(
        values[0].clone(),
        flags,
        &words,
        groups,
        groupindex,
        indexgroup,
    )?))
}
fn casing(heap: &mut Heap, call: BoundCall, unicode: bool, lower: bool) -> RuntimeResult<Value> {
    no_keywords(&call, "case helper")?;
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(
            "case helper expected one argument".into(),
        ));
    }
    let cp = integer(heap, &call.varargs[0])?.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })?;
    if lower {
        Ok(Value::Int(
            (if cp < 0 {
                cp
            } else if unicode {
                unicode_data::map(unicode_data::LOWER, cp as u32) as i32
            } else if (65..=90).contains(&cp) {
                cp + 32
            } else {
                cp
            })
            .into(),
        ))
    } else {
        Ok(Value::Bool(
            cp >= 0
                && if unicode {
                    unicode_data::member(unicode_data::CASED, cp as u32)
                } else {
                    (65..=90).contains(&cp) || (97..=122).contains(&cp)
                },
        ))
    }
}
fn ascii_lower(h: &mut Heap, _: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    casing(h, c, false, true)
}
fn unicode_lower(h: &mut Heap, _: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    casing(h, c, true, true)
}
fn ascii_cased(h: &mut Heap, _: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    casing(h, c, false, false)
}
fn unicode_cased(h: &mut Heap, _: Option<ObjectHandle>, c: BoundCall) -> RuntimeResult<Value> {
    casing(h, c, true, false)
}
pub fn initialize_sre(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment
        .ok_or_else(|| RuntimeError::TypeError("_sre initializer requires module".into()))?;
    for (name, value) in [
        ("MAGIC", 20230612u64),
        ("CODESIZE", 4),
        ("MAXREPEAT", u32::MAX as u64),
        ("MAXGROUPS", 1073741823),
    ] {
        heap.set_attr(module, name, Value::Int(value.into()))?;
    }
    for (name, code) in [
        ("compile", compile as NativeCode),
        ("template", pending),
        ("ascii_iscased", ascii_cased),
        ("unicode_iscased", unicode_cased),
        ("ascii_tolower", ascii_lower),
        ("unicode_tolower", unicode_lower),
    ] {
        let f = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: "_sre".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.set_attr(module, name, Value::Object(f))?;
    }
    Ok(Value::None)
}
pub(crate) fn sre_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "_sre".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_sre,
        provenance: ModuleProvenance::default(),
    }
}
