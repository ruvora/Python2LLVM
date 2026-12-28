use crate::frames::{
    CodeObject, FrameSource, NativeCodeMetadata, NativeFrameInfo, NativeTracebackInfo,
};
use crate::{BuiltinType, iterators::IteratorState};
mod frames;
mod atexit;
mod bytearrays;
mod native_deque;
mod native_defaultdict;
pub(crate) use bytearrays::ByteArrayExport;
mod memory_views;
mod native_instances;
mod slice_objects;
mod abc;
mod itertools;
mod context_vars;
pub(crate) use abc::AbcSet;
use crate::{CallArgs, NativeFunction, ObjectHandle, RuntimeError, RuntimeResult, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, ThreadId};

#[cfg(target_os = "linux")]
const ZLIB_STREAM_CLASSES: [&str; 3] = ["zlib.Compress", "zlib.Decompress", "zlib._ZlibDecompressor"];

mod anext;
mod async_generators;
mod comprehensions;
mod coroutines;
mod functions;
mod function_binding;
mod object_identity;
mod function_type;
mod generators;
mod locals;
mod source_records;
mod source_projection;
pub use source_projection::ProjectionRead;
pub use source_records::RecordBinding;
mod object_bootstrap;
mod os_errors;
mod platform;
mod sys_flags;
mod time_struct;
mod interned_strings;
mod ranges;
mod property;
mod resumable;
mod sets;
mod set_dynamic_keys;
mod frozen_keys;
pub(crate) mod slots;
pub(crate) mod tuple_subclasses;
pub(crate) mod list_subclasses;
pub(crate) mod generic_alias_subclasses;
mod structural_keys;
mod hash_guard;
mod super_objects;
mod templates;
pub use comprehensions::ComprehensionLocalsGuard;
mod annotation_context;
mod annotation_symbols;
mod dictionary_native;
mod dictionary_views;
mod getset_descriptors;
mod thread_locks;
mod native_iterators;
mod sre;
mod ellipsis;
mod forward_refs;
mod instance_namespace;
mod method_descriptors;
mod native_enums;
mod native_pydantic;
mod integers;
mod unicode_subclasses;
mod type_expressions;
mod type_namespace;
mod type_construction;
mod type_pattern_flags;
mod type_parameters;
mod weak_refs;
mod weak_proxy;
pub(crate) mod exception_groups;
mod import_errors;
mod type_aliases;
mod descriptor_layouts;
pub(crate) use native_instances::NativeInstancePayload;

static NEXT_HEAP: AtomicU64 = AtomicU64::new(1);
type Attributes = Vec<(String, Value)>;

#[derive(Clone, Debug)]
pub struct TypeMetadata {
    pub name: String,
    pub module: String,
    pub bases: Vec<ObjectHandle>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    ContextVar,
    ContextToken,
    Context,
    ContextMissing,
    ContextMapping,
    ContextIterator,
    ComprehensionState,
    ItertoolsIterator,
    AbcData,
    TypeParameter,
    TypeAlias,
    NoDefault,
    ConstEvaluator,
    ParamSpecProjection,
    List,
    Deque,
    ByteArray,
    MemoryView,
    Slice,
    Tuple,
    StatResult,
    SysFlags,
    TimeStruct,
    Range,
    RangeIterator,
    Dict,
    DictKeys,
    DictValues,
    DictItems,
    Instance,
    Type,
    Module,
    Function,
    BoundMethod,
    StaticMethod,
    ClassMethod,
    Exception,
    Iterator,
    Code,
    Frame,
    Traceback,
    FrameLocalsProxy,
    Super,
    Property,
    Template,
    Interpolation,
    Cell,
    LocalsStorage,
    MappingProxy,
    Generator,
    Coroutine,
    CoroutineWrapper,
    AsyncGenerator,
    AsyncGeneratorASend,
    AsyncGeneratorAThrow,
    AnextAwaitable,
    Set,
    FrozenSet,
    MethodDescriptor,
    GetSetDescriptor,
    ThreadLock,
    ThreadRLock,
    Enumerate,
    Map,
    Zip,
    Filter,
    RegexPattern,
    RegexMatch,
    MemberDescriptor,
    ClassMethodDescriptor,
    GenericAlias,
    Union,
    WrapperDescriptor,
    MethodWrapper,
    AnnotationContext,
    AnnotationSymbol,
    Ellipsis,
    IntEnumMember,
    IntSubclass,
    UnicodeSubclass,
    ForwardRef,
    WeakReference,
    WeakProxy,
}
#[derive(Clone, Debug)]
enum Object {
    ContextVar(crate::NativeContextVarInfo),
    ContextToken(crate::NativeContextTokenInfo),
    Context(crate::NativeContextInfo),
    ContextMissing,
    ContextMapping(crate::context_vars::NativeContextMapping),
    ContextIterator(crate::NativeContextIteratorInfo),
    ComprehensionState(comprehensions::ResumableComprehensionState),
    ItertoolsIterator(crate::NativeItertoolsInfo),
    AbcData(abc::AbcData),
    TypeParameter(crate::NativeTypeParameter),
    TypeAlias(crate::NativeTypeAlias),
    NoDefault,
    ConstEvaluator(Value),
    ParamSpecProjection(crate::NativeParamSpecProjection),
    List(list_subclasses::NativeListInfo),
    Deque(Box<crate::native_deque::DequeState>),
    ByteArray(bytearrays::MutableBytes),
    MemoryView(Option<Box<crate::memory_views::MemoryView>>),
    Slice([Value; 3]),
    Tuple(tuple_subclasses::NativeTupleInfo),
    StatResult(crate::NativeStatResult),
    SysFlags(crate::NativeStatResult),
    TimeStruct(crate::NativeStatResult),
    Range(crate::ranges::RangeInfo),
    RangeIterator(crate::ranges::RangeIteratorInfo),
    Dict(Dictionary),
    DictKeys(ObjectHandle),
    DictValues(ObjectHandle),
    DictItems(ObjectHandle),
    MethodDescriptor(crate::MethodDescriptorInfo),
    GetSetDescriptor(crate::GetSetDescriptorInfo),
    ThreadLock(std::sync::Arc<crate::NativeThreadLock>),
    ThreadRLock(std::sync::Arc<crate::NativeThreadLock>),
    NativeIterator(crate::NativeIteratorInfo),
    RegexPattern(crate::NativeRegexPatternInfo),
    RegexMatch(crate::NativeRegexMatchInfo),
    MemberDescriptor(crate::member_descriptors::MemberDescriptorInfo),
    ClassMethodDescriptor(crate::MethodDescriptorInfo),
    GenericAlias(generic_alias_subclasses::NativeGenericAliasStorage),
    Union(crate::NativeUnionInfo),
    MethodWrapper(crate::MethodWrapperInfo),
    AnnotationContext(AnnotationContextObject),
    AnnotationSymbol(crate::AnnotationSymbolInfo),
    Ellipsis,
    IntEnumMember(crate::NativeIntEnumInfo),
    IntSubclass(crate::native_integers::NativeIntegerInfo),
    UnicodeSubclass(unicode_subclasses::NativeUnicodeInfo),
    ForwardRef(Box<crate::NativeForwardRefInfo>),
    WeakReference(weak_refs::NativeWeakReferenceObject),
    WeakProxy(crate::weak_proxy::NativeWeakProxyInfo),
    Instance {
        class: ObjectHandle,
        attributes: Attributes,
        dictionary: Option<ObjectHandle>,
        slot_values: Vec<Option<Value>>,
        native_payload: Option<NativeInstancePayload>,
    },
    Type {
        slot_layout: slots::NativeSlotLayout,
        instance_dict_descriptor_removed: bool,
        pattern_flags: Option<u8>,
        is_abstract: bool,
        metadata: TypeMetadata,
        qualname: String,
        attributes: Attributes,
        dictionary: Option<ObjectHandle>,
        mro: Vec<ObjectHandle>,
        mro_tuple: Option<ObjectHandle>,
        metaclass: Option<ObjectHandle>,
    },
    Module {
        name: String,
        attributes: Attributes,
        dictionary: Option<ObjectHandle>,
        spec: Option<crate::ModuleSpec>,
        initialization: crate::ModuleInitialization,
        initializing_cell: Option<ObjectHandle>,
    },
    Function(Box<FunctionObject>),
    BoundMethod {
        function: ObjectHandle,
        receiver: Value,
    },
    StaticMethod(descriptor_layouts::MethodDecorator),
    ClassMethod(descriptor_layouts::MethodDecorator),
    Exception { info: Box<ExceptionInfo>, slot_values: Box<[Option<Value>]> },
    Iterator(IteratorState),
    Code(Box<CodeObject>),
    Frame(NativeFrameInfo),
    Traceback(NativeTracebackInfo),
    FrameLocalsProxy(ObjectHandle),
    Super(crate::SuperInfo),
    Property(descriptor_layouts::PropertyObject),
    Template(crate::TemplateInfo),
    Interpolation(crate::InterpolationInfo),
    Cell(Option<Value>),
    LocalsStorage {
        bindings: Vec<(String, LocalSlot)>,
        extras: Option<ObjectHandle>,
    },
    MappingProxy(ObjectHandle),
    Generator(crate::NativeGeneratorInfo),
    Coroutine(crate::NativeCoroutineInfo),
    CoroutineWrapper(ObjectHandle),
    AsyncGenerator(crate::NativeAsyncGeneratorInfo),
    AsyncGeneratorOperation(crate::async_generators::NativeAsyncGeneratorOperation),
    AnextAwaitable(crate::NativeAnextAwaitableInfo),
    Set(sets::NativeSetInfo),
    FrozenSet(sets::NativeSetInfo),
}
#[derive(Clone, Debug)]
struct FunctionObject {
    name_value:Value,
    qualname_value:Value,
    native: NativeFunction,
    // None is a lazy canonical mapping, distinct from explicit Value::None.
    builtins: Option<Value>,
    builtin: bool,
    builtin_bound_descriptor: bool,
    builtin_receiver: Option<Value>,
    annotation_context: Option<ObjectHandle>,
    exposed_globals: Option<ObjectHandle>,
    dictionary: Option<ObjectHandle>,
    annotations: Option<ObjectHandle>,
    annotate: Option<ObjectHandle>,
    type_parameters: Option<ObjectHandle>,
    defaults: Option<ObjectHandle>,
    keyword_defaults: Option<ObjectHandle>,
    module: Value,
    doc: Value,
    globals: Option<ObjectHandle>,
    closure: Option<ObjectHandle>,
    code: Option<ObjectHandle>,
}
#[derive(Clone,Debug)]
pub(crate) enum CanonicalDictionaryKey {
    Value(Value),
    Complex { identity: ObjectHandle, real: f64, imag: f64 },
    Tuple{identity:ObjectHandle,items:Vec<CanonicalDictionaryKey>,hash:i64},
    PythonHash { identity: ObjectHandle, hash: i64 },
    WeakReference{reference:ObjectHandle,target:Option<ObjectHandle>,hash:i64},
    FrozenSet { identity: ObjectHandle, items: Vec<CanonicalDictionaryKey>, hash: i64 },
}
impl PartialEq for CanonicalDictionaryKey {
    fn eq(&self,other:&Self)->bool {
        match(self,other){
            (Self::Value(left),Self::Value(right))=>left==right,
            (Self::Complex { identity: a, real: ar, imag: ai }, Self::Complex { identity: b, real: br, imag: bi }) => a == b || (ar == br && ai == bi),
            (Self::Tuple{identity:a,items:left,hash:x,..},Self::Tuple{identity:b,items:right,hash:y,..})=>x==y&&(a==b||left==right),
            (Self::PythonHash { identity: a, hash: x }, Self::PythonHash { identity: b, hash: y }) => x == y && a == b,
            (Self::WeakReference{reference:left,target:a,hash:x},Self::WeakReference{reference:right,target:b,hash:y})=>left==right||(*x==*y&&a.is_some()&&a==b),
            (Self::FrozenSet { identity: a, items: left, hash: x }, Self::FrozenSet { identity: b, items: right, hash: y }) => {
                x == y && (a == b || (left.len() == right.len() && left.iter().all(|item| right.contains(item))))
            }
            _=>false,
        }
    }
}
impl CanonicalDictionaryKey {
    fn tracing_handle(&self) -> Option<ObjectHandle> {
        match self {
            Self::Value(value) => value.object(),
            _ => None,
        }
    }
    fn clear_dead_weak_targets(&mut self, is_marked: &impl Fn(ObjectHandle) -> bool) {
        match self {
            Self::WeakReference { target, .. } => {
                if target.is_some_and(|handle| !is_marked(handle)) {
                    *target = None;
                }
            }
            Self::Tuple { items, .. } | Self::FrozenSet { items, .. } => {
                for item in items {
                    item.clear_dead_weak_targets(is_marked);
                }
            }
            Self::Value(_) | Self::PythonHash { .. } | Self::Complex { .. } => {}
        }
    }
}
#[derive(Clone, Debug, Default)]
struct Dictionary {
    slot_values:Vec<Option<Value>>,
    entries: Vec<(Value, Value)>,
    canonical_keys: Vec<CanonicalDictionaryKey>,
    primitive_index: Option<Box<HashMap<structural_keys::PrimitiveKey, usize>>>,
    python_hash_keys: usize,
    serials: Vec<usize>,
    next_serial: usize,
    native_class: Option<ObjectHandle>,
    attribute_dictionary: Option<ObjectHandle>,
    missing_context: Option<ObjectHandle>,
}
#[derive(Clone, Debug)]
struct AnnotationContextObject {
    spec: crate::AnnotationContextSpec,
    symbols: Vec<ObjectHandle>,
    next_extra_name: usize,
}
#[derive(Clone, Debug)]
pub struct ExceptionInfo {
    pub os_error: Option<crate::NativeOsError>,
    pub class: Option<ObjectHandle>,
    pub arguments: Vec<Value>,
    pub args_tuple: Option<ObjectHandle>,
    pub attributes: Vec<(String, Value)>,
    pub dictionary: Option<ObjectHandle>,
    pub attribute_name: Option<Value>,
    pub attribute_obj: Option<Value>,
    pub type_name: String,
    pub message: String,
    pub cause: Option<ObjectHandle>,
    pub context: Option<ObjectHandle>,
    pub traceback: Option<ObjectHandle>,
    pub trace_state: crate::frames::ExceptionTraceState,
    pub suppress_context: bool,
    pub value: Value,
    pub notes: Vec<String>,
}
impl Object {
    fn attribute_dictionary(&self) -> Option<ObjectHandle> {
        match self {
            Self::Module { dictionary, .. }
            | Self::Type { dictionary, .. }
            | Self::Instance { dictionary, .. } => *dictionary,
            Self::Exception { info, .. } => info.dictionary,
            Self::Dict(info) => info.attribute_dictionary,
            Self::Tuple(info) => info.dictionary,
            Self::GenericAlias(info) => info.dictionary,
            Self::List(info) => info.dictionary,
            Self::IntEnumMember(info) => Some(info.dictionary),
            Self::IntSubclass(info) => info.dictionary,
            Self::UnicodeSubclass(info) => info.dictionary,
            Self::StaticMethod(info)|Self::ClassMethod(info)=>Some(info.dictionary),
            Self::Property(info)=>info.dictionary,
            Self::WeakReference(info)=>info.dictionary,
            _ => None,
        }
    }
    fn kind(&self) -> ObjectKind {
        match self {
            Self::ComprehensionState(_) => ObjectKind::ComprehensionState,
            Self::ContextVar(_) => ObjectKind::ContextVar,
            Self::ContextToken(_) => ObjectKind::ContextToken,
            Self::Context(_) => ObjectKind::Context,
            Self::ContextMissing => ObjectKind::ContextMissing,
            Self::ContextMapping(_) => ObjectKind::ContextMapping,
            Self::ContextIterator(_) => ObjectKind::ContextIterator,
            Self::ItertoolsIterator(_) => ObjectKind::ItertoolsIterator,
            Self::AbcData(_) => ObjectKind::AbcData,
            Self::TypeParameter(_) => ObjectKind::TypeParameter,
            Self::TypeAlias(_) => ObjectKind::TypeAlias,
            Self::NoDefault => ObjectKind::NoDefault,
            Self::ConstEvaluator(_) => ObjectKind::ConstEvaluator,
            Self::ParamSpecProjection(_) => ObjectKind::ParamSpecProjection,
            Self::List(_) => ObjectKind::List,
            Self::ByteArray(_) => ObjectKind::ByteArray,
            Self::Deque(_) => ObjectKind::Deque,
            Self::MemoryView(_) => ObjectKind::MemoryView,
            Self::Slice(_) => ObjectKind::Slice,
            Self::Tuple(_) => ObjectKind::Tuple,
            Self::StatResult(_) => ObjectKind::StatResult,
            Self::SysFlags(_) => ObjectKind::SysFlags,
            Self::TimeStruct(_) => ObjectKind::TimeStruct,
            Self::Range(_) => ObjectKind::Range,
            Self::RangeIterator(_) => ObjectKind::RangeIterator,
            Self::Dict(_) => ObjectKind::Dict,
            Self::DictKeys(_) => ObjectKind::DictKeys,
            Self::DictValues(_) => ObjectKind::DictValues,
            Self::DictItems(_) => ObjectKind::DictItems,
            Self::MethodDescriptor(info) => {
                if info.slot_wrapper {
                    ObjectKind::WrapperDescriptor
                } else {
                    ObjectKind::MethodDescriptor
                }
            }
            Self::ClassMethodDescriptor(_) => ObjectKind::ClassMethodDescriptor,
            Self::GetSetDescriptor(_) => ObjectKind::GetSetDescriptor,
            Self::ThreadLock(_)=>ObjectKind::ThreadLock,
            Self::ThreadRLock(_)=>ObjectKind::ThreadRLock,
            Self::NativeIterator(info)=>match info.kind {crate::NativeIteratorKind::Enumerate=>ObjectKind::Enumerate,crate::NativeIteratorKind::Map=>ObjectKind::Map,crate::NativeIteratorKind::Zip=>ObjectKind::Zip,crate::NativeIteratorKind::Filter=>ObjectKind::Filter},
            Self::RegexPattern(_)=>ObjectKind::RegexPattern,
            Self::RegexMatch(_)=>ObjectKind::RegexMatch,
            Self::MemberDescriptor(_) => ObjectKind::MemberDescriptor,
            Self::GenericAlias(_) => ObjectKind::GenericAlias,
            Self::Union(_) => ObjectKind::Union,
            Self::MethodWrapper(_) => ObjectKind::MethodWrapper,
            Self::AnnotationContext(_) => ObjectKind::AnnotationContext,
            Self::AnnotationSymbol(_) => ObjectKind::AnnotationSymbol,
            Self::Ellipsis => ObjectKind::Ellipsis,
            Self::IntEnumMember(_) => ObjectKind::IntEnumMember,
            Self::IntSubclass(_) => ObjectKind::IntSubclass,
            Self::UnicodeSubclass(_) => ObjectKind::UnicodeSubclass,
            Self::ForwardRef(_) => ObjectKind::ForwardRef,
            Self::WeakReference(_) => ObjectKind::WeakReference,
            Self::WeakProxy(_) => ObjectKind::WeakProxy,
            Self::Instance { .. } => ObjectKind::Instance,
            Self::Type { .. } => ObjectKind::Type,
            Self::Module { .. } => ObjectKind::Module,
            Self::Function(_) => ObjectKind::Function,
            Self::BoundMethod { .. } => ObjectKind::BoundMethod,
            Self::StaticMethod(_) => ObjectKind::StaticMethod,
            Self::ClassMethod(_) => ObjectKind::ClassMethod,
            Self::Exception { .. } => ObjectKind::Exception,
            Self::Iterator(_) => ObjectKind::Iterator,
            Self::Code(_) => ObjectKind::Code,
            Self::Frame(_) => ObjectKind::Frame,
            Self::Traceback(_) => ObjectKind::Traceback,
            Self::FrameLocalsProxy(_) => ObjectKind::FrameLocalsProxy,
            Self::Super(_) => ObjectKind::Super,
            Self::Property(_) => ObjectKind::Property,
            Self::Template(_) => ObjectKind::Template,
            Self::Interpolation(_) => ObjectKind::Interpolation,
            Self::Cell(_) => ObjectKind::Cell,
            Self::LocalsStorage { .. } => ObjectKind::LocalsStorage,
            Self::Generator(_) => ObjectKind::Generator,
            Self::Coroutine(_) => ObjectKind::Coroutine,
            Self::CoroutineWrapper(_) => ObjectKind::CoroutineWrapper,
            Self::AsyncGenerator(_) => ObjectKind::AsyncGenerator,
            Self::AsyncGeneratorOperation(info) => {
                if info.is_send() {
                    ObjectKind::AsyncGeneratorASend
                } else {
                    ObjectKind::AsyncGeneratorAThrow
                }
            }
            Self::AnextAwaitable(_) => ObjectKind::AnextAwaitable,
            Self::Set(_) => ObjectKind::Set,
            Self::FrozenSet(_) => ObjectKind::FrozenSet,
            Self::MappingProxy(_) => ObjectKind::MappingProxy,
        }
    }
    fn visit_handles(&self, mut visit: impl FnMut(ObjectHandle)) {
        let edges = match self {
            Self::ComprehensionState(info) => info.edges(),
            Self::ContextVar(info) => info.edges(),
            Self::ContextToken(info) => info.edges(),
            Self::Context(info) => info.edges(),
            Self::ContextMissing => Vec::new(),
            Self::ContextMapping(info) => info.edges(),
            Self::ContextIterator(info) => info.edges(),
            Self::ItertoolsIterator(info) => info.edges(),
            Self::AbcData(info) => info.edges(),
            Self::TypeParameter(p) => p.edges(),
            Self::TypeAlias(p) => p.edges(),
            Self::NoDefault => vec![],
            Self::ConstEvaluator(value) => return value.object().into_iter().for_each(visit),
            Self::ParamSpecProjection(p) => vec![p.origin.clone()],
            Self::StatResult(info) => info.edges(),
            Self::SysFlags(info) => info.edges(),
            Self::TimeStruct(info) => info.edges(),
            Self::Range(_) | Self::RangeIterator(_) => Vec::new(),
            Self::MethodDescriptor(info) => vec![Value::Object(info.owner)],
            Self::ClassMethodDescriptor(info) => vec![Value::Object(info.owner)],
            Self::GenericAlias(info) => info.edges(),
            Self::Union(info) => info.edges(),
            Self::MethodWrapper(info) => return std::iter::once(info.descriptor)
                .chain(info.receiver.object()).for_each(visit),
            Self::AnnotationContext(info) => info
                .spec
                .edges()
                .into_iter()
                .chain(info.symbols.iter().copied().map(Value::Object))
                .collect(),
            Self::AnnotationSymbol(info) => info.edges(),
            Self::Ellipsis => vec![],
            Self::IntEnumMember(info) => info.edges(),
            Self::IntSubclass(info) => info.edges(),
            Self::UnicodeSubclass(info) => info.edges(),
            Self::ForwardRef(info) => info.edges(),
            Self::WeakReference(info) => info.callback.clone().into_iter()
                .chain(std::iter::once(Value::Object(info.class)))
                .chain(info.dictionary.map(Value::Object))
                .chain(info.slot_values.iter().filter_map(Clone::clone)).collect(),
            Self::WeakProxy(info) => info.reference.callback.clone().into_iter().collect(),
            Self::Property(info) => info.edges(),
            Self::GetSetDescriptor(info)=>vec![Value::Object(info.owner)],
            Self::ThreadLock(_)|Self::ThreadRLock(_)=>vec![],
            Self::NativeIterator(info)=>info.edges(),
            Self::RegexPattern(info)=>info.edges(),
            Self::RegexMatch(info)=>info.edges(),
            Self::MemberDescriptor(info)=>vec![Value::Object(info.owner)],
            Self::Template(info) => vec![
                Value::Object(info.strings),
                Value::Object(info.interpolations),
            ],
            Self::Interpolation(info) => vec![info.value.clone()],
            Self::List(info) => return info.values.iter().filter_map(Value::object)
                .chain(info.class)
                .chain(info.dictionary)
                .chain(info.slot_values.iter().flatten().filter_map(Value::object))
                .for_each(visit),
            Self::ByteArray(_) => Vec::new(),
            Self::Deque(deque) => deque.items.iter().cloned().collect(),
            Self::MemoryView(view) => view.iter().map(|view| view.owner.clone()).collect(),
            Self::Slice(parts) => parts.to_vec(),
            Self::Tuple(info) => return info.values.iter().filter_map(Value::object)
                .chain(info.class)
                .chain(info.dictionary)
                .for_each(visit),
            Self::Dict(values) => return values
                .entries
                .iter()
                .flat_map(|(key, value)| [key, value])
                .filter_map(Value::object)
                .chain(values.canonical_keys.iter().filter_map(CanonicalDictionaryKey::tracing_handle))
                .chain(values.slot_values.iter().flatten().filter_map(Value::object))
                .chain(
                    [
                        values.native_class,
                        values.attribute_dictionary,
                        values.missing_context,
                    ]
                    .into_iter()
                    .flatten(),
                )
                .for_each(visit),
            Self::Instance {
                class,
                attributes,
                dictionary,
                slot_values,
                native_payload,
            } => return std::iter::once(*class)
                .chain(attributes.iter().filter_map(|(_, value)| value.object()))
                .chain(dictionary.iter().copied())
                .chain(slot_values.iter().flatten().filter_map(Value::object))
                .chain(native_payload.iter().flat_map(NativeInstancePayload::edges).filter_map(|value| value.object()))
                .for_each(visit),
            Self::Type {
                slot_layout,
                metadata,
                attributes,
                dictionary,
                mro,
                mro_tuple,
                metaclass,
                ..
            } => return metadata
                .bases
                .iter()
                .copied()
                .chain(attributes.iter().filter_map(|(_, value)| value.object()))
                .chain(dictionary.iter().copied())
                .chain(mro.iter().copied())
                .chain(mro_tuple.iter().copied())
                .chain(metaclass.iter().copied())
                .chain(slot_layout.entries.iter().map(|(owner, _)| *owner))
                .chain(slot_layout.solid_base)
                .for_each(visit),
            Self::Module {
                attributes,
                dictionary,
                initializing_cell,
                ..
            } => return attributes
                .iter()
                .filter_map(|(_, value)| value.object())
                .chain(dictionary.iter().copied())
                .chain(initializing_cell.iter().copied())
                .for_each(visit),
            Self::Function(function) => return function.visit_handles(visit),
            Self::BoundMethod { function, receiver } => {
                return std::iter::once(*function).chain(receiver.object()).for_each(visit);
            }
            Self::StaticMethod(function) | Self::ClassMethod(function) => {
                function.edges()
            }
            Self::Exception { info, slot_values } => info
                .cause
                .iter()
                .chain(info.context.iter())
                .chain(info.traceback.iter())
                .chain(info.args_tuple.iter())
                .chain(info.class.iter())
                .copied()
                .map(Value::Object)
                .chain(info.arguments.iter().cloned())
                .chain(std::iter::once(info.value.clone()))
                .chain(info.attributes.iter().map(|(_, value)| value.clone()))
                .chain(info.dictionary.iter().copied().map(Value::Object))
                .chain(info.attribute_name.iter().cloned())
                .chain(info.attribute_obj.iter().cloned())
                .chain(info.os_error.iter().flat_map(|info| info.edges()))
                .chain(slot_values.iter().flatten().cloned())
                .collect(),
            Self::Iterator(iterator) => iterator.source.iter().cloned().collect(),
            Self::Code(code) => return [code.varnames, code.cellvars, code.freevars]
                .into_iter()
                .chain(code.name.object())
                .chain(code.qualname.object())
                .chain(code.entry.iter().filter_map(|entry| entry.doc.as_ref().and_then(Value::object)))
                .for_each(visit),
            Self::Frame(frame) => [frame.code, frame.globals, frame.locals]
                .into_iter()
                .chain(frame.back)
                .chain(frame.fast_locals)
                .chain(frame.annotation_context)
                .chain(frame.callee)
                .map(Value::Object)
                .chain(std::iter::once(frame.module_snapshot.clone()))
                .chain(std::iter::once(frame.builtins.clone()))
                .collect(),
            Self::Traceback(traceback) => std::iter::once(traceback.frame)
                .chain(traceback.next)
                .map(Value::Object)
                .collect(),
            Self::FrameLocalsProxy(frame) => vec![Value::Object(*frame)],
            Self::Super(info) => info.edges(),
            Self::Generator(info) => info.edges(),
            Self::Coroutine(info) => info.edges(),
            Self::CoroutineWrapper(coroutine) => vec![Value::Object(*coroutine)],
            Self::AsyncGenerator(info) => info.edges(),
            Self::AsyncGeneratorOperation(info) => info.edges(),
            Self::AnextAwaitable(info) => info.edges(),
            Self::Set(info) | Self::FrozenSet(info) => info.edges(),
            Self::MappingProxy(dictionary) => vec![Value::Object(*dictionary)],
            Self::DictKeys(dictionary) | Self::DictValues(dictionary) | Self::DictItems(dictionary) => vec![Value::Object(*dictionary)],
            Self::Cell(value) => return value.iter().filter_map(Value::object).for_each(visit),
            Self::LocalsStorage { bindings, extras } => return bindings
                .iter()
                .filter_map(|(_, slot)| slot.edge())
                .chain(extras.iter().copied())
                .for_each(visit),
        };
        for value in edges {
            if let Some(handle) = value.object() {
                visit(handle);
            }
        }
    }
}

#[derive(Clone, Debug)]
enum LocalSlot {
    Inline(Option<Value>),
    Cell(ObjectHandle),
}

impl LocalSlot {
    fn edge(&self) -> Option<ObjectHandle> {
        match self {
            Self::Inline(value) => value.as_ref().and_then(Value::object),
            Self::Cell(cell) => Some(*cell),
        }
    }
}

struct Slot {
    index: usize,
    generation: u64,
    object: Option<Object>,
    identity_anchor: Option<Box<u8>>,
}
struct Frame {
    callee: Option<ObjectHandle>,
    module_snapshot: Value,
    id: u64,
    values: Vec<Value>,
    builtins: Option<Value>,
    annotation_context: Option<ObjectHandle>,
    source: Option<FrameSource>,
    materialized: Option<ObjectHandle>,
    request_phase: Option<RequestPhaseGuard>,
}

mod request_profile;
mod startup_profile;
mod arena;
pub use request_profile::{PhaseActivity, RequestPhase, RequestPhaseGuard};

struct State {
    atexit: crate::native_atexit::AtexitState,
    context_stack: Vec<context_vars::ContextStackEntry>,
    next_context_entry: u64,
    context_missing: Option<ObjectHandle>,
    context_operation_depth: usize,
    abc_cache_token: u64,
    abc_depth: usize,
    class_creation_order: Vec<ObjectHandle>,
    id: u64,
    owner: ThreadId,
    slots: arena::Arena,
    free: Vec<usize>,
    allocations_since_collection: usize,
    activity: Option<HeapActivity>,
    request_profile: Option<Rc<RefCell<request_profile::RequestProfile>>>,
    startup_allocations: Option<startup_profile::StartupAllocationProfile>,
    roots: HashMap<u64, Value>,
    next_root: u64,
    call_roots: Vec<ObjectHandle>,
    frames: Vec<Frame>,
    next_frame: u64,
    source_frame_depth: usize,
    recursion_limit: i32,
    code_objects: HashMap<NativeCodeMetadata, ObjectHandle>,
    native_classes: HashMap<&'static str, ObjectHandle>,
    interned_strings: HashMap<String, Weak<str>>,
    annotation_depth: usize,
    type_expression_depth: usize,
    native_hash_depth: usize,
    attribute_depth: usize,
    comprehension_scopes: Vec<comprehensions::ComprehensionScope>,
    template_empty_tuple: Option<ObjectHandle>,
    no_default: Option<ObjectHandle>,
    ellipsis_singleton: Option<ObjectHandle>,
    weak_references: HashMap<ObjectHandle,ObjectHandle>,
    weak_proxies: HashMap<ObjectHandle,ObjectHandle>,
    exception_groups: HashMap<ObjectHandle,crate::exception_groups::NativeExceptionGroup>,
    import_errors: HashMap<ObjectHandle, crate::import_errors::ImportErrorFields>,
    exception_group_reprs: HashSet<ObjectHandle>,
    native_mapping_reprs: HashSet<(u8,ObjectHandle)>,
    next_weak_reference_order: u64,
    pending_errors: HashSet<ObjectHandle>,
    active_exceptions: Vec<(u64, ObjectHandle)>,
    module_definitions: HashMap<String, crate::modules::RegisteredModule>,
    module_cache: Option<ObjectHandle>,
    builtin_types: HashMap<BuiltinType, ObjectHandle>,
    builtins_dict: Option<ObjectHandle>,
    source_intrinsics: [Option<ObjectHandle>; crate::SourceIntrinsic::COUNT],
}
impl State {
    fn push_frame(&mut self, mut frame: Frame) {
        self.source_frame_depth += usize::from(frame.source.is_some());
        self.record_request_profile(|m| m.frames += 1);
        self.record_frame_pins(frame.values.len());
        if let Some(source) = &frame.source {
            frame.request_phase = self.request_phase_for_code(source.code);
        }
        self.frames.push(frame);
    }

    fn request_phase_for_code(&self, code: ObjectHandle) -> Option<RequestPhaseGuard> {
        let profile = self.request_profile.as_ref()?;
        let slot = self.slots.get(code.slot)?;
        let Object::Code(code) = slot.object.as_ref()? else { return None };
        RequestPhase::from_code(&code.metadata).map(|phase| RequestPhaseGuard::enter(Some(profile), phase))
    }

    fn record_frame_pins(&mut self, count: usize) {
        if let Some(activity) = &mut self.activity {
            activity.frame_pins = activity.frame_pins.saturating_add(count as u64);
        }
        self.record_request_profile(|m| m.frame_pins += count as u64);
    }

    fn record_request_profile(&self, record: impl FnOnce(&mut PhaseActivity)) {
        if let Some(profile) = &self.request_profile {
            profile.borrow_mut().note(record);
        }
    }

    fn extend_call_roots<'a>(
        &mut self,
        start: usize,
        protected_from: usize,
        values: impl Iterator<Item = &'a Value>,
    ) -> RuntimeResult<()> {
        for handle in values.filter_map(Value::object) {
            let protected = &self.call_roots[protected_from..];
            // Reuse earlier checks for the common small call. Limit the
            // search so expanded argument lists still cost linear time.
            if protected.len() <= 8 && protected.contains(&handle) {
                continue;
            }
            if let Err(error) = self.validate_handle(handle) {
                self.call_roots.truncate(start);
                return Err(error);
            }
            self.call_roots.push(handle);
        }
        let slots = (self.call_roots.len() - start) as u64;
        self.record_request_profile(|m| m.call_root_slots += slots);
        Ok(())
    }

    fn remove_frame(&mut self, id: u64) -> Option<Frame> {
        let frame = if self.frames.last().is_some_and(|frame| frame.id == id) {
            self.frames.pop()?
        } else {
            let index = self.frames.iter().rposition(|frame| frame.id == id)?;
            self.frames.remove(index)
        };
        self.source_frame_depth -= usize::from(frame.source.is_some());
        Some(frame)
    }

    fn source_frame_limit_reached(&self) -> bool {
        self.source_frame_depth >= self.recursion_limit as usize
    }

    fn owner(&self) -> RuntimeResult<()> {
        let actual = thread::current().id();
        if self.owner != actual {
            Err(RuntimeError::WrongThread {
                expected: self.owner,
                actual,
            })
        } else {
            Ok(())
        }
    }
    fn validate_handle(&self, handle: ObjectHandle) -> RuntimeResult<usize> {
        self.record_request_profile(|m| m.handle_checks += 1);
        self.owner()?;
        let actual = thread::current().id();
        if handle.owner != actual {
            return Err(RuntimeError::WrongThread {
                expected: handle.owner,
                actual,
            });
        }
        if handle.heap != self.id {
            return Err(RuntimeError::ForeignHeap {
                expected: self.id,
                actual: handle.heap,
            });
        }
        let slot = self
            .slots
            .get(handle.slot)
            .ok_or(RuntimeError::StaleHandle(handle))?;
        if slot.generation != handle.generation || slot.object.is_none() {
            return Err(RuntimeError::StaleHandle(handle));
        }
        Ok(handle.slot)
    }
    fn validate_value(&self, value: &Value) -> RuntimeResult<()> {
        self.owner()?;
        if let Value::Object(handle) = value {
            self.validate_handle(*handle)?;
        }
        Ok(())
    }
}

/// Rc deliberately makes Heap !Send/!Sync. No unsafe Send wrapper is used.
///
/// ```compile_fail
/// let heap = pyrustc_web_compat_runtime::Heap::new();
/// std::thread::spawn(move || heap.id());
/// ```
#[derive(Clone)]
pub struct Heap {
    state: Rc<RefCell<State>>,
}
impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Collection {
    pub before: usize,
    pub retained: usize,
    pub reclaimed: usize,
    pub roots: usize,
    pub frames: usize,
    pub pending_errors: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArenaStats {
    pub slots: usize,
    pub capacity: usize,
    pub free: usize,
    pub slot_bytes: usize,
}

/// Cumulative counters for one compatibility heap, enabled explicitly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapActivity {
    /// Objects inserted into the arena, including objects placed in reused slots.
    pub object_allocations: u64,
    /// Successful RootGuard registrations, including registrations of scalar values.
    pub root_registrations: u64,
    /// Values added to frame tracing lists, including duplicate and scalar entries.
    pub frame_pins: u64,
    /// Calls that enter the collector, excluding allocation checks that skip it.
    pub collection_calls: u64,
}

/// Weak registration: a root does not keep the Heap alive after its final owner drops.
pub struct RootGuard {
    state: Weak<RefCell<State>>,
    id: u64,
    active: bool,
}

pub struct ActiveExceptionGuard {
    state: Weak<RefCell<State>>,
    token: u64,
}
impl ActiveExceptionGuard {
    /// Perform the matching POP_EXCEPT before observable source cleanup. The
    /// guard remains safe to drop afterward, and finishing twice is harmless.
    pub fn finish(&self)->RuntimeResult<()>{
        let state=self.state.upgrade().ok_or(RuntimeError::HeapDropped)?;
        let mut state=state.try_borrow_mut().map_err(|_|RuntimeError::BorrowConflict)?;
        state.owner()?;
        state.active_exceptions.retain(|(token,_)|*token!=self.token);
        Ok(())
    }
}
impl Drop for ActiveExceptionGuard {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            if let Ok(mut state) = state.try_borrow_mut() {
                state
                    .active_exceptions
                    .retain(|(token, _)| *token != self.token);
            }
        }
    }
}
impl RootGuard {
    pub fn get(&self) -> RuntimeResult<Value> {
        if !self.active {
            return Err(RuntimeError::RootReleased);
        }
        let state = self.state.upgrade().ok_or(RuntimeError::HeapDropped)?;
        let mut state = state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let value = state
            .roots
            .get(&self.id)
            .ok_or(RuntimeError::RootReleased)?
            .clone();
        state.record_request_profile(|m| m.rooted_value_copies += 1);
        // A borrowed nested-call result remains a temporary root for the current
        // native frame even if its independent guard is dropped before return.
        if let Some(frame) = state.frames.last_mut() {
            frame.values.push(value.clone());
            state.record_frame_pins(1);
        }
        Ok(value)
    }
    pub fn set(&mut self, value: Value) -> RuntimeResult<()> {
        if !self.active {
            return Err(RuntimeError::RootReleased);
        }
        let state = self.state.upgrade().ok_or(RuntimeError::HeapDropped)?;
        let mut state = state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_value(&value)?;
        *state
            .roots
            .get_mut(&self.id)
            .ok_or(RuntimeError::RootReleased)? = value;
        Ok(())
    }
    pub fn release(&mut self) -> RuntimeResult<()> {
        if !self.active {
            return Ok(());
        }
        if let Some(state) = self.state.upgrade() {
            let mut state = state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            state.roots.remove(&self.id);
        }
        self.active = false;
        Ok(())
    }
}
impl Drop for RootGuard {
    fn drop(&mut self) {
        // No API exposes a State borrow or invokes user code under that borrow.
        // Consequently safe owner-thread use cannot drop a guard inside a borrow.
        self.release()
            .expect("RootGuard drop occurs outside heap borrows");
    }
}

// Only used in synchronous Heap::call on the owner thread. The private
// dispatch scopes release their tracing slots in LIFO order.
pub(crate) struct CallRoots {
    state: Rc<RefCell<State>>,
    start: usize,
}

impl Drop for CallRoots {
    fn drop(&mut self) {
        self.state.borrow_mut().call_roots.truncate(self.start);
    }
}

pub(crate) struct FrameGuard {
    state: Weak<RefCell<State>>,
    id: u64,
}
impl Drop for FrameGuard {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            let mut state = state.borrow_mut();
            let materialized = state.remove_frame(self.id).and_then(|frame| frame.materialized);
            if let Some(handle) = materialized {
                if let Ok(index) = state.validate_handle(handle) {
                    if let Some(Object::Frame(frame)) = state.slots[index].object.as_mut() {
                        frame.active = false;
                    }
                }
            }
        }
    }
}

impl Heap {
    pub fn tuple(&self, values: Vec<Value>) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Tuple(tuple_subclasses::NativeTupleInfo::new(values, None, None)))
    }
    pub fn tuple_items(&self, handle: ObjectHandle) -> RuntimeResult<Vec<Value>> {
        self.sequence_snapshot(handle, false)
    }
    fn with_sequence_values<T>(
        &self,
        handle: ObjectHandle,
        list: bool,
        read: impl FnOnce(&[Value], &State) -> T,
    ) -> RuntimeResult<T> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let values = match (list, state.slots[index].object.as_ref().unwrap()) {
            (true, Object::List(info)) => &info.values,
            (false, Object::Tuple(info)) => &info.values,
            (false, Object::StatResult(info)) => &info.values,
            (false, Object::SysFlags(info)) => &info.values,
            (false, Object::TimeStruct(info)) => &info.values,
            (true, _) => return Err(RuntimeError::TypeError("expected list".into())),
            (false, _) => return Err(RuntimeError::TypeError("expected tuple".into())),
        };
        Ok(read(values, &state))
    }
    fn sequence_snapshot(&self, handle: ObjectHandle, list: bool) -> RuntimeResult<Vec<Value>> {
        let values = self.with_sequence_values(handle, list, |values, state| {
            state.record_request_profile(|profile| profile.container_snapshot_values += values.len() as u64);
            values.to_vec()
        })?;
        self.pin_values(&values)?;
        Ok(values)
    }
    pub(crate) fn list_len(&self, handle: ObjectHandle) -> RuntimeResult<usize> {
        self.with_sequence_values(handle, true, |values, _| values.len())
    }
    pub(crate) fn tuple_len(&self, handle: ObjectHandle) -> RuntimeResult<usize> {
        self.with_sequence_values(handle, false, |values, _| values.len())
    }
    fn with_exact_sequence<T>(
        &self,
        handle: ObjectHandle,
        read: impl FnOnce(&[Value], &'static str, &State) -> RuntimeResult<T>,
    ) -> RuntimeResult<Option<T>> {
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let (values, message) = match state.slots[index].object.as_ref().unwrap() {
            Object::List(info) if info.class.is_none() => (&info.values, "list index out of range"),
            Object::Tuple(info) if info.class.is_none() => (&info.values, "tuple index out of range"),
            _ => return Ok(None),
        };
        read(values, message, &state).map(Some)
    }
    pub(crate) fn exact_sequence_len(&self, handle: ObjectHandle) -> RuntimeResult<Option<usize>> {
        self.with_exact_sequence(handle, |values, _, _| Ok(values.len()))
    }
    pub(crate) fn exact_sequence_item(&self, handle: ObjectHandle, index: isize) -> RuntimeResult<Option<Value>> {
        let value = self.with_exact_sequence(handle, |values, message, state| {
            let position = if index >= 0 {
                Some(index as usize)
            } else {
                values.len().checked_sub(index.unsigned_abs())
            };
            let value = position.and_then(|position| values.get(position))
                .ok_or_else(|| RuntimeError::IndexError(message.into()))?;
            state.record_request_profile(|profile| profile.container_selected_values += 1);
            Ok(value.clone())
        })?;
        if let Some(handle) = value.as_ref().and_then(Value::object) {
            self.pin_values(&[Value::Object(handle)])?;
        }
        Ok(value)
    }
    fn sequence_item_at(&self, handle: ObjectHandle, index: usize, list: bool) -> RuntimeResult<Option<Value>> {
        let value = self.with_sequence_values(handle, list, |values, state| {
            let value = values.get(index);
            state.record_request_profile(|profile| profile.container_selected_values += u64::from(value.is_some()));
            value.cloned()
        })?;
        if let Some(handle) = value.as_ref().and_then(Value::object) {
            self.pin_values(&[Value::Object(handle)])?;
        }
        Ok(value)
    }
    pub(crate) fn list_item_at(&self, handle: ObjectHandle, index: usize) -> RuntimeResult<Option<Value>> {
        self.sequence_item_at(handle, index, true)
    }
    pub(crate) fn tuple_item_at(&self, handle: ObjectHandle, index: usize) -> RuntimeResult<Option<Value>> {
        self.sequence_item_at(handle, index, false)
    }
    pub(crate) fn sequence_slice_items(&self, handle: ObjectHandle, list: bool, positions: Vec<usize>) -> RuntimeResult<Vec<Value>> {
        let values = self.with_sequence_values(handle, list, |values, state| {
            let selected: Option<Vec<_>> = positions.into_iter().map(|position| values.get(position).cloned()).collect();
            if let Some(selected) = &selected {
                state.record_request_profile(|profile| profile.container_selected_values += selected.len() as u64);
            }
            selected
        })?.ok_or_else(|| RuntimeError::IndexError("sequence slice index out of range".into()))?;
        self.pin_values(&values)?;
        Ok(values)
    }
    pub fn instance_class(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let class = match state.slots[index].object.as_ref().unwrap() {
            Object::Instance { class, .. } => *class,
            Object::Exception { info, .. } => info.class.ok_or(RuntimeError::Unsupported(
                "legacy unclassified exception has no class",
            ))?,
            Object::Dict(info) => info.native_class.ok_or(RuntimeError::TypeError(
                "exact dict is not a user instance".into(),
            ))?,
            Object::IntEnumMember(info) => info.class,
            Object::Tuple(info) => info.class.ok_or_else(|| RuntimeError::TypeError("exact tuple is not a user instance".into()))?,
            Object::List(info) => info.class.ok_or_else(|| RuntimeError::TypeError("exact list is not a user instance".into()))?,
            Object::Set(info) | Object::FrozenSet(info) => info.subtype.as_ref().map(|subtype| subtype.class)
                .ok_or_else(|| RuntimeError::TypeError("exact set or frozenset is not a user instance".into()))?,
            Object::GenericAlias(info) => info.native_class.ok_or_else(||RuntimeError::TypeError("exact GenericAlias is not a user instance".into()))?,
            Object::IntSubclass(info) => info.class,
            Object::UnicodeSubclass(info) => info.class,
            Object::ForwardRef(info) => info.class,
            Object::ClassMethod(info)|Object::StaticMethod(info)=>info.class,
            Object::Property(info)=>info.class,
            Object::WeakReference(info)=>info.class,
            _ => return Err(RuntimeError::TypeError("expected instance".into())),
        };
        drop(state);
        self.pin_values(&[Value::Object(class)])?;
        Ok(class)
    }
    pub fn type_mro(&self, handle: ObjectHandle) -> RuntimeResult<Vec<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let result = match state.slots[index].object.as_ref().unwrap() {
            Object::Type { mro, .. } => std::iter::once(handle)
                .chain(mro.iter().copied())
                .collect::<Vec<_>>(),
            _ => return Err(RuntimeError::TypeError("expected type".into())),
        };
        drop(state);
        self.pin_values(
            &result
                .iter()
                .copied()
                .map(Value::Object)
                .collect::<Vec<_>>(),
        )?;
        Ok(result)
    }
    pub fn metaclass(&self, handle: ObjectHandle) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let value = match state.slots[index].object.as_ref().unwrap() {
            Object::Type { metaclass, .. } => *metaclass,
            _ => return Err(RuntimeError::TypeError("expected type".into())),
        };
        drop(state);
        self.pin_values(&value.into_iter().map(Value::Object).collect::<Vec<_>>())?;
        Ok(value)
    }
    pub fn set_metaclass(
        &self,
        handle: ObjectHandle,
        metaclass: Option<ObjectHandle>,
    ) -> RuntimeResult<()> {
        if let Some(meta) = metaclass {
            if self.kind(meta)? != ObjectKind::Type {
                return Err(RuntimeError::TypeError("metaclass must be type".into()));
            }
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Type {
                metaclass: slot, ..
            } => {
                *slot = metaclass;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected type".into())),
        }
    }
    pub fn bound_method(
        &self,
        function: ObjectHandle,
        receiver: Value,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::BoundMethod { function, receiver })
    }
    pub fn static_method(&self, function: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let class=self.builtin_type(BuiltinType::StaticMethod)?;
        let h=self.allocate_method_decorator(class,Value::Object(function))?;
        self.initialize_method_decorator(h,Value::Object(function))?;Ok(h)
    }
    pub fn class_method(&self, function: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let class=self.builtin_type(BuiltinType::ClassMethod)?;
        let h=self.allocate_method_decorator(class,Value::Object(function))?;
        self.initialize_method_decorator(h,Value::Object(function))?;Ok(h)
    }
    pub(crate) fn wrapper_function(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        self.decorator_value(handle)?.object().ok_or(RuntimeError::Unsupported("primitive wrapped functions in native bound methods are not implemented"))
    }
    pub(crate) fn bound_parts(&self, handle: ObjectHandle) -> RuntimeResult<(ObjectHandle, Value)> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let parts = match state.slots[index].object.as_ref().unwrap() {
            Object::BoundMethod { function, receiver } => (*function, receiver.clone()),
            _ => return Err(RuntimeError::TypeError("expected bound method".into())),
        };
        drop(state);
        self.pin_values(&[Value::Object(parts.0), parts.1.clone()])?;
        Ok(parts)
    }
    pub fn exception(
        &self,
        type_name: impl Into<String>,
        message: impl Into<String>,
        cause: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        let info = ExceptionInfo {
            os_error: None,
            class: None,
            arguments: Vec::new(),
            args_tuple: None,
            attributes: Vec::new(),
            dictionary: None,
            type_name: type_name.into(),
            attribute_name: None,
            attribute_obj: None,
            message: message.into(),
            cause,
            context: None,
            traceback: None,
            trace_state: Default::default(),
            suppress_context: false,
            value: Value::None,
            notes: Vec::new(),
        };
        self.allocate(Object::Exception {
            info: Box::new(info),
            slot_values: Box::default(),
        })
    }
    pub(crate) fn typed_exception(
        &self,
        class: ObjectHandle,
        arguments: Vec<Value>,
        cause: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        let type_name = self.type_metadata(class)?.name;
        let slot_count = self.type_slot_layout(class)?.entries.len();
        let message = match arguments.as_slice() {
            [Value::Unicode(text)] => text.to_string(),
            _ => String::new(),
        };
        let value = match self.cached_builtin_type(BuiltinType::StopIteration)? {
            Some(stop) if self.is_subclass(class, stop)? => {
                arguments.first().cloned().unwrap_or(Value::None)
            }
            _ => Value::None,
        };
        let mut attributes = Vec::new();
        if let Some(exit) = self.cached_builtin_type(BuiltinType::SystemExit)?
            && self.is_subclass(class, exit)?
        {
            let code = match arguments.as_slice() {
                [] => Value::None,
                [code] => code.clone(),
                _ => Value::Object(self.tuple(arguments.clone())?),
            };
            attributes.push(("code".into(), code));
        }
        let info = ExceptionInfo {
            os_error: None,
            class: Some(class),
            arguments,
            args_tuple: None,
            attributes,
            dictionary: None,
            type_name,
            attribute_name: None,
            attribute_obj: None,
            message,
            cause,
            context: None,
            traceback: None,
            trace_state: Default::default(),
            suppress_context: false,
            value,
            notes: Vec::new(),
        };
        self.allocate(Object::Exception {
            info: Box::new(info),
            slot_values: vec![None; slot_count].into_boxed_slice(),
        })
    }
    pub fn add_exception_note(
        &self,
        handle: ObjectHandle,
        note: impl Into<String>,
    ) -> RuntimeResult<()> {
        let note = note.into();
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Exception { info, .. } => {
                info.notes.push(note);
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected exception".into())),
        }
    }
    pub fn exception_info(&self, handle: ObjectHandle) -> RuntimeResult<ExceptionInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let info = match state.slots[index].object.as_ref().unwrap() {
            Object::Exception { info, .. } => info.as_ref().clone(),
            _ => return Err(RuntimeError::TypeError("expected exception".into())),
        };
        drop(state);
        self.pin_values(
            &info
                .cause
                .iter()
                .chain(info.context.iter())
                .chain(info.traceback.iter())
                .chain(info.args_tuple.iter())
                .chain(info.class.iter())
                .copied()
                .map(Value::Object)
                .chain(info.arguments.iter().cloned())
                .chain(std::iter::once(info.value.clone()))
                .chain(info.attributes.iter().map(|(_, value)| value.clone()))
                .chain(info.dictionary.iter().copied().map(Value::Object))
                .chain(info.attribute_name.iter().cloned())
                .chain(info.attribute_obj.iter().cloned())
                .chain(info.os_error.iter().flat_map(|info| info.edges()))
                .collect::<Vec<_>>(),
        )?;
        Ok(info)
    }
    /// Pending raised exceptions remain tracing roots until the host catches/acknowledges them.
    pub fn raise(&self, handle: ObjectHandle) -> RuntimeResult<RuntimeError> {
        self.register_raised_exception(handle, true)
    }
    /// Re-register an existing raise event without recapturing caller context.
    pub fn raise_preserved(&self, handle: ObjectHandle) -> RuntimeResult<RuntimeError> {
        self.register_raised_exception(handle, false)
    }
    /// Register a newly constructed native replacement whose cause/context
    /// were explicitly chosen by the language protocol (for example PEP 479).
    /// Later AOT propagation preserves those links. A source `raise e` still
    /// starts its own event through raise_explicit and recaptures context.
    pub(crate) fn raise_prepared(&self, handle: ObjectHandle) -> RuntimeResult<RuntimeError> {
        let mut trace = self.exception_info(handle)?.trace_state;
        trace.context_ready = true;
        self.set_exception_trace_state(handle, trace)?;
        self.raise_preserved(handle)
    }
    fn register_raised_exception(
        &self,
        handle: ObjectHandle,
        new_event: bool,
    ) -> RuntimeResult<RuntimeError> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let pending = state.pending_errors.contains(&handle);
        let active = state
            .active_exceptions
            .last()
            .is_some_and(|(_, active)| *active == handle);
        let Some(Object::Exception { info, .. }) = state.slots[index].object.as_mut() else {
            return Err(RuntimeError::TypeError(
                "only native exception objects may be raised".into(),
            ));
        };
        if new_event && !pending && !active {
            info.trace_state.context_ready = false;
        }
        state.pending_errors.insert(handle);
        Ok(RuntimeError::Raised(handle))
    }
    pub fn clear_exception(&self, handle: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(handle)?;
        state.pending_errors.remove(&handle);
        Ok(())
    }
    pub fn active_exception(&self) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let value = state.active_exceptions.last().map(|(_, handle)| *handle);
        drop(state);
        self.pin_values(&value.into_iter().map(Value::Object).collect::<Vec<_>>())?;
        Ok(value)
    }
    pub fn enter_exception(&self, handle: ObjectHandle) -> RuntimeResult<ActiveExceptionGuard> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        if !matches!(state.slots[index].object, Some(Object::Exception { .. })) {
            return Err(RuntimeError::TypeError("expected exception".into()));
        }
        let token = state.next_root;
        state.next_root = token
            .checked_add(1)
            .expect("exception scope identity exhausted");
        state.active_exceptions.push((token, handle));
        state.pending_errors.remove(&handle);
        Ok(ActiveExceptionGuard {
            state: Rc::downgrade(&self.state),
            token,
        })
    }
    pub fn set_exception_links(
        &self,
        handle: ObjectHandle,
        cause: Option<ObjectHandle>,
        context: Option<ObjectHandle>,
        suppress_context: bool,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        for linked in cause.iter().chain(context.iter()) {
            let index = state.validate_handle(*linked)?;
            if !matches!(state.slots[index].object, Some(Object::Exception { .. })) {
                return Err(RuntimeError::TypeError(
                    "exception cause/context must be an exception or None".into(),
                ));
            }
        }
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Exception { info, .. } => {
                info.cause = cause;
                info.context = context;
                info.suppress_context = suppress_context;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected exception".into())),
        }
    }
    pub fn set_exception_traceback(
        &self,
        handle: ObjectHandle,
        traceback: Option<ObjectHandle>,
    ) -> RuntimeResult<()> {
        if let Some(traceback) = traceback {
            if !self.is_traceback(traceback)? {
                return Err(RuntimeError::TypeError(
                    "__traceback__ must be a traceback or None".into(),
                ));
            }
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Exception { info, .. } => {
                info.traceback = traceback;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected exception".into())),
        }
    }
    pub fn set_exception_trace_state(
        &self,
        handle: ObjectHandle,
        trace_state: crate::frames::ExceptionTraceState,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Exception { info, .. } => {
                info.trace_state = trace_state;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected exception".into())),
        }
    }
    pub fn set_exception_arguments(
        &self,
        handle: ObjectHandle,
        arguments: Vec<Value>,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        for value in &arguments {
            state.validate_value(value)?;
        }
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Exception { info, .. } => {
                info.message = match arguments.as_slice() {
                    [Value::Unicode(text)] => text.to_string(),
                    _ => String::new(),
                };
                info.arguments = arguments;
                info.args_tuple = None;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected exception".into())),
        }
    }
    pub fn exception_arguments_tuple(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let _root = self.root(Value::Object(handle))?;
        let info = self.exception_info(handle)?;
        if let Some(tuple) = info.args_tuple {
            return Ok(tuple);
        }
        let tuple = self.tuple(info.arguments)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Exception { info, .. } => {
                info.args_tuple = Some(tuple);
                Ok(tuple)
            }
            _ => Err(RuntimeError::TypeError("expected exception".into())),
        }
    }
    pub fn set_exception_arguments_tuple(
        &self,
        handle: ObjectHandle,
        tuple: ObjectHandle,
    ) -> RuntimeResult<()> {
        let arguments = self.tuple_items(tuple)?;
        self.set_exception_arguments(handle, arguments)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Exception { info, .. } => {
                info.args_tuple = Some(tuple);
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected exception".into())),
        }
    }
    pub fn set_stop_iteration_value(
        &self,
        handle: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        if !self.exception_matches(handle, self.builtin_type(BuiltinType::StopIteration)?)? {
            return Err(RuntimeError::TypeError("expected StopIteration".into()));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Exception { info, .. } => {
                info.value = value;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected exception".into())),
        }
    }
    pub fn new() -> Self {
        let id = NEXT_HEAP
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("heap identity exhausted");
        Self {
            state: Rc::new(RefCell::new(State {
                context_stack: Vec::new(),
                next_context_entry: 1,
                context_missing: None,
                context_operation_depth: 0,
                abc_cache_token: 0,
                abc_depth: 0,
                class_creation_order: Vec::new(),
                atexit: crate::native_atexit::AtexitState::default(),
                id,
                owner: thread::current().id(),
                slots: arena::Arena::new(),
                free: Vec::new(),
                allocations_since_collection: 0,
                activity: None,
                request_profile: None,
                startup_allocations: startup_profile::StartupAllocationProfile::enabled(),
                roots: HashMap::new(),
                next_root: 1,
                call_roots: Vec::new(),
                frames: Vec::new(),
                next_frame: 1,
                source_frame_depth: 0,
                recursion_limit: frames::DEFAULT_RECURSION_LIMIT,
                code_objects: HashMap::new(),
                native_classes: HashMap::new(),
                interned_strings: HashMap::new(),
                annotation_depth: 0,
                type_expression_depth: 0,
                native_hash_depth: 0,
                attribute_depth: 0,
                comprehension_scopes: Vec::new(),
                template_empty_tuple: None,
                no_default: None,
                ellipsis_singleton: None,
                weak_references: HashMap::new(),
                weak_proxies: HashMap::new(),
                exception_groups: HashMap::new(),
                import_errors: HashMap::new(),
                exception_group_reprs: HashSet::new(),
                native_mapping_reprs: HashSet::new(),
                next_weak_reference_order: 1,
                pending_errors: HashSet::new(),
                active_exceptions: Vec::new(),
                module_definitions: HashMap::new(),
                module_cache: None,
                builtin_types: HashMap::new(),
                builtins_dict: None,
                source_intrinsics: [None; crate::SourceIntrinsic::COUNT],
            })),
        }
    }
    pub fn id(&self) -> u64 {
        self.state.borrow().id
    }
    pub(crate) fn register_source_intrinsic(
        &self,
        intrinsic: crate::SourceIntrinsic,
        handle: ObjectHandle,
    ) -> RuntimeResult<()> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(handle)?;
        state.source_intrinsics[intrinsic as usize] = Some(handle);
        Ok(())
    }
    pub(crate) fn is_source_intrinsic(
        &self,
        intrinsic: crate::SourceIntrinsic,
        callable: &Value,
    ) -> RuntimeResult<bool> {
        let Some(handle) = callable.object() else { return Ok(false) };
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        // These identities include the arena generation. A removed builtin can
        // be collected and its slot reused without trusting its replacement.
        Ok(state.source_intrinsics[intrinsic as usize] == Some(handle))
    }
    pub(crate) fn cached_builtin_type(
        &self,
        kind: BuiltinType,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.builtin_types.get(&kind).copied())
    }
    pub(crate) fn cache_builtin_type(
        &self,
        kind: BuiltinType,
        handle: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(handle)? != ObjectKind::Type {
            return Err(RuntimeError::TypeError("builtin class must be type".into()));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        if state
            .builtin_types
            .get(&kind)
            .is_some_and(|existing| *existing != handle)
        {
            return Err(RuntimeError::RuntimeError(
                "canonical builtin class cannot be replaced".into(),
            ));
        }
        state.builtin_types.insert(kind, handle);
        let i=state.validate_handle(handle)?;
        let bases=match state.slots[i].object.as_ref().unwrap(){Object::Type{metadata,..}=>metadata.bases.clone(),_=>Vec::new()};
        let mut inherited_dictionary=false;for base in bases{let index=state.validate_handle(base)?;if let Object::Type{slot_layout,..}=state.slots[index].object.as_ref().unwrap(){inherited_dictionary|=slot_layout.dictionary;}}
        if let Object::Type{slot_layout,..}=state.slots[i].object.as_mut().unwrap(){
            slot_layout.dictionary=inherited_dictionary||matches!(kind,BuiltinType::Type|BuiltinType::ClassMethod|BuiltinType::StaticMethod|BuiltinType::BaseException|BuiltinType::Function|BuiltinType::Module);
            slot_layout.weakrefs=matches!(kind,BuiltinType::Type|BuiltinType::Function|BuiltinType::Module|BuiltinType::GenericAlias|BuiltinType::Set|BuiltinType::FrozenSet);
            if matches!(kind,BuiltinType::Str|BuiltinType::Int|BuiltinType::Bytes|BuiltinType::List|BuiltinType::Dict|BuiltinType::Tuple|BuiltinType::Set|BuiltinType::FrozenSet|BuiltinType::Property|BuiltinType::ClassMethod|BuiltinType::StaticMethod|BuiltinType::BaseException|BuiltinType::Type|BuiltinType::GenericAlias|BuiltinType::ReferenceType){slot_layout.solid_base=Some(handle);}
        }
        Ok(())
    }
    pub(crate) fn cached_builtins_dict(&self) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.builtins_dict)
    }
    pub(crate) fn cache_builtins_dict(&self, handle: ObjectHandle) -> RuntimeResult<()> {
        if self.kind(handle)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError("builtins must be dict".into()));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        if state
            .builtins_dict
            .is_some_and(|existing| existing != handle)
        {
            return Err(RuntimeError::RuntimeError(
                "canonical builtins dictionary cannot be replaced".into(),
            ));
        }
        state.builtins_dict = Some(handle);
        Ok(())
    }
    pub(crate) fn native_iterator(&self, state: IteratorState) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Iterator(state))
    }
    pub(crate) fn iterator_state(&self, handle: ObjectHandle) -> RuntimeResult<IteratorState> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let iterator = match state.slots[index].object.as_ref().unwrap() {
            Object::Iterator(iterator) => iterator.clone(),
            _ => return Err(RuntimeError::TypeError("expected native iterator".into())),
        };
        drop(state);
        // Callable/sentinel steps root their private captures for that step.
        // Retaining a caller-frame pin would keep both objects alive after
        // exhaustion. Preserve the existing lifetime for all legacy kinds.
        if !matches!(iterator.kind, crate::iterators::IteratorKind::CallableSentinel) {
            self.pin_values(&iterator.source.iter().cloned().collect::<Vec<_>>())?;
        }
        Ok(iterator)
    }
    pub(crate) fn advance_iterator(
        &self,
        handle: ObjectHandle,
        amount: usize,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Iterator(iterator) => {
                if iterator.source.is_some() {
                    iterator.index = iterator.index.checked_add(amount).ok_or_else(|| {
                        RuntimeError::OverflowError("iterator index overflow".into())
                    })?;
                }
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected native iterator".into())),
        }
    }
    pub(crate) fn exhaust_iterator(&self, handle: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Iterator(iterator) => {
                iterator.source = None;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected native iterator".into())),
        }
    }
    pub(crate) fn set_reverse_iterator_cursor(&self, handle: ObjectHandle, cursor: usize) -> RuntimeResult<()> {
        let mut state=self.state.try_borrow_mut().map_err(|_|RuntimeError::BorrowConflict)?;
        let index=state.validate_handle(handle)?;
        let Object::Iterator(iterator)=state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected native iterator".into()));
        };
        if iterator.source.is_some(){iterator.index=cursor;}
        Ok(())
    }
    pub fn validate(&self, value: &Value) -> RuntimeResult<()> {
        self.state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?
            .validate_value(value)
    }
    pub fn root(&self, value: Value) -> RuntimeResult<RootGuard> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_value(&value)?;
        let id = state.next_root;
        state.next_root = id
            .checked_add(1)
            .ok_or(RuntimeError::Unsupported("root identity exhausted"))?;
        state.record_request_profile(|m| {
            m.root_registrations += 1;
            m.object_roots += u64::from(value.object().is_some());
        });
        state.roots.insert(id, value);
        if let Some(activity) = &mut state.activity {
            activity.root_registrations = activity.root_registrations.saturating_add(1);
        }
        Ok(RootGuard {
            state: Rc::downgrade(&self.state),
            id,
            active: true,
        })
    }
    /// Protect an arena handle while the caller holds the owned value.
    /// Scalar values manage their own storage and do not need a tracing root.
    pub fn root_object(&self, value: &Value) -> RuntimeResult<Option<RootGuard>> {
        value
            .object()
            .map(|handle| self.root(Value::Object(handle)))
            .transpose()
    }

    pub(crate) fn protect_call<'a>(
        &self,
        callee: ObjectHandle,
        arguments: impl Iterator<Item = &'a Value>,
    ) -> RuntimeResult<(CallRoots, ObjectKind)> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(callee)?;
        let kind = state.slots[index].object.as_ref().expect("validated handle").kind();
        let start = state.call_roots.len();
        state.call_roots.push(callee);
        // CallArgs owns its scalars. The collector needs only object handles.
        state.extend_call_roots(start, start, arguments)?;
        Ok((CallRoots { state: self.state.clone(), start }, kind))
    }
    pub(crate) fn begin_frame(&self) -> RuntimeResult<FrameGuard> {
        self.begin_frame_with_builtins(self.current_frame_builtins()?)
    }
    /// Run one synchronous host step with temporary tracing pins. Long-lived
    /// native services must end this scope before awaiting external I/O; return
    /// explicit RootGuards for values that must outlive the step. The closure
    /// is called once and cannot retain the private physical FrameGuard.
    pub fn native_host_scope<T>(
        &self,
        action: impl FnOnce(&mut Heap) -> RuntimeResult<T>,
    ) -> RuntimeResult<T> {
        let _frame = self.begin_frame_with_builtins(None)?;
        action(&mut self.clone())
    }
    pub(crate) fn current_frame_builtins(&self) -> RuntimeResult<Option<Value>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.frames.last().and_then(|frame| frame.builtins.clone()))
    }
    pub(crate) fn begin_frame_with_builtins(
        &self,
        builtins: Option<Value>,
    ) -> RuntimeResult<FrameGuard> {
        self.begin_frame_with_annotation_context(builtins, None)
    }
    pub fn current_annotation_context(&self) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let context = state
            .frames
            .last()
            .and_then(|frame| frame.annotation_context);
        drop(state);
        if let Some(context) = context {
            self.pin_values(&[Value::Object(context)])?;
        }
        Ok(context)
    }
    pub(crate) fn begin_frame_with_annotation_context(
        &self,
        builtins: Option<Value>,
        annotation_context: Option<ObjectHandle>,
    ) -> RuntimeResult<FrameGuard> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if let Some(context) = annotation_context {
            state.validate_handle(context)?;
        }
        let id = state.next_frame;
        state.next_frame = id
            .checked_add(1)
            .ok_or(RuntimeError::Unsupported("call frame identity exhausted"))?;
        state.push_frame(Frame {
            callee: None,
            module_snapshot: Value::None,
            id,
            values: builtins.iter().cloned().collect(),
            builtins,
            annotation_context,
            source: None,
            materialized: None,
            request_phase: None,
        });
        Ok(FrameGuard {
            state: Rc::downgrade(&self.state),
            id,
        })
    }
    fn allocate(&self, object: Object) -> RuntimeResult<ObjectHandle> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let mut validated = Ok(());
        object.visit_handles(|handle| {
            if validated.is_ok() {
                validated = state.validate_handle(handle).map(|_| ());
            }
        });
        validated?;
        state.record_startup_allocation(&object);
        let reused = state.free.last().copied();
        let (index, generation) = state.slots.insert(object, reused)?;
        if reused.is_some() {
            state.free.pop();
        }
        let handle = ObjectHandle {
            heap: state.id,
            slot: index,
            generation,
            owner: state.owner,
        };
        state.allocations_since_collection = state.allocations_since_collection.saturating_add(1);
        state.record_request_profile(|m| m.object_allocations += 1);
        if let Some(activity) = &mut state.activity {
            activity.object_allocations = activity.object_allocations.saturating_add(1);
        }
        if let Some(frame) = state.frames.last_mut() {
            frame.values.push(Value::Object(handle));
            state.record_frame_pins(1);
        }
        Ok(handle)
    }
    pub fn list(&self, values: Vec<Value>) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::List(list_subclasses::NativeListInfo {
            values,
            class: None,
            dictionary: None,
            slot_values: Vec::new(),
            sort_mutated: None,
        }))
    }
    pub fn dict(&self) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Dict(Dictionary::default()))
    }
    pub fn module(&self, name: impl Into<String>) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Module {
            name: name.into(),
            attributes: Vec::new(),
            dictionary: None,
            spec: None,
            initialization: crate::ModuleInitialization::Unmanaged,
            initializing_cell: None,
        })
    }
    pub(crate) fn module_definition(
        &self,
        name: &str,
    ) -> RuntimeResult<Option<crate::modules::RegisteredModule>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.module_definitions.get(name).cloned())
    }
    pub(crate) fn store_module_definition(
        &self,
        definition: crate::modules::RegisteredModule,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let name = definition.name().to_owned();
        if let Some(existing) = state.module_definitions.get(&name) {
            if definition.unavailable() {
                return Ok(());
            }
            if !existing.unavailable() {
                return Err(RuntimeError::ValueError(format!(
                    "module '{}' already has a native initializer",
                    name
                )));
            }
        }
        state.module_definitions.insert(name, definition);
        Ok(())
    }

    pub(crate) fn registered_module_specs(&self) -> RuntimeResult<Vec<crate::ModuleSpec>> {
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.module_definitions.values().filter_map(|definition| match definition {
            crate::modules::RegisteredModule::Native { spec, .. } => Some(spec.clone()),
            crate::modules::RegisteredModule::Unavailable { .. } => None,
        }).collect())
    }
    pub(crate) fn module_cache_handle(&self) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.module_cache)
    }
    pub(crate) fn store_module_cache(&self, handle: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        if !matches!(state.slots[index].object, Some(Object::Dict(_))) {
            return Err(RuntimeError::TypeError(
                "module cache must be a dictionary".into(),
            ));
        }
        if state
            .module_cache
            .is_some_and(|existing| existing != handle)
        {
            return Err(RuntimeError::ValueError(
                "module cache is already installed".into(),
            ));
        }
        state.module_cache = Some(handle);
        Ok(())
    }
    pub(crate) fn configure_module(
        &self,
        handle: ObjectHandle,
        metadata: crate::ModuleSpec,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Module {
                spec,
                initialization,
                ..
            } => {
                *spec = Some(metadata);
                *initialization = crate::ModuleInitialization::Initializing;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected module".into())),
        }
    }
    pub fn module_spec(&self, handle: ObjectHandle) -> RuntimeResult<Option<crate::ModuleSpec>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::Module { spec, .. } => Ok(spec.clone()),
            _ => Err(RuntimeError::TypeError("expected module".into())),
        }
    }
    pub fn module_initialization(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::ModuleInitialization> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::Module { initialization, .. } => Ok(*initialization),
            _ => Err(RuntimeError::TypeError("expected module".into())),
        }
    }
    pub(crate) fn set_module_initialization(
        &self,
        handle: ObjectHandle,
        value: crate::ModuleInitialization,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let cell = match state.slots[index].object.as_mut().unwrap() {
            Object::Module {
                initialization,
                initializing_cell,
                ..
            } => {
                *initialization = value;
                *initializing_cell
            }
            _ => return Err(RuntimeError::TypeError("expected module".into())),
        };
        drop(state);
        if let Some(cell) = cell {
            self.list_set(
                cell,
                0,
                Value::Bool(value == crate::ModuleInitialization::Initializing),
            )?;
        }
        Ok(())
    }
    /// The spec and owning module share this flag without making the spec keep
    /// an old module alive after a failed import and cache removal.
    pub(crate) fn module_initializing_cell(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let initial = match state.slots[index].object.as_ref().unwrap() {
            Object::Module {
                initializing_cell: Some(cell),
                ..
            } => return Ok(*cell),
            Object::Module { initialization, .. } => {
                *initialization == crate::ModuleInitialization::Initializing
            }
            _ => return Err(RuntimeError::TypeError("expected module".into())),
        };
        drop(state);
        let cell = self.list(vec![Value::Bool(initial)])?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Module {
                initializing_cell, ..
            } => {
                *initializing_cell = Some(cell);
                Ok(cell)
            }
            _ => Err(RuntimeError::TypeError("expected module".into())),
        }
    }
    pub fn type_object(&self, metadata: TypeMetadata) -> RuntimeResult<ObjectHandle> {
        let mut native_layout=None;
        for base in &metadata.bases{for kind in [BuiltinType::ClassMethod,BuiltinType::StaticMethod,BuiltinType::Property,BuiltinType::Dict,BuiltinType::Tuple,BuiltinType::List,BuiltinType::ReferenceType,BuiltinType::Float,BuiltinType::Set,BuiltinType::FrozenSet]{if let Some(canonical)=self.cached_builtin_type(kind)?{if self.is_subclass(*base,canonical)?{if native_layout.is_some_and(|previous|previous!=kind){return Err(RuntimeError::TypeError("multiple bases have instance lay-out conflict".into()));}native_layout=Some(kind);}}}}
        if native_layout == Some(BuiltinType::Float) {
            for family in [BuiltinType::Int, BuiltinType::Str, BuiltinType::Bytes, BuiltinType::Complex,
                           BuiltinType::BaseException, BuiltinType::Module] {
                if let Some(layout_base) = self.cached_builtin_type(family)? {
                    for base in &metadata.bases {
                        if self.is_subclass(*base, layout_base)? {
                            return Err(RuntimeError::TypeError("multiple bases have instance lay-out conflict".into()));
                        }
                    }
                }
            }
        }
        for base in &metadata.bases {
            if self.cached_builtin_type(BuiltinType::Deque)? == Some(*base) {
                return Err(RuntimeError::Unsupported("deque subclass storage is not implemented"));
            }
            if self.cached_builtin_type(BuiltinType::MemoryView)? == Some(*base) {
                return Err(RuntimeError::TypeError("type 'memoryview' is not an acceptable base type".into()));
            }
            if self.cached_builtin_type(BuiltinType::Slice)? == Some(*base) {
                return Err(RuntimeError::TypeError("type 'slice' is not an acceptable base type".into()));
            }
            if self.cached_builtin_type(BuiltinType::ArrayIterator)? == Some(*base) {
                return Err(RuntimeError::TypeError("type 'array.arrayiterator' is not an acceptable base type".into()));
            }
            if self.cached_builtin_type(BuiltinType::ItertoolsTee)? == Some(*base) {
                return Err(RuntimeError::TypeError("type 'itertools._tee' is not an acceptable base type".into()));
            }
            if self.cached_builtin_type(BuiltinType::ItertoolsGrouper)? == Some(*base) {
                return Err(RuntimeError::TypeError("type 'itertools._grouper' is not an acceptable base type".into()));
            }
            if self.cached_native_class("_abc._abc_data")?==Some(*base) {return Err(RuntimeError::TypeError("type '_abc._abc_data' is not an acceptable base type".into()));}
            #[cfg(target_os = "linux")]
            for name in ZLIB_STREAM_CLASSES {
                if self.cached_native_class(name)? == Some(*base) {
                    return Err(RuntimeError::TypeError(format!("type '{name}' is not an acceptable base type")));
                }
            }
            for name in [
                "_thread._ExceptHookArgs",
                crate::native_sys_hash_info::CLASS,
                crate::native_sys_float_info::CLASS,
                crate::native_tokenize::CLASS,
            ] {
                if self.cached_native_class(name)? == Some(*base) {
                    return Err(RuntimeError::TypeError(format!("type '{name}' is not an acceptable base type")));
                }
            }
            for kind in [
                BuiltinType::TypeVar,
                BuiltinType::TypeAliasType,
                BuiltinType::ParamSpec,
                BuiltinType::TypeVarTuple,
                BuiltinType::ParamSpecArgs,
                BuiltinType::ParamSpecKwargs,
                BuiltinType::NoDefaultType,
                BuiltinType::ConstEvaluator,
            ] {
                if self.cached_builtin_type(kind)? == Some(*base) {
                    return Err(RuntimeError::TypeError(format!(
                        "type '{}' is not an acceptable base type",
                        kind.name()
                    )));
                }
            }
            if self.cached_builtin_type(BuiltinType::StatResult)? == Some(*base) {
                return Err(RuntimeError::TypeError(
                    "type 'os.stat_result' is not an acceptable base type".into(),
                ));
            }
            if self.cached_builtin_type(BuiltinType::TimeStruct)? == Some(*base) {
                return Err(RuntimeError::TypeError("type 'time.struct_time' is not an acceptable base type".into()));
            }
            if self.cached_builtin_type(BuiltinType::SysFlags)? == Some(*base) {
                return Err(RuntimeError::TypeError("type 'sys.flags' is not an acceptable base type".into()));
            }
            for kind in [BuiltinType::Range,BuiltinType::RangeIterator,BuiltinType::LongRangeIterator] {
                if self.cached_builtin_type(kind)? == Some(*base) {
                    return Err(RuntimeError::TypeError(format!("type '{}' is not an acceptable base type",kind.name())));
                }
            }
            if self.cached_builtin_type(BuiltinType::EllipsisType)? == Some(*base) {
                return Err(RuntimeError::TypeError(
                    "type 'ellipsis' is not an acceptable base type".into(),
                ));
            }
            for kind in [
                BuiltinType::Coroutine,
                BuiltinType::CoroutineWrapper,
                BuiltinType::AsyncGenerator,
                BuiltinType::AsyncGeneratorASend,
                BuiltinType::AsyncGeneratorAThrow,
                BuiltinType::AnextAwaitable,
            ] {
                if self.cached_builtin_type(kind)? == Some(*base) {
                    return Err(RuntimeError::TypeError(format!(
                        "type '{}' is not an acceptable base type",
                        kind.name()
                    )));
                }
            }
            for kind in [
                BuiltinType::Method,
                BuiltinType::MethodDescriptor,
                BuiltinType::GetSetDescriptor,
                BuiltinType::MemberDescriptor,
                BuiltinType::ClassMethodDescriptor,
                BuiltinType::WrapperDescriptor,
                BuiltinType::MethodWrapper,
            ] {
                if self.cached_builtin_type(kind)? == Some(*base) {
                    return Err(RuntimeError::TypeError(format!(
                        "type '{}' is not an acceptable base type",
                        kind.name()
                    )));
                }
            }
            for (kind, label) in [
                (BuiltinType::Union, "typing.Union"),
                (BuiltinType::GenericAliasIterator, "generic_alias_iterator"),
                (BuiltinType::FormatterIterator, "formatteriterator"),
                (BuiltinType::FormatterFieldNameIterator, "fieldnameiterator"),
            ] {
                if self.cached_builtin_type(kind)? == Some(*base) {
                    return Err(RuntimeError::TypeError(format!(
                        "type '{label}' is not an acceptable base type"
                    )));
                }
            }
            if self.cached_builtin_type(BuiltinType::SetIterator)? == Some(*base) {
                return Err(RuntimeError::TypeError(
                    "type 'set_iterator' is not an acceptable base type".into(),
                ));
            }
            for kind in [BuiltinType::ProxyType,BuiltinType::CallableProxyType] {if self.cached_builtin_type(kind)?==Some(*base){return Err(RuntimeError::TypeError(format!("type 'weakref.{}' is not an acceptable base type",kind.name())));}}
            if self.cached_builtin_type(BuiltinType::ThreadLock)?==Some(*base){return Err(RuntimeError::TypeError("type '_thread.lock' is not an acceptable base type".into()));}
            for (kind,name) in [(BuiltinType::RegexPattern,"re.Pattern"),(BuiltinType::RegexMatch,"re.Match")] {if self.cached_builtin_type(kind)?==Some(*base){return Err(RuntimeError::TypeError(format!("type '{name}' is not an acceptable base type")));}}
            if self.cached_builtin_type(BuiltinType::ThreadRLock)?==Some(*base){return Err(RuntimeError::Unsupported("native RLock subtype layouts are not implemented"));}
            for kind in [BuiltinType::DictKeys,BuiltinType::DictValues,BuiltinType::DictItems,BuiltinType::DictKeyIterator,BuiltinType::DictValueIterator,BuiltinType::DictItemIterator,BuiltinType::DictReverseKeyIterator,BuiltinType::DictReverseValueIterator,BuiltinType::DictReverseItemIterator] {
                if self.cached_builtin_type(kind)?==Some(*base) {return Err(RuntimeError::TypeError(format!("type '{}' is not an acceptable base type",kind.name())));}
            }
            if self.cached_builtin_type(BuiltinType::Generator)? == Some(*base) {
                return Err(RuntimeError::TypeError(
                    "type 'generator' is not an acceptable base type".into(),
                ));
            }
            if self.cached_builtin_type(BuiltinType::MappingProxy)? == Some(*base) {
                return Err(RuntimeError::TypeError(
                    "type 'mappingproxy' is not an acceptable base type".into(),
                ));
            }
            if self.cached_builtin_type(BuiltinType::Super)? == Some(*base) {
                return Err(RuntimeError::Unsupported(
                    "subclassing the native super layout is not implemented",
                ));
            }
            if self.kind(*base)? != ObjectKind::Type {
                return Err(RuntimeError::TypeError("base must be type".into()));
            }
            for kind in [
                BuiltinType::Template,
                BuiltinType::Interpolation,
                BuiltinType::TemplateIter,
            ] {
                if self.cached_builtin_type(kind)? == Some(*base) {
                    return Err(RuntimeError::TypeError(format!(
                        "type 'string.templatelib.{}' is not an acceptable base type",
                        kind.name()
                    )));
                }
            }
        }
        let mro = self.c3_bases(&metadata.bases)?;
        let pattern_flags = self.inherited_pattern_flags(&mro)?;
        let mut slot_layout=slots::NativeSlotLayout::default();
        for base in &metadata.bases{let inherited=self.type_slot_layout(*base)?;self.merge_slot_solid_base(&mut slot_layout,inherited.solid_base)?;if inherited.entries.starts_with(&slot_layout.entries){slot_layout.entries=inherited.entries;}else if !slot_layout.entries.starts_with(&inherited.entries){return Err(RuntimeError::TypeError("multiple bases have instance lay-out conflict".into()));}}
        let class=self.allocate(Object::Type {
            slot_layout,
            instance_dict_descriptor_removed: false,
            pattern_flags,
            is_abstract: false,
            qualname: metadata.name.clone(),
            metadata,
            attributes: Vec::new(),
            dictionary: None,
            mro,
            mro_tuple: None,
            metaclass: None,
        })?;
        self.state.try_borrow_mut().map_err(|_|RuntimeError::BorrowConflict)?.class_creation_order.push(class);
        Ok(class)
    }
    pub fn instance(&self, class: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        if let Some(base) = self.cached_native_class(crate::native_array::CLASS)? {
            if self.is_subclass(class, base)? {
                let name = self.type_metadata(class)?.name;
                return Err(RuntimeError::TypeError(format!("object.__new__({name}) is not safe, use {name}.__new__()")));
            }
        }
        #[cfg(target_os = "linux")]
        for name in ZLIB_STREAM_CLASSES {
            if self.cached_native_class(name)? == Some(class) {
                let message = if name == "zlib._ZlibDecompressor" {
                    format!("object.__new__({name}) is not safe, use {name}.__new__()")
                } else {
                    format!("cannot create '{name}' instances")
                };
                return Err(RuntimeError::TypeError(message));
            }
        }
        if let Some(bytes) = self.cached_builtin_type(BuiltinType::Bytes)? {
            if self.is_subclass(class, bytes)? {
                let name = self.type_metadata(class)?.name;
                return Err(RuntimeError::TypeError(format!("object.__new__({name}) is not safe, use {name}.__new__()")));
            }
        }
        if let Some(reference) = self.cached_builtin_type(BuiltinType::ReferenceType)? {
            if self.is_subclass(class, reference)? {
                let name = self.type_metadata(class)?.name;
                return Err(RuntimeError::TypeError(format!("object.__new__({name}) is not safe, use {name}.__new__()")));
            }
        }
        if self.cached_builtin_type(BuiltinType::Deque)? == Some(class) {
            return Err(RuntimeError::TypeError("object.__new__(collections.deque) is not safe, use collections.deque.__new__()".into()));
        }
        if self.cached_builtin_type(BuiltinType::Slice)? == Some(class) {
            return Err(RuntimeError::TypeError("object.__new__(slice) is not safe, use slice.__new__()".into()));
        }
        if let Some(base) = self.cached_builtin_type(BuiltinType::ByteArray)? {
            if self.is_subclass(class, base)? {
                return Err(RuntimeError::Unsupported("bytearray instances require the native buffer constructor"));
            }
        }
        if let Some(kind) = self.cached_builtin_kind(class)? {
            if crate::iterator_types::concrete_iterator_type(kind) {
                return Err(RuntimeError::TypeError(format!("object.__new__({}) is not safe, use {}.__new__()",kind.name(),kind.name())));
            }
        }
        if let Some(integer)=self.cached_builtin_type(BuiltinType::Int)?{if self.is_subclass(class,integer)?{return Err(RuntimeError::Unsupported("native int values require their actual constructor"));}}
        if let Some(complex) = self.cached_builtin_type(BuiltinType::Complex)? {
            if self.is_subclass(class, complex)? {
                let name = self.type_metadata(class)?.name;
                return Err(RuntimeError::TypeError(format!("object.__new__({name}) is not safe, use {name}.__new__()")));
            }
        }
        if let Some(float) = self.cached_builtin_type(BuiltinType::Float)? {
            if self.is_subclass(class, float)? {
                let name = self.type_metadata(class)?.name;
                return Err(RuntimeError::TypeError(format!("object.__new__({name}) is not safe, use {name}.__new__()")));
            }
        }
        if let Some(string)=self.cached_builtin_type(BuiltinType::Str)?{if self.is_subclass(class,string)?{return Err(RuntimeError::Unsupported("native Unicode values require their actual constructor"));}}
        for kind in [
            BuiltinType::TypeVar,
            BuiltinType::TypeAliasType,
            BuiltinType::ParamSpec,
            BuiltinType::TypeVarTuple,
            BuiltinType::ParamSpecArgs,
            BuiltinType::ParamSpecKwargs,
            BuiltinType::NoDefaultType,
            BuiltinType::ConstEvaluator,
        ] {
            if self.cached_builtin_type(kind)? == Some(class) {
                return Err(RuntimeError::Unsupported(
                    "native typing values require their actual constructors",
                ));
            }
        }
        if self.cached_builtin_type(BuiltinType::StatResult)? == Some(class) {
            return Err(RuntimeError::Unsupported(
                "stat_result requires its actual native layout",
            ));
        }
        if self.cached_builtin_type(BuiltinType::TimeStruct)? == Some(class) {
            return Err(RuntimeError::Unsupported("time.struct_time requires its actual constructor"));
        }
        if self.cached_builtin_type(BuiltinType::SysFlags)? == Some(class) {
            return Err(RuntimeError::TypeError("cannot create 'sys.flags' instances".into()));
        }
        for kind in [BuiltinType::Range,BuiltinType::RangeIterator,BuiltinType::LongRangeIterator] {
            if self.cached_builtin_type(kind)?==Some(class) {
                return Err(RuntimeError::TypeError(format!("object.__new__({}) is not safe, use {}.__new__()",kind.name(),kind.name())));
            }
        }
        for kind in [
            BuiltinType::GenericAlias,
            BuiltinType::Union,
            BuiltinType::GenericAliasIterator,
        ] {
            if self.cached_builtin_type(kind)? == Some(class) {
                return Err(RuntimeError::TypeError(
                    "native type expressions require their actual constructors".into(),
                ));
            }
        }
        if self.cached_native_class("annotationlib.ForwardRef")? == Some(class) {
            return Err(RuntimeError::Unsupported(
                "ForwardRef requires its actual native constructor",
            ));
        }
        if let Some(base) = self.cached_native_class("enum.IntEnum")? {
            if self.is_subclass(class, base)? {
                return Err(RuntimeError::Unsupported(
                    "native IntEnum members require the actual enum factory",
                ));
            }
        }
        if self.cached_builtin_type(BuiltinType::EllipsisType)? == Some(class) {
            return Err(RuntimeError::TypeError(
                "native ellipsis requires its actual constructor".into(),
            ));
        }
        for kind in [
            BuiltinType::Coroutine,
            BuiltinType::CoroutineWrapper,
            BuiltinType::AsyncGenerator,
            BuiltinType::AsyncGeneratorASend,
            BuiltinType::AsyncGeneratorAThrow,
            BuiltinType::AnextAwaitable,
        ] {
            if self.cached_builtin_type(kind)? == Some(class) {
                return Err(RuntimeError::TypeError(
                    "native coroutines require their actual factory".into(),
                ));
            }
        }
        if [
            BuiltinType::MethodDescriptor,
            BuiltinType::GetSetDescriptor,
            BuiltinType::ThreadLock,
            BuiltinType::ThreadRLock,
            BuiltinType::Enumerate,
            BuiltinType::Map,
            BuiltinType::Zip,
            BuiltinType::Filter,
            BuiltinType::RegexPattern,
            BuiltinType::RegexMatch,
            BuiltinType::MemberDescriptor,
            BuiltinType::ClassMethodDescriptor,
            BuiltinType::WrapperDescriptor,
            BuiltinType::MethodWrapper,
        ]
        .into_iter()
        .any(|kind| self.cached_builtin_type(kind).ok().flatten() == Some(class))
        {
            return Err(RuntimeError::TypeError(
                "native method descriptor requires its actual constructor".into(),
            ));
        }
        for kind in [
            BuiltinType::Set,
            BuiltinType::FrozenSet,
            BuiltinType::SetIterator,
        ] {
            if self.cached_builtin_type(kind)?.map(|base| self.is_subclass(class, base)).transpose()?.unwrap_or(false) {
                return Err(RuntimeError::TypeError(
                    "native set values require their actual constructor".into(),
                ));
            }
        }
        for kind in [BuiltinType::DictKeys,BuiltinType::DictValues,BuiltinType::DictItems,BuiltinType::DictKeyIterator,BuiltinType::DictValueIterator,BuiltinType::DictItemIterator,BuiltinType::DictReverseKeyIterator,BuiltinType::DictReverseValueIterator,BuiltinType::DictReverseItemIterator] {
            if self.cached_builtin_type(kind)?==Some(class) {return Err(RuntimeError::TypeError("native dictionary views and iterators require their actual factory".into()));}
        }
        for kind in [BuiltinType::ItertoolsCount,BuiltinType::ItertoolsRepeat,BuiltinType::ItertoolsCycle,BuiltinType::ItertoolsChain,BuiltinType::ItertoolsIslice,BuiltinType::ItertoolsStarmap,BuiltinType::ItertoolsFilterFalse,BuiltinType::ItertoolsBatched,BuiltinType::ItertoolsZipLongest,BuiltinType::ItertoolsPermutations,BuiltinType::ItertoolsProduct,BuiltinType::ItertoolsAccumulate,BuiltinType::ItertoolsTee,BuiltinType::ItertoolsGroupBy,BuiltinType::ItertoolsGrouper]{if let Some(base)=self.cached_builtin_type(kind)?{if self.is_subclass(class,base)?{return Err(RuntimeError::TypeError("native itertools values require their actual constructor".into()));}}}
        for kind in [BuiltinType::ProxyType,BuiltinType::CallableProxyType] {
            if self.cached_builtin_type(kind)?==Some(class) {return Err(RuntimeError::TypeError("native weak proxies require their actual factory".into()));}
        }
        if self.cached_builtin_type(BuiltinType::Generator)? == Some(class) {
            return Err(RuntimeError::TypeError(
                "native generators require their actual factory".into(),
            ));
        }
        if self.cached_builtin_type(BuiltinType::MappingProxy)? == Some(class) {
            return Err(RuntimeError::TypeError(
                "native mappingproxy requires its actual constructor".into(),
            ));
        }
        if self.kind(class)? != ObjectKind::Type {
            return Err(RuntimeError::TypeError(
                "instance class must be type".into(),
            ));
        }
        for kind in [BuiltinType::ClassMethod,BuiltinType::StaticMethod,BuiltinType::Property,BuiltinType::Dict,BuiltinType::Tuple,BuiltinType::List,BuiltinType::GenericAlias]{if let Some(base)=self.cached_builtin_type(kind)?{if self.is_subclass(class,base)?{return Err(RuntimeError::TypeError(format!("native {} requires its actual constructor",kind.name())));}}}
        if [
            BuiltinType::Template,
            BuiltinType::Interpolation,
            BuiltinType::TemplateIter,
        ]
        .into_iter()
        .any(|kind| self.cached_builtin_type(kind).ok().flatten() == Some(class))
        {
            return Err(RuntimeError::TypeError(
                "native template values require their actual constructor".into(),
            ));
        }
        self.allocate_instance_payload(class, None)
    }
    pub fn function(&self, function: NativeFunction) -> RuntimeResult<ObjectHandle> {
        self.allocate_function(function, false, None, None)
    }
    pub fn kind(&self, handle: ObjectHandle) -> RuntimeResult<ObjectKind> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        Ok(state.slots[index].object.as_ref().unwrap().kind())
    }
    pub fn list_items(&self, handle: ObjectHandle) -> RuntimeResult<Vec<Value>> {
        self.sequence_snapshot(handle, true)
    }
    pub(crate) fn list_insert_at(&self, handle: ObjectHandle, index: usize, value: Value) -> RuntimeResult<()> {
        self.validate(&value)?;
        self.mutate_list_values(handle, |list| {
            list.values.insert(index.min(list.values.len()), value);
            if let Some(mutated) = &mut list.sort_mutated { *mutated = true; }
        })
    }
    pub(crate) fn list_remove_at(&self, handle: ObjectHandle, index: usize) -> RuntimeResult<Option<Value>> {
        let value = self.mutate_list_values(handle, |list| {
            if index >= list.values.len() { return None; }
            if let Some(mutated) = &mut list.sort_mutated { *mutated = true; }
            Some(list.values.remove(index))
        })?;
        if let Some(handle) = value.as_ref().and_then(Value::object) {
            self.pin_values(&[Value::Object(handle)])?;
        }
        Ok(value)
    }
    pub(crate) fn list_reverse_in_place(&self, handle: ObjectHandle) -> RuntimeResult<()> {
        self.mutate_list_values(handle, |list| {
            list.values.reverse();
            if let Some(mutated) = &mut list.sort_mutated { *mutated |= !list.values.is_empty(); }
        })
    }
    fn mutate_list_values<T>(&self, handle: ObjectHandle, change: impl FnOnce(&mut list_subclasses::NativeListInfo) -> T) -> RuntimeResult<T> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Some(Object::List(list)) = state.slots[index].object.as_mut() else {
            return Err(RuntimeError::TypeError("expected list".into()));
        };
        Ok(change(list))
    }
    pub fn list_replace(&self, handle: ObjectHandle, replacement: Vec<Value>) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        for value in &replacement {
            state.validate_value(value)?;
        }
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::List(info) => {
                if let Some(mutated) = &mut info.sort_mutated {
                    *mutated |= !info.values.is_empty() || !replacement.is_empty();
                }
                info.values = replacement;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected list".into())),
        }
    }
    pub fn list_append(&self, handle: ObjectHandle, value: Value) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_value(&value)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::List(info) => {
                info.values.push(value);
                if let Some(mutated) = &mut info.sort_mutated {
                    *mutated = true;
                }
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected list".into())),
        }
    }
    pub fn list_set(&self, handle: ObjectHandle, index: usize, value: Value) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_value(&value)?;
        let slot = state.validate_handle(handle)?;
        match state.slots[slot].object.as_mut().unwrap() {
            Object::List(info) => {
                let target = info.values.get_mut(index).ok_or_else(|| {
                    RuntimeError::IndexError("list assignment index out of range".into())
                })?;
                *target = value;
                if let Some(mutated) = &mut info.sort_mutated {
                    *mutated = true;
                }
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected list".into())),
        }
    }
    pub(crate) fn begin_list_sort(&self, handle: ObjectHandle) -> RuntimeResult<(Vec<Value>, Option<bool>)> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::List(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected list".into()));
        };
        let previous = info.sort_mutated.replace(false);
        Ok((std::mem::take(&mut info.values), previous))
    }

    pub(crate) fn finish_list_sort(
        &self,
        handle: ObjectHandle,
        previous: Option<bool>,
        values: Vec<Value>,
    ) -> RuntimeResult<bool> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        for value in &values {
            state.validate_value(value)?;
        }
        let index = state.validate_handle(handle)?;
        let Object::List(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected list".into()));
        };
        let mutated = std::mem::replace(&mut info.sort_mutated, previous).unwrap_or(false);
        info.values = values;
        Ok(mutated)
    }
    fn key(&self, key: &Value) -> RuntimeResult<()> {
        self.validate(key)?;
        if let Value::Float(f) = key {
            if f.is_nan() {
                return Err(RuntimeError::Unsupported(
                    "NaN dictionary key identity requires boxed float objects",
                ));
            }
        }
        if let Value::Object(handle) = key {
            match self.kind(*handle)? {
                ObjectKind::ParamSpecProjection => {
                    return Err(RuntimeError::Unhashable(
                        if self.param_spec_projection_info(*handle)?.kwargs {
                            "ParamSpecKwargs"
                        } else {
                            "ParamSpecArgs"
                        },
                    ));
                }
                ObjectKind::Context => return Err(RuntimeError::Unhashable("_contextvars.Context")),
                ObjectKind::ContextToken => return Err(RuntimeError::Unhashable("_contextvars.Token")),
                ObjectKind::List => return Err(RuntimeError::Unhashable("list")),
                ObjectKind::ByteArray => return Err(RuntimeError::Unhashable("bytearray")),
                ObjectKind::Deque => return Err(RuntimeError::Unhashable("collections.deque")),
                ObjectKind::MemoryView => return Err(RuntimeError::Unsupported("memoryview hash keys are not implemented")),
                ObjectKind::Slice => return Err(RuntimeError::Unsupported("structural slice keys are not implemented")),
                ObjectKind::Set => return Err(RuntimeError::Unhashable("set")),
                ObjectKind::FrozenSet => {
                    return Err(RuntimeError::Unsupported(
                        "frozenset key recursive hashing is not implemented",
                    ));
                }
                ObjectKind::Dict => return Err(RuntimeError::Unhashable("dict")),
                ObjectKind::DictKeys | ObjectKind::DictItems=>{
                    let name=if self.kind(*handle)?==ObjectKind::DictKeys {"dict_keys"}else{"dict_items"};
                    return Err(RuntimeError::TypeError(format!("cannot use '{name}' as a dict key (unhashable type: '{name}')")));
                }
                ObjectKind::MappingProxy => return Err(RuntimeError::Unhashable("dict")),
                ObjectKind::Cell => {
                    return Err(RuntimeError::TypeError(
                        "cannot use 'cell' as a dict key (unhashable type: 'cell')".into(),
                    ));
                }
                ObjectKind::AnnotationSymbol => {
                    return Err(RuntimeError::Unsupported(
                        "annotation stringifier hashing is not implemented",
                    ));
                }
                ObjectKind::ForwardRef => {
                    return Err(RuntimeError::Unsupported(
                        "structural ForwardRef hashing is not implemented",
                    ));
                }
                ObjectKind::WeakReference => { self.weak_reference_dictionary_hash(*handle)?; }
                ObjectKind::WeakProxy => {let name=if self.weak_proxy_info(*handle)?.callable{"weakref.CallableProxyType"}else{"weakref.ProxyType"};return Err(RuntimeError::TypeError(format!("cannot use '{name}' as a dict key (unhashable type: '{name}')")));}
                ObjectKind::GenericAlias => {
                    return Err(RuntimeError::Unsupported(
                        "native type-expression structural hashing is not implemented",
                    ));
                }
                ObjectKind::Tuple => {
                    return Err(RuntimeError::Unsupported(
                        "tuple key recursive hashing is not implemented",
                    ));
                }
                ObjectKind::Range => return Err(RuntimeError::Unsupported("range structural hashing is not implemented")),
                _ => {}
            }
        }
        Ok(())
    }
    pub(crate) fn canonical_dictionary_key(&self, key: &Value) -> RuntimeResult<CanonicalDictionaryKey> {
        if let Some(handle) = key.object() {
            if self.kind(handle)? == ObjectKind::Instance {
                if let Some(bytes) = self.bytes_dictionary_key(handle)? {
                    return Ok(CanonicalDictionaryKey::Value(bytes));
                }
                if let Some(number) = crate::native_float_numeric::canonical_key(self, key)? {
                    return Ok(CanonicalDictionaryKey::Value(number));
                }
            }
            if self.kind(handle)?==ObjectKind::UnicodeSubclass {return self.unicode_dictionary_key(handle).map(CanonicalDictionaryKey::Value);}
            if matches!(self.kind(handle)?, ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct) {
                return self.canonical_tuple_key(handle,"dict key",0);
            }
            if self.kind(handle)? == ObjectKind::Union {
                return self.canonical_python_key(handle, "dict key");
            }
            if self.kind(handle)? == ObjectKind::IntEnumMember {
                return self.int_enum_numeric_key(handle).map(CanonicalDictionaryKey::Value);
            }
            if self.kind(handle)? == ObjectKind::IntSubclass {
                return self.integer_subclass_key(handle).map(CanonicalDictionaryKey::Value);
            }
            if self.kind(handle)? == ObjectKind::FrozenSet {
                return self.frozen_dictionary_key(handle);
            }
            if self.kind(handle)?==ObjectKind::WeakReference {
                let hash=self.weak_reference_dictionary_hash(handle)?;
                let info=self.weak_reference_info(handle)?;
                return Ok(CanonicalDictionaryKey::WeakReference{reference:handle,target:(!info.cleared).then_some(info.target),hash});
            }
            if let Some(key) = crate::native_complex::canonical_key(self, key)? {
                return Ok(key);
            }
        }
        self.key(key)?;
        Ok(CanonicalDictionaryKey::Value(key.clone()))
    }
    pub fn dict_set(&self, handle: ObjectHandle, key: Value, value: Value) -> RuntimeResult<()> {
        let _key_roots = self.root_dictionary_hash_operation(handle, &key, Some(&value))?;
        let canonical = self.canonical_dictionary_key(&key)?;
        self.validate(&value)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Dict(values) => {
                if values.requires_python_lookup(&canonical) {
                    drop(state);
                    return self.dict_set_python_key(handle, key, canonical, value);
                }
                if let Some(index) = values.dictionary_key_position(&canonical) {
                    values.entries[index].1 = value;
                } else {
                    values.insert_key(key, canonical, value)?;
                }
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected dict".into())),
        }
    }
    pub fn dict_get(&self, handle: ObjectHandle, key: &Value) -> RuntimeResult<Option<Value>> {
        let _key_roots = self.root_dictionary_hash_operation(handle, key, None)?;
        let canonical = self.canonical_dictionary_key(key)?;
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let value = match state.slots[index].object.as_ref().unwrap() {
            Object::Dict(values) if values.requires_python_lookup(&canonical) => {
                drop(state);
                return self.dict_get_python_key(handle, key, &canonical);
            }
            Object::Dict(values) => Ok(values
                .dictionary_key_position(&canonical)
                .map(|index| values.entries[index].1.clone())),
            _ => Err(RuntimeError::TypeError("expected dict".into())),
        }?;
        drop(state);
        self.pin_values(value.as_slice())?;
        Ok(value)
    }
    pub fn dict_remove(&self, handle: ObjectHandle, key: &Value) -> RuntimeResult<Option<Value>> {
        let _key_roots = self.root_dictionary_hash_operation(handle, key, None)?;
        let canonical = self.canonical_dictionary_key(key)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let value = match state.slots[index].object.as_mut().unwrap() {
            Object::Dict(values) if values.requires_python_lookup(&canonical) => {
                drop(state);
                return self.dict_remove_python_key(handle, key, &canonical);
            }
            Object::Dict(values) => values
                .dictionary_key_position(&canonical)
                .map(|index| values.remove_dictionary_entry(index).1),
            _ => return Err(RuntimeError::TypeError("expected dict".into())),
        };
        drop(state);
        self.pin_values(value.as_slice())?;
        Ok(value)
    }
    pub(crate) fn dict_len(&self, handle: ObjectHandle) -> RuntimeResult<usize> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::Dict(values) => Ok(values.entries.len()),
            _ => Err(RuntimeError::TypeError("expected dict".into())),
        }
    }
    pub fn dict_items(&self, handle: ObjectHandle) -> RuntimeResult<Vec<(Value, Value)>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let values = match state.slots[index].object.as_ref().unwrap() {
            Object::Dict(values) => {
                state.record_request_profile(|profile| profile.container_snapshot_values += 2 * values.entries.len() as u64);
                Ok(values.entries.clone())
            }
            _ => Err(RuntimeError::TypeError("expected dict".into())),
        }?;
        drop(state);
        self.pin_values(
            &values
                .iter()
                .flat_map(|(k, v)| [k.clone(), v.clone()])
                .collect::<Vec<_>>(),
        )?;
        Ok(values)
    }
    pub(crate) fn dict_iterator_step(
        &self,
        handle: ObjectHandle,
        serial: Option<usize>,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Iterator(iterator) => match &mut iterator.kind {
                crate::iterators::IteratorKind::Dict {
                    remaining, failed, ..
                } => {
                    if let Some(serial) = serial {
                        iterator.index = serial.checked_add(1).ok_or_else(|| {
                            RuntimeError::OverflowError("iterator index overflow".into())
                        })?;
                        *remaining -= 1;
                    } else {
                        *failed = true;
                    }
                    Ok(())
                }
                _ => Err(RuntimeError::TypeError(
                    "expected dictionary iterator".into(),
                )),
            },
            _ => Err(RuntimeError::TypeError("expected native iterator".into())),
        }
    }
    pub fn set_attr(
        &self,
        handle: ObjectHandle,
        name: impl Into<String>,
        value: Value,
    ) -> RuntimeResult<()> {
        // Even an Into<String> implementation may reenter native code. Convert
        // before borrowing the arena, just like callback argument evaluation.
        let name = name.into();
        if self.kind(handle)?==ObjectKind::UnicodeSubclass {let dictionary=self.unicode_subclass_dictionary(handle)?;return self.dict_set(dictionary,Value::from(name),value);}
        if self.kind(handle)?==ObjectKind::IntSubclass && !self.type_has_instance_dictionary(self.instance_class(handle)?)? {return Err(RuntimeError::AttributeMissing{object:handle,name});}
        if self.kind(handle)?==ObjectKind::Dict {if let Some(class)=self.dictionary_native_class(handle)?{if !self.type_has_instance_dictionary(class)?{return Err(RuntimeError::AttributeMissing{object:handle,name});}}}
        if self.kind(handle)?==ObjectKind::Instance && !self.type_has_instance_dictionary(self.instance_class(handle)?)? {
            return Err(RuntimeError::AttributeMissing{object:handle,name});
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_value(&value)?;
        let index = state.validate_handle(handle)?;
        if matches!(
            state.slots[index].object.as_ref().unwrap(),
            Object::Function(_)
        ) {
            drop(state);
            let dictionary = self.function_dictionary(handle)?;
            return self.dict_set(dictionary, Value::from(name), value);
        }
        if let Some(dictionary) = state.slots[index]
            .object
            .as_ref()
            .unwrap()
            .attribute_dictionary()
        {
            drop(state);
            return self.dict_set(dictionary, Value::from(name), value);
        }
        let attributes = match state.slots[index].object.as_mut().unwrap() {
            Object::Instance { attributes, .. }
            | Object::Type { attributes, .. }
            | Object::Module { attributes, .. } => attributes,
            Object::Exception { info, .. } => &mut info.attributes,
            _ => {
                return Err(RuntimeError::TypeError(
                    "object has no attribute storage".into(),
                ));
            }
        };
        if let Some((_, existing)) = attributes.iter_mut().find(|(n, _)| *n == name) {
            *existing = value;
        } else {
            attributes.push((name, value));
        }
        Ok(())
    }
    pub fn get_attr(&self, handle: ObjectHandle, name: &str) -> RuntimeResult<Option<Value>> {
        // Keep the host API's direct access to import failure payloads.
        self.get_attr_storage(handle, name, crate::import_errors::ImportErrorMember::from_name(name))
    }
    pub(crate) fn get_raw_attr(&self, handle: ObjectHandle, name: &str) -> RuntimeResult<Option<Value>> {
        self.get_attr_storage(handle, name, None)
    }
    fn get_attr_storage(
        &self,
        handle: ObjectHandle,
        name: &str,
        import_error_member: Option<crate::import_errors::ImportErrorMember>,
    ) -> RuntimeResult<Option<Value>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        if let Some(member) = import_error_member
            && let Some(fields) = state.import_errors.get(&handle)
        {
            let value = fields.get(member).clone();
            drop(state);
            self.pin_values(std::slice::from_ref(&value))?;
            return Ok(Some(value));
        }
        if let Object::Function(function) = state.slots[index].object.as_ref().unwrap() {
            let dictionary = function.dictionary;
            drop(state);
            return match dictionary {
                Some(dictionary) => self.dict_get(dictionary, &Value::from(name)),
                None => Ok(None),
            };
        }
        if let Some(dictionary) = state.slots[index]
            .object
            .as_ref()
            .unwrap()
            .attribute_dictionary()
        {
            drop(state);
            return self.dict_get(dictionary, &Value::from(name));
        }
        let attributes = match state.slots[index].object.as_ref().unwrap() {
            Object::Instance { attributes, .. }
            | Object::Type { attributes, .. }
            | Object::Module { attributes, .. } => attributes,
            Object::Exception { info, .. } => &info.attributes,
            Object::Dict(info) if info.native_class.is_some() => return Ok(None),
            Object::Tuple(_) => return Ok(None),
            Object::List(_) => return Ok(None),
            Object::IntSubclass(_) => return Ok(None),
            Object::UnicodeSubclass(_) => return Ok(None),
            _ => {
                return Err(RuntimeError::TypeError(
                    "object has no attribute storage".into(),
                ));
            }
        };
        let value = attributes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone());
        drop(state);
        self.pin_values(&value.clone().into_iter().collect::<Vec<_>>())?;
        Ok(value)
    }
    pub(crate) fn pin_values(&self, values: &[Value]) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        for value in values {
            state.validate_value(value)?;
        }
        if let Some(frame) = state.frames.last_mut() {
            frame.values.extend_from_slice(values);
            state.record_frame_pins(values.len());
        }
        Ok(())
    }
    pub fn type_metadata(&self, handle: ObjectHandle) -> RuntimeResult<TypeMetadata> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let metadata = match state.slots[index].object.as_ref().unwrap() {
            Object::Type { metadata, .. } => Ok(metadata.clone()),
            _ => Err(RuntimeError::TypeError("expected type".into())),
        }?;
        drop(state);
        self.pin_values(
            &metadata
                .bases
                .iter()
                .copied()
                .map(Value::Object)
                .collect::<Vec<_>>(),
        )?;
        Ok(metadata)
    }
    pub fn module_name(&self, handle: ObjectHandle) -> RuntimeResult<String> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::Module { name, .. } => Ok(name.clone()),
            _ => Err(RuntimeError::TypeError("expected module".into())),
        }
    }
    pub fn module_attributes(&self, handle: ObjectHandle) -> RuntimeResult<Vec<(String, Value)>> {
        self.module_namespace_items(handle)?
            .into_iter()
            .map(|(key, value)| match key {
                Value::Unicode(key) => Ok((key.to_string(), value)),
                _ => Err(RuntimeError::TypeError(
                    "module namespace contains a non-string key".into(),
                )),
            })
            .collect()
    }
    pub(crate) fn module_namespace_items(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Vec<(Value, Value)>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let values = match state.slots[index].object.as_ref().unwrap() {
            Object::Module {
                dictionary: Some(dictionary),
                ..
            } => {
                let dictionary = *dictionary;
                drop(state);
                return self.dict_items(dictionary);
            }
            Object::Module { attributes, .. } => attributes
                .iter()
                .map(|(name, value)| (Value::from(name.clone()), value.clone()))
                .collect::<Vec<_>>(),
            _ => return Err(RuntimeError::TypeError("expected module".into())),
        };
        drop(state);
        self.pin_values(
            &values
                .iter()
                .map(|(_, value)| value.clone())
                .collect::<Vec<_>>(),
        )?;
        Ok(values)
    }
    /// Materialize the actual module storage once. Subsequent dictionary and
    /// raw-global mutations use this same object; no copy is returned.
    pub fn module_dict(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        self.module_namespace(handle)
    }
    pub fn module_namespace(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let _module = self.root(Value::Object(handle))?;
        let attributes = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(handle)?;
            match state.slots[index].object.as_ref().unwrap() {
                Object::Module {
                    dictionary: Some(dictionary),
                    ..
                } => return Ok(*dictionary),
                Object::Module { attributes, .. } => attributes.clone(),
                _ => return Err(RuntimeError::TypeError("expected module".into())),
            }
        };
        let dictionary = self.dict()?;
        let _dictionary = self.root(Value::Object(dictionary))?;
        for (name, value) in attributes {
            self.dict_set(dictionary, Value::from(name), value)?;
        }
        self.bind_module_namespace(handle, dictionary)?;
        Ok(dictionary)
    }
    /// Native providers can bind an existing canonical namespace, such as the
    /// shared builtin mapping. User-level module.__dict__ remains read-only.
    pub(crate) fn bind_module_namespace(
        &self,
        handle: ObjectHandle,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(dictionary)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "module namespace must be a dict".into(),
            ));
        }
        let _roots = [
            self.root(Value::Object(handle))?,
            self.root(Value::Object(dictionary))?,
        ];
        let attributes = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(handle)?;
            match state.slots[index].object.as_ref().unwrap() {
                Object::Module {
                    dictionary: Some(existing),
                    ..
                } if *existing != dictionary => {
                    return Err(RuntimeError::ValueError(
                        "module namespace is already materialized".into(),
                    ));
                }
                Object::Module { attributes, .. } => attributes.clone(),
                _ => return Err(RuntimeError::TypeError("expected module".into())),
            }
        };
        for (name, value) in attributes {
            let key = Value::from(name);
            if self.dict_get(dictionary, &key)?.is_none() {
                self.dict_set(dictionary, key, value)?;
            }
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Module {
                attributes,
                dictionary: target,
                ..
            } => {
                attributes.clear();
                *target = Some(dictionary);
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected module".into())),
        }
    }
    pub fn function_metadata(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::FunctionMetadata> {
        self.current_function_metadata(handle)
    }
    pub(crate) fn call_native(
        &mut self,
        handle: ObjectHandle,
        arguments: CallArgs,
        call_roots: &CallRoots,
    ) -> RuntimeResult<RootGuard> {
        let setup = self.request_phase(RequestPhase::CompatibilityCall);
        // Heap::call keeps the callee, its environment, and the supplied arguments alive.
        let (function, bound) = self.bind_native_invocation(handle, arguments)?;
        // A callback can replace its defaults while using the previously bound values.
        let roots = {
            let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
            let start = state.call_roots.len();
            state.extend_call_roots(start, call_roots.start, bound.values())?;
            CallRoots { state: self.state.clone(), start }
        };
        let frame = self.begin_frame_with_annotation_context(
            function.builtins,
            function.annotation_context,
        )?;
        self.set_native_frame_callee(handle)?;
        drop(setup);
        let result = match (function.code)(self, function.environment, bound) {
            Ok(value) => value,
            Err(error) => return Err(self.propagate_frame_error(error)),
        };
        let result = self.root(result)?;
        drop(frame);
        drop(roots);
        Ok(result)
    }
    /// Root the previously evaluated callee before any argument expression can collect.
    pub fn call_evaluated(
        &mut self,
        handle: ObjectHandle,
        expressions: Vec<crate::ArgumentExpression>,
    ) -> RuntimeResult<RootGuard> {
        let callee = self.root(Value::Object(handle))?;
        let arguments = crate::RootedCallArgs::evaluate(self, expressions)?;
        let result = arguments.call(self, handle)?;
        drop(arguments);
        drop(callee);
        Ok(result)
    }
    /// Arena storage dimensions for diagnostics without tracing objects.
    pub fn arena_stats(&self) -> RuntimeResult<ArenaStats> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(ArenaStats {
            slots: state.slots.positions.len(),
            capacity: state.slots.entries.capacity(),
            free: state.free.len(),
            slot_bytes: std::mem::size_of::<Slot>(),
        })
    }

    /// Start recording activity from now on. Calling this again retains the counts.
    pub fn enable_activity_counters(&self) -> RuntimeResult<()> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        state.activity.get_or_insert_with(HeapActivity::default);
        Ok(())
    }

    pub fn activity_counters(&self) -> RuntimeResult<Option<HeapActivity>> {
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.activity)
    }

    /// Run the full collector at an owner-thread safepoint after the given
    /// number of allocations since the last sweep. Reusing a slot counts.
    pub fn collect_if_allocated(&self, minimum: usize) -> RuntimeResult<Option<Collection>> {
        {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            if state.allocations_since_collection < minimum {
                return Ok(None);
            }
        }
        self.native_host_scope(|heap| heap.collect()).map(Some)
    }

    pub fn collect(&self) -> RuntimeResult<Collection> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let mut profile = RequestPhaseGuard::enter(state.request_profile.as_ref(), RequestPhase::GcMark);
        state.record_request_profile(|m| m.collections += 1);
        if let Some(activity) = &mut state.activity {
            activity.collection_calls = activity.collection_calls.saturating_add(1);
        }
        let before = state.slots.entries.len();
        state.interned_strings.retain(|_, value| value.strong_count() != 0);
        let mut work = state
            .roots
            .values()
            .chain(state.frames.iter().flat_map(|frame| frame.values.iter()))
            .filter_map(Value::object)
            .collect::<Vec<_>>();
        work.extend(state.call_roots.iter().copied());
        work.extend(state.context_stack.iter().map(|entry| entry.context));
        work.extend(state.context_missing);
        work.extend(state.atexit.entries.iter().flat_map(crate::native_atexit::Entry::edges)
            .filter_map(|value| value.object()));
        work.extend(state.pending_errors.iter().copied());
        work.extend(state.active_exceptions.iter().map(|(_, handle)| *handle));
        work.extend(state.module_cache);
        work.extend(state.builtin_types.values().copied());
        work.extend(state.builtins_dict);
        work.extend(state.code_objects.values().copied());
        work.extend(state.native_classes.values().copied());
        work.extend(state.template_empty_tuple);
        work.extend(state.no_default);
        work.extend(state.ellipsis_singleton);
        work.extend(
            state
                .comprehension_scopes
                .iter()
                .flat_map(|scope| scope.edges())
                .filter_map(|value| value.object()),
        );
        for frame in &state.frames {
            work.extend(frame.annotation_context);
            if let Some(source) = &frame.source {
                work.extend([source.code, source.globals, source.locals]);
            }
            work.extend(frame.materialized);
        }
        // Marks follow packed entries for this sweep. Weak keys compare the
        // generation as well as the logical handle before the arena moves.
        let mut marked = vec![0; before];
        let (mut marked_objects, mut queued_edges) = (0, 0);
        let trace = state.request_profile.is_some();
        while let Some(handle) = work.pop() {
            if handle.heap == state.id && handle.owner == state.owner
                && arena::is_marked(&state.slots.positions, &marked, handle)
            {
                continue;
            }
            let index = state.slots.positions[state.validate_handle(handle)?];
            marked[index] = handle.generation;
            let before_edges = work.len();
            state.slots.entries[index].object.as_ref().unwrap().visit_handles(|edge| work.push(edge));
            if let Some(info) = state.exception_groups.get(&handle) {
                work.extend(info.edges().into_iter().filter_map(|value| value.object()));
            }
            if let Some(fields) = state.import_errors.get(&handle) {
                work.extend(fields.edges().filter_map(Value::object));
            }
            if trace {
                marked_objects += 1;
                queued_edges += (work.len() - before_edges) as u64;
            }
        }
        state.record_request_profile(|m| {
            m.marked_objects += marked_objects;
            m.queued_edges += queued_edges;
        });
        profile.switch(RequestPhase::GcSweep);
        let callbacks = state.clear_dead_weak_references(&marked);
        let State { slots, free, .. } = &mut *state;
        slots.sweep(&marked, free);
        let retained = slots.entries.len();
        let class_order=state.class_creation_order.iter().copied().filter(|handle|state.validate_handle(*handle).is_ok()).collect();
        state.class_creation_order=class_order;
        let groups=std::mem::take(&mut state.exception_groups);
        state.exception_groups=groups.into_iter().filter(|(h,_)|state.validate_handle(*h).is_ok()).collect();
        let import_errors = std::mem::take(&mut state.import_errors);
        state.import_errors = import_errors.into_iter()
            .filter(|(handle, _)| state.validate_handle(*handle).is_ok()).collect();
        let weak = std::mem::take(&mut state.weak_references);
        let live_weak = weak.into_iter().filter(|(target,reference)|state.validate_handle(*target).is_ok()&&state.validate_handle(*reference).is_ok()).collect();
        state.weak_references=live_weak;
        let proxies=std::mem::take(&mut state.weak_proxies);
        state.weak_proxies=proxies.into_iter().filter(|(t,p)|state.validate_handle(*t).is_ok() && state.validate_handle(*p).is_ok()).collect();
        let collection=Collection {
            before,
            retained,
            reclaimed: before - retained,
            roots: state.roots.len() + state.call_roots.len(),
            frames: state.frames.len(),
            pending_errors: state.pending_errors.len(),
        };
        // Clear the pressure accounting before dispatching weakref callbacks
        // so allocations and reentrant collections there are counted normally.
        state.allocations_since_collection = 0;
        drop(state);
        profile.switch(RequestPhase::GcCallbacks);
        self.dispatch_weakref_callbacks(callbacks)?;
        Ok(collection)
    }
}
