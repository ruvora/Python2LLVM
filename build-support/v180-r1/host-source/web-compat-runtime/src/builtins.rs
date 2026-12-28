//! Per-heap canonical native type and exception identities.
//! This is the finite type foundation, not complete CPython builtin behavior.
use crate::{
    BoundCall, FunctionMetadata, Heap, NativeCode, NativeFunction, ObjectHandle, ObjectKind,
    RootGuard, RuntimeError, RuntimeResult, Signature, TypeMetadata, Value,
};
use num_traits::FromPrimitive;
#[path = "builtin_docs.rs"]
mod builtin_docs;
#[path = "native_id.rs"]
mod native_id;
pub(crate) use native_id::native_id_value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuiltinType {
    ItertoolsCount,
    ItertoolsRepeat,
    ItertoolsCycle,
    ItertoolsChain,
    ItertoolsIslice,
    ItertoolsStarmap,
    ItertoolsFilterFalse,
    ItertoolsBatched,
    ItertoolsZipLongest,
    ItertoolsPermutations,
    ItertoolsProduct,
    ItertoolsAccumulate,
    ItertoolsTee,
    ItertoolsGroupBy,
    ItertoolsGrouper,
    ContextVar,
    ContextToken,
    Context,
    TokenMissing,
    ContextKeysIterator,
    ContextValuesIterator,
    ContextItemsIterator,
    ReferenceType,
    ProxyType,
    CallableProxyType,
    TypeVar,
    TypeAliasType,
    ParamSpec,
    TypeVarTuple,
    ParamSpecArgs,
    ParamSpecKwargs,
    Generic,
    NoDefaultType,
    ConstEvaluator,
    Object,
    Type,
    NoneType,
    EllipsisType,
    NotImplementedType,
    Bool,
    Int,
    Float,
    Complex,
    Str,
    Bytes,
    ByteArray,
    MemoryView,
    MemoryIterator,
    Deque,
    DequeIterator,
    DequeReverseIterator,
    Slice,
    ByteArrayIterator,
    ArrayIterator,
    List,
    Tuple,
    StatResult,
    SysFlags,
    TimeStruct,
    Range,
    RangeIterator,
    LongRangeIterator,
    BytesIterator,
    ListIterator,
    ListReverseIterator,
    Reversed,
    TupleIterator,
    StrAsciiIterator,
    StrIterator,
    SequenceIterator,
    CallableIterator,
    FormatterIterator,
    FormatterFieldNameIterator,
    Dict,
    DefaultDict,
    DictKeys,
    DictValues,
    DictItems,
    DictKeyIterator,
    DictValueIterator,
    DictItemIterator,
    DictReverseKeyIterator,
    DictReverseValueIterator,
    DictReverseItemIterator,
    Function,
    Cell,
    ClassMethod,
    StaticMethod,
    BuiltinFunctionOrMethod,
    Code,
    Frame,
    Traceback,
    FrameLocalsProxy,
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
    GenericAliasIterator,
    Union,
    WrapperDescriptor,
    MethodWrapper,
    MappingProxy,
    Super,
    Generator,
    Coroutine,
    CoroutineWrapper,
    AsyncGenerator,
    AsyncGeneratorASend,
    AsyncGeneratorAThrow,
    AnextAwaitable,
    Set,
    FrozenSet,
    SetIterator,
    Property,
    Template,
    Interpolation,
    TemplateIter,
    Method,
    Module,
    BaseException,
    BaseExceptionGroup,
    ExceptionGroup,
    GeneratorExit,
    SystemExit,
    AssertionError,
    Exception,
    EOFError,
    Warning,
    UserWarning,
    DeprecationWarning,
    PendingDeprecationWarning,
    SyntaxWarning,
    RuntimeWarning,
    FutureWarning,
    ImportWarning,
    UnicodeWarning,
    BytesWarning,
    ResourceWarning,
    EncodingWarning,
    LookupError,
    IndexError,
    KeyError,
    ArithmeticError,
    OverflowError,
    BufferError,
    ZeroDivisionError,
    TypeError,
    ValueError,
    RuntimeError,
    RecursionError,
    SystemError,
    MemoryError,
    ReferenceError,
    NotImplementedError,
    StopIteration,
    StopAsyncIteration,
    AttributeError,
    NameError,
    UnboundLocalError,
    SyntaxError,
    ImportError,
    ModuleNotFoundError,
    OSError,
    BlockingIOError,
    ChildProcessError,
    ConnectionError,
    BrokenPipeError,
    ConnectionAbortedError,
    ConnectionRefusedError,
    ConnectionResetError,
    FileExistsError,
    FileNotFoundError,
    InterruptedError,
    IsADirectoryError,
    NotADirectoryError,
    PermissionError,
    ProcessLookupError,
    TimeoutError,
}
impl BuiltinType {
    pub fn name(self) -> &'static str {
        match self {
            Self::BytesIterator => "bytes_iterator",
            Self::ListIterator => "list_iterator",
            Self::ListReverseIterator => "list_reverseiterator",
            Self::Reversed => "reversed",
            Self::TupleIterator => "tuple_iterator",
            Self::StrAsciiIterator => "str_ascii_iterator",
            Self::StrIterator => "str_iterator",
            Self::SequenceIterator => "iterator",
            Self::CallableIterator => "callable_iterator",
            Self::FormatterIterator => "formatteriterator",
            Self::FormatterFieldNameIterator => "fieldnameiterator",
            Self::ItertoolsCount => "count",
            Self::ItertoolsRepeat => "repeat",
            Self::ItertoolsCycle => "cycle",
            Self::ItertoolsChain => "chain",
            Self::ItertoolsIslice => "islice",
            Self::ItertoolsStarmap => "starmap",
            Self::ItertoolsFilterFalse => "filterfalse",
            Self::ItertoolsBatched => "batched",
            Self::ItertoolsZipLongest => "zip_longest",
            Self::ItertoolsPermutations => "permutations",
            Self::ItertoolsProduct => "product",
            Self::ItertoolsAccumulate => "accumulate",
            Self::ItertoolsTee => "_tee",
            Self::ItertoolsGroupBy => "groupby",
            Self::ItertoolsGrouper => "_grouper",
            Self::ContextVar => "ContextVar",
            Self::ContextToken => "Token",
            Self::Context => "Context",
            Self::TokenMissing => "MISSING",
            Self::ContextKeysIterator => "keys",
            Self::ContextValuesIterator => "values",
            Self::ContextItemsIterator => "items",
            Self::ReferenceType => "ReferenceType",
            Self::ProxyType => "ProxyType",
            Self::CallableProxyType => "CallableProxyType",
            Self::TypeVar => "TypeVar",
            Self::TypeAliasType => "TypeAliasType",
            Self::ParamSpec => "ParamSpec",
            Self::TypeVarTuple => "TypeVarTuple",
            Self::ParamSpecArgs => "ParamSpecArgs",
            Self::ParamSpecKwargs => "ParamSpecKwargs",
            Self::Generic => "Generic",
            Self::NoDefaultType => "NoDefaultType",
            Self::ConstEvaluator => "constevaluator",
            Self::Object => "object",
            Self::Type => "type",
            Self::NoneType => "NoneType",
            Self::EllipsisType => "ellipsis",
            Self::NotImplementedType => "NotImplementedType",
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Float => "float",
            Self::Complex => "complex",
            Self::Str => "str",
            Self::Bytes => "bytes",
            Self::ByteArray => "bytearray",
            Self::MemoryView => "memoryview",
            Self::MemoryIterator => "memory_iterator",
            Self::Deque => "deque",
            Self::DequeIterator => "_deque_iterator",
            Self::DequeReverseIterator => "_deque_reverse_iterator",
            Self::Slice => "slice",
            Self::ByteArrayIterator => "bytearray_iterator",
            Self::ArrayIterator => "arrayiterator",
            Self::List => "list",
            Self::Tuple => "tuple",
            Self::StatResult => "stat_result",
            Self::SysFlags => "flags",
            Self::TimeStruct => "struct_time",
            Self::Range => "range",
            Self::RangeIterator => "range_iterator",
            Self::LongRangeIterator => "longrange_iterator",
            Self::Dict => "dict",
            Self::DefaultDict => "defaultdict",
            Self::DictKeys => "dict_keys",
            Self::DictValues => "dict_values",
            Self::DictItems => "dict_items",
            Self::DictKeyIterator => "dict_keyiterator",
            Self::DictValueIterator => "dict_valueiterator",
            Self::DictItemIterator => "dict_itemiterator",
            Self::DictReverseKeyIterator => "dict_reversekeyiterator",
            Self::DictReverseValueIterator => "dict_reversevalueiterator",
            Self::DictReverseItemIterator => "dict_reverseitemiterator",
            Self::Function => "function",
            Self::Cell => "cell",
            Self::ClassMethod => "classmethod",
            Self::StaticMethod => "staticmethod",
            Self::BuiltinFunctionOrMethod => "builtin_function_or_method",
            Self::Code => "code",
            Self::Frame => "frame",
            Self::Traceback => "traceback",
            Self::FrameLocalsProxy => "FrameLocalsProxy",
            Self::MethodDescriptor => "method_descriptor",
            Self::GetSetDescriptor=>"getset_descriptor",
            Self::ThreadLock=>"lock",
            Self::ThreadRLock=>"RLock",
            Self::Enumerate=>"enumerate",
            Self::Map=>"map",
            Self::Zip=>"zip",
            Self::Filter=>"filter",
            Self::RegexPattern=>"Pattern",
            Self::RegexMatch=>"Match",
            Self::MemberDescriptor=>"member_descriptor",
            Self::ClassMethodDescriptor => "classmethod_descriptor",
            Self::GenericAlias => "GenericAlias",
            Self::GenericAliasIterator => "generic_alias_iterator",
            Self::Union => "Union",
            Self::WrapperDescriptor => "wrapper_descriptor",
            Self::MethodWrapper => "method-wrapper",
            Self::MappingProxy => "mappingproxy",
            Self::Super => "super",
            Self::Generator => "generator",
            Self::Coroutine => "coroutine",
            Self::CoroutineWrapper => "coroutine_wrapper",
            Self::AsyncGenerator => "async_generator",
            Self::AsyncGeneratorASend => "async_generator_asend",
            Self::AsyncGeneratorAThrow => "async_generator_athrow",
            Self::AnextAwaitable => "anext_awaitable",
            Self::Set => "set",
            Self::FrozenSet => "frozenset",
            Self::SetIterator => "set_iterator",
            Self::Property => "property",
            Self::Template => "Template",
            Self::Interpolation => "Interpolation",
            Self::TemplateIter => "TemplateIter",
            Self::Method => "method",
            Self::Module => "module",
            Self::BaseException => "BaseException",
            Self::BaseExceptionGroup => "BaseExceptionGroup",
            Self::ExceptionGroup => "ExceptionGroup",
            Self::GeneratorExit => "GeneratorExit",
            Self::SystemExit => "SystemExit",
            Self::AssertionError => "AssertionError",
            Self::Exception => "Exception",
            Self::EOFError => "EOFError",
            Self::Warning => "Warning",
            Self::UserWarning => "UserWarning",
            Self::DeprecationWarning => "DeprecationWarning",
            Self::PendingDeprecationWarning => "PendingDeprecationWarning",
            Self::SyntaxWarning => "SyntaxWarning",
            Self::RuntimeWarning => "RuntimeWarning",
            Self::FutureWarning => "FutureWarning",
            Self::ImportWarning => "ImportWarning",
            Self::UnicodeWarning => "UnicodeWarning",
            Self::BytesWarning => "BytesWarning",
            Self::ResourceWarning => "ResourceWarning",
            Self::EncodingWarning => "EncodingWarning",
            Self::LookupError => "LookupError",
            Self::IndexError => "IndexError",
            Self::KeyError => "KeyError",
            Self::ArithmeticError => "ArithmeticError",
            Self::OverflowError => "OverflowError",
            Self::BufferError => "BufferError",
            Self::ZeroDivisionError => "ZeroDivisionError",
            Self::TypeError => "TypeError",
            Self::ValueError => "ValueError",
            Self::RuntimeError => "RuntimeError",
            Self::RecursionError => "RecursionError",
            Self::SystemError => "SystemError",
            Self::MemoryError => "MemoryError",
            Self::ReferenceError => "ReferenceError",
            Self::NotImplementedError => "NotImplementedError",
            Self::StopIteration => "StopIteration",
            Self::StopAsyncIteration => "StopAsyncIteration",
            Self::AttributeError => "AttributeError",
            Self::NameError => "NameError",
            Self::UnboundLocalError => "UnboundLocalError",
            Self::SyntaxError => "SyntaxError",
            Self::ImportError => "ImportError",
            Self::ModuleNotFoundError => "ModuleNotFoundError",
            Self::OSError => "OSError",
            Self::BlockingIOError => "BlockingIOError",
            Self::ChildProcessError => "ChildProcessError",
            Self::ConnectionError => "ConnectionError",
            Self::BrokenPipeError => "BrokenPipeError",
            Self::ConnectionAbortedError => "ConnectionAbortedError",
            Self::ConnectionRefusedError => "ConnectionRefusedError",
            Self::ConnectionResetError => "ConnectionResetError",
            Self::FileExistsError => "FileExistsError",
            Self::FileNotFoundError => "FileNotFoundError",
            Self::InterruptedError => "InterruptedError",
            Self::IsADirectoryError => "IsADirectoryError",
            Self::NotADirectoryError => "NotADirectoryError",
            Self::PermissionError => "PermissionError",
            Self::ProcessLookupError => "ProcessLookupError",
            Self::TimeoutError => "TimeoutError",
        }
    }
    fn parent(self) -> Self {
        match self {
            Self::ListReverseIterator | Self::Reversed => Self::Object,
            Self::BytesIterator | Self::ListIterator | Self::TupleIterator
            | Self::StrAsciiIterator | Self::StrIterator | Self::SequenceIterator | Self::CallableIterator => Self::Object,
            Self::FormatterIterator | Self::FormatterFieldNameIterator => Self::Object,
            Self::ItertoolsCount | Self::ItertoolsRepeat | Self::ItertoolsCycle | Self::ItertoolsChain | Self::ItertoolsIslice | Self::ItertoolsStarmap | Self::ItertoolsFilterFalse | Self::ItertoolsBatched | Self::ItertoolsZipLongest | Self::ItertoolsPermutations | Self::ItertoolsProduct | Self::ItertoolsAccumulate | Self::ItertoolsTee | Self::ItertoolsGroupBy | Self::ItertoolsGrouper => Self::Object,
            Self::ContextVar | Self::ContextToken | Self::Context | Self::TokenMissing
            | Self::ContextKeysIterator | Self::ContextValuesIterator | Self::ContextItemsIterator => Self::Object,
            Self::ReferenceType | Self::ProxyType | Self::CallableProxyType => Self::Object,
            Self::Range | Self::RangeIterator | Self::LongRangeIterator => Self::Object,
            Self::TypeVar
            | Self::TypeAliasType
            | Self::ParamSpec
            | Self::TypeVarTuple
            | Self::ParamSpecArgs
            | Self::ParamSpecKwargs
            | Self::Generic
            | Self::NoDefaultType
            | Self::ConstEvaluator => Self::Object,
            Self::StatResult | Self::SysFlags | Self::TimeStruct => Self::Tuple,
            Self::Object | Self::Type | Self::BaseException => Self::Object,
            Self::Bool => Self::Int,
            Self::DefaultDict => Self::Dict,
            Self::NoneType
            | Self::EllipsisType
            | Self::NotImplementedType
            | Self::Int
            | Self::Float
            | Self::Complex
            | Self::Str
            | Self::Bytes
            | Self::ByteArray
            | Self::MemoryView
            | Self::MemoryIterator
            | Self::Deque
            | Self::DequeIterator
            | Self::DequeReverseIterator
            | Self::Slice
            | Self::ByteArrayIterator
            | Self::ArrayIterator
            | Self::List
            | Self::Tuple
            | Self::Dict
            | Self::DictKeys | Self::DictValues | Self::DictItems
            | Self::DictKeyIterator | Self::DictValueIterator | Self::DictItemIterator
            | Self::DictReverseKeyIterator | Self::DictReverseValueIterator | Self::DictReverseItemIterator
            | Self::Function
            | Self::Cell
            | Self::ClassMethod
            | Self::StaticMethod
            | Self::BuiltinFunctionOrMethod
            | Self::Code
            | Self::Frame
            | Self::Traceback
            | Self::FrameLocalsProxy
            | Self::MethodDescriptor
            | Self::GetSetDescriptor
            | Self::ThreadLock | Self::ThreadRLock
            | Self::Enumerate | Self::Map | Self::Zip | Self::Filter
            | Self::RegexPattern | Self::RegexMatch
            | Self::MemberDescriptor
            | Self::ClassMethodDescriptor
            | Self::GenericAlias
            | Self::GenericAliasIterator
            | Self::Union
            | Self::WrapperDescriptor
            | Self::MethodWrapper
            | Self::MappingProxy
            | Self::Super
            | Self::Generator
            | Self::Coroutine
            | Self::CoroutineWrapper
            | Self::AsyncGenerator
            | Self::AsyncGeneratorASend
            | Self::AsyncGeneratorAThrow
            | Self::AnextAwaitable
            | Self::Set
            | Self::FrozenSet
            | Self::SetIterator
            | Self::Property
            | Self::Template
            | Self::Interpolation
            | Self::TemplateIter
            | Self::Method
            | Self::Module => Self::Object,
            Self::Exception => Self::BaseException,
            Self::EOFError => Self::Exception,
            Self::BaseExceptionGroup => Self::BaseException,
            Self::ExceptionGroup => Self::BaseExceptionGroup,
            Self::GeneratorExit => Self::BaseException,
            Self::SystemExit => Self::BaseException,
            Self::AssertionError => Self::Exception,
            Self::Warning => Self::Exception,
            Self::UserWarning
            | Self::DeprecationWarning
            | Self::PendingDeprecationWarning
            | Self::SyntaxWarning
            | Self::RuntimeWarning
            | Self::FutureWarning
            | Self::ImportWarning
            | Self::UnicodeWarning
            | Self::BytesWarning
            | Self::ResourceWarning
            | Self::EncodingWarning => Self::Warning,
            Self::LookupError
            | Self::ArithmeticError
            | Self::BufferError
            | Self::TypeError
            | Self::ValueError
            | Self::RuntimeError
            | Self::SystemError
            | Self::MemoryError
            | Self::ReferenceError
            | Self::StopIteration
            | Self::StopAsyncIteration
            | Self::AttributeError
            | Self::NameError
            | Self::SyntaxError
            | Self::ImportError => Self::Exception,
            Self::IndexError | Self::KeyError => Self::LookupError,
            Self::OverflowError | Self::ZeroDivisionError => Self::ArithmeticError,
            Self::UnboundLocalError => Self::NameError,
            Self::ModuleNotFoundError => Self::ImportError,
            Self::NotImplementedError | Self::RecursionError => Self::RuntimeError,
            Self::OSError => Self::Exception,
            Self::BlockingIOError
            | Self::ChildProcessError
            | Self::ConnectionError
            | Self::FileExistsError
            | Self::FileNotFoundError
            | Self::InterruptedError
            | Self::IsADirectoryError
            | Self::NotADirectoryError
            | Self::PermissionError
            | Self::ProcessLookupError
            | Self::TimeoutError => Self::OSError,
            Self::BrokenPipeError
            | Self::ConnectionAbortedError
            | Self::ConnectionRefusedError
            | Self::ConnectionResetError => Self::ConnectionError,
        }
    }
}

impl Heap {
    /// The actual native value's class identity. Iterator concrete type objects
    /// and complete extension/builtin type behavior are separate later gates.
    pub fn type_of(&self, value: &Value) -> RuntimeResult<ObjectHandle> {
        self.validate(value)?;
        let builtin = match value {
            Value::None => BuiltinType::NoneType,
            Value::NotImplemented => BuiltinType::NotImplementedType,
            Value::Bool(_) => BuiltinType::Bool,
            Value::Int(_) => BuiltinType::Int,
            Value::Float(_) => BuiltinType::Float,
            Value::Unicode(_) => BuiltinType::Str,
            Value::Bytes(_) => BuiltinType::Bytes,
            Value::Object(handle) => match self.kind(*handle)? {
                ObjectKind::ContextVar => BuiltinType::ContextVar,
                ObjectKind::ContextToken => BuiltinType::ContextToken,
                ObjectKind::Context => BuiltinType::Context,
                ObjectKind::ContextMissing => BuiltinType::TokenMissing,
                ObjectKind::ContextIterator => self.context_iterator_info(*handle)?.kind.builtin(),
                ObjectKind::ContextMapping => return Err(RuntimeError::Unsupported("context mapping storage is private native state")),
                ObjectKind::ItertoolsIterator => self.itertools_kind(*handle)?.builtin(),
                ObjectKind::WeakReference => return self.weak_reference_class(*handle),
                ObjectKind::WeakProxy => if self.weak_proxy_info(*handle)?.callable {BuiltinType::CallableProxyType}else{BuiltinType::ProxyType},
                ObjectKind::AbcData => return self.abc_data_type(),
                ObjectKind::TypeParameter => {
                    return self.builtin_type(self.type_parameter_info(*handle)?.kind.builtin());
                }
                ObjectKind::TypeAlias => BuiltinType::TypeAliasType,
                ObjectKind::NoDefault => BuiltinType::NoDefaultType,
                ObjectKind::ConstEvaluator => BuiltinType::ConstEvaluator,
                ObjectKind::ParamSpecProjection => {
                    if self.param_spec_projection_info(*handle)?.kwargs {
                        BuiltinType::ParamSpecKwargs
                    } else {
                        BuiltinType::ParamSpecArgs
                    }
                }
                ObjectKind::StatResult => BuiltinType::StatResult,
                ObjectKind::SysFlags => BuiltinType::SysFlags,
                ObjectKind::TimeStruct => BuiltinType::TimeStruct,
                ObjectKind::ByteArray => BuiltinType::ByteArray,
                ObjectKind::Deque => BuiltinType::Deque,
                ObjectKind::MemoryView => BuiltinType::MemoryView,
                ObjectKind::Slice => BuiltinType::Slice,
                ObjectKind::Range => BuiltinType::Range,
                ObjectKind::RangeIterator => if self.range_iterator_info(*handle)?.long {BuiltinType::LongRangeIterator}else{BuiltinType::RangeIterator},
                ObjectKind::Instance => return self.instance_class(*handle),
                ObjectKind::Type => {
                    return self
                        .metaclass(*handle)?
                        .map(Ok)
                        .unwrap_or_else(|| self.builtin_type(BuiltinType::Type));
                }
                ObjectKind::Exception => {
                    return self
                        .exception_info(*handle)?
                        .class
                        .ok_or(RuntimeError::Unsupported(
                            "legacy unclassified exception has no Python class identity",
                        ));
                }
                ObjectKind::List => {if let Some(class)=self.list_native_class(*handle)?{return Ok(class);}BuiltinType::List},
                ObjectKind::Tuple => {if let Some(class)=self.tuple_native_class(*handle)?{return Ok(class);}BuiltinType::Tuple},
                ObjectKind::Dict => {
                    if let Some(class) = self.dictionary_native_class(*handle)? {
                        return Ok(class);
                    }
                    BuiltinType::Dict
                }
                ObjectKind::DictKeys=>BuiltinType::DictKeys,
                ObjectKind::DictValues=>BuiltinType::DictValues,
                ObjectKind::DictItems=>BuiltinType::DictItems,
                ObjectKind::Iterator if self.dictionary_iterator_builtin(*handle)?.is_some()=>self.dictionary_iterator_builtin(*handle)?.unwrap(),
                ObjectKind::Iterator if self.concrete_iterator_builtin(*handle)?.is_some()=>self.concrete_iterator_builtin(*handle)?.unwrap(),
                ObjectKind::Module => BuiltinType::Module,
                ObjectKind::Function if self.function_is_builtin(*handle)? => {
                    BuiltinType::BuiltinFunctionOrMethod
                }
                ObjectKind::Function => BuiltinType::Function,
                ObjectKind::Cell => BuiltinType::Cell,
                ObjectKind::ClassMethod | ObjectKind::StaticMethod | ObjectKind::Property => return self.descriptor_layout_class(*handle),
                ObjectKind::BoundMethod => BuiltinType::Method,
                ObjectKind::Code => BuiltinType::Code,
                ObjectKind::Frame => BuiltinType::Frame,
                ObjectKind::Traceback => BuiltinType::Traceback,
                ObjectKind::FrameLocalsProxy => BuiltinType::FrameLocalsProxy,
                ObjectKind::MethodDescriptor => BuiltinType::MethodDescriptor,
                ObjectKind::GetSetDescriptor=>BuiltinType::GetSetDescriptor,
                ObjectKind::ThreadLock=>BuiltinType::ThreadLock,
                ObjectKind::ThreadRLock=>BuiltinType::ThreadRLock,
                ObjectKind::Enumerate=>BuiltinType::Enumerate,
                ObjectKind::Map=>BuiltinType::Map,
                ObjectKind::Zip=>BuiltinType::Zip,
                ObjectKind::Filter=>BuiltinType::Filter,
                ObjectKind::RegexPattern=>BuiltinType::RegexPattern,
                ObjectKind::RegexMatch=>BuiltinType::RegexMatch,
                ObjectKind::MemberDescriptor=>BuiltinType::MemberDescriptor,
                ObjectKind::ClassMethodDescriptor => BuiltinType::ClassMethodDescriptor,
                ObjectKind::GenericAlias => {if let Some(class)=self.generic_alias_native_class(*handle)?{return Ok(class);}BuiltinType::GenericAlias},
                ObjectKind::Union => BuiltinType::Union,
                ObjectKind::Iterator
                    if matches!(
                        self.iterator_state(*handle)?.kind,
                        crate::iterators::IteratorKind::GenericAlias
                    ) =>
                {
                    BuiltinType::GenericAliasIterator
                }
                ObjectKind::WrapperDescriptor => BuiltinType::WrapperDescriptor,
                ObjectKind::MethodWrapper => BuiltinType::MethodWrapper,
                ObjectKind::AnnotationContext => {
                    return Err(RuntimeError::Unsupported(
                        "annotation execution contexts are private native state, not Python objects",
                    ));
                }
                ObjectKind::AnnotationSymbol => {
                    return Ok(self.annotation_symbol_info(*handle)?.class);
                }
                ObjectKind::IntEnumMember => return Ok(self.int_enum_info(*handle)?.class),
                ObjectKind::IntSubclass => return Ok(self.integer_subclass_info(*handle)?.class),
                ObjectKind::UnicodeSubclass => return self.instance_class(*handle),
                ObjectKind::ForwardRef => return Ok(self.forward_ref_info(*handle)?.class),
                ObjectKind::Ellipsis => BuiltinType::EllipsisType,
                ObjectKind::MappingProxy => BuiltinType::MappingProxy,
                ObjectKind::Super => BuiltinType::Super,
                ObjectKind::Generator => BuiltinType::Generator,
                ObjectKind::Coroutine => BuiltinType::Coroutine,
                ObjectKind::CoroutineWrapper => BuiltinType::CoroutineWrapper,
                ObjectKind::AsyncGenerator => BuiltinType::AsyncGenerator,
                ObjectKind::AsyncGeneratorASend => BuiltinType::AsyncGeneratorASend,
                ObjectKind::AsyncGeneratorAThrow => BuiltinType::AsyncGeneratorAThrow,
                ObjectKind::AnextAwaitable => BuiltinType::AnextAwaitable,
                ObjectKind::Set | ObjectKind::FrozenSet => {
                    if let Some(class) = self.set_native_class(*handle)? {
                        return Ok(class);
                    }
                    if self.set_is_frozen(*handle)? { BuiltinType::FrozenSet } else { BuiltinType::Set }
                }
                ObjectKind::Iterator
                    if matches!(
                        self.iterator_state(*handle)?.kind,
                        crate::iterators::IteratorKind::Set { .. }
                    ) =>
                {
                    BuiltinType::SetIterator
                }
                ObjectKind::Template => BuiltinType::Template,
                ObjectKind::Interpolation => BuiltinType::Interpolation,
                ObjectKind::Iterator
                    if matches!(
                        self.iterator_state(*handle)?.kind,
                        crate::iterators::IteratorKind::Template
                    ) =>
                {
                    BuiltinType::TemplateIter
                }
                _ => {
                    return Err(RuntimeError::Unsupported(
                        "concrete native wrapper/iterator class identity is not implemented",
                    ));
                }
            },
        };
        self.builtin_type(builtin)
    }

    /// Canonical builtin dictionary. Native function values are AOT fn-pointers;
    /// each is allocated once per heap and shared by every module's fallback.
    pub fn builtins(&self) -> RuntimeResult<ObjectHandle> {
        if let Some(dict) = self.cached_builtins_dict()? {
            return Ok(dict);
        }
        let dict = self.dict()?;
        self.cache_builtins_dict(dict)?;
        for kind in [
            BuiltinType::Object,
            BuiltinType::Super,
            BuiltinType::Property,
            BuiltinType::Type,
            BuiltinType::Bool,
            BuiltinType::Int,
            BuiltinType::Float,
            BuiltinType::Complex,
            BuiltinType::Str,
            BuiltinType::Bytes,
            BuiltinType::ByteArray,
            BuiltinType::MemoryView,
            BuiltinType::Slice,
            BuiltinType::List,
            BuiltinType::Tuple,
            BuiltinType::Range,
            BuiltinType::Enumerate,
            BuiltinType::Reversed,
            BuiltinType::Map,
            BuiltinType::Zip,
            BuiltinType::Filter,
            BuiltinType::Dict,
            BuiltinType::Set,
            BuiltinType::FrozenSet,
            BuiltinType::ClassMethod,
            BuiltinType::StaticMethod,
            BuiltinType::BaseException,
            BuiltinType::BaseExceptionGroup,
            BuiltinType::ExceptionGroup,
            BuiltinType::GeneratorExit,
            BuiltinType::SystemExit,
            BuiltinType::AssertionError,
            BuiltinType::Exception,
            BuiltinType::EOFError,
            BuiltinType::Warning,
            BuiltinType::UserWarning,
            BuiltinType::DeprecationWarning,
            BuiltinType::PendingDeprecationWarning,
            BuiltinType::SyntaxWarning,
            BuiltinType::RuntimeWarning,
            BuiltinType::FutureWarning,
            BuiltinType::ImportWarning,
            BuiltinType::UnicodeWarning,
            BuiltinType::BytesWarning,
            BuiltinType::ResourceWarning,
            BuiltinType::EncodingWarning,
            BuiltinType::LookupError,
            BuiltinType::IndexError,
            BuiltinType::KeyError,
            BuiltinType::ArithmeticError,
            BuiltinType::OverflowError,
            BuiltinType::BufferError,
            BuiltinType::ZeroDivisionError,
            BuiltinType::TypeError,
            BuiltinType::ValueError,
            BuiltinType::RuntimeError,
            BuiltinType::RecursionError,
            BuiltinType::SystemError,
            BuiltinType::MemoryError,
            BuiltinType::ReferenceError,
            BuiltinType::NotImplementedError,
            BuiltinType::StopIteration,
            BuiltinType::StopAsyncIteration,
            BuiltinType::AttributeError,
            BuiltinType::NameError,
            BuiltinType::UnboundLocalError,
            BuiltinType::SyntaxError,
            BuiltinType::ImportError,
            BuiltinType::ModuleNotFoundError,
            BuiltinType::OSError,
            BuiltinType::BlockingIOError,
            BuiltinType::ChildProcessError,
            BuiltinType::ConnectionError,
            BuiltinType::BrokenPipeError,
            BuiltinType::ConnectionAbortedError,
            BuiltinType::ConnectionRefusedError,
            BuiltinType::ConnectionResetError,
            BuiltinType::FileExistsError,
            BuiltinType::FileNotFoundError,
            BuiltinType::InterruptedError,
            BuiltinType::IsADirectoryError,
            BuiltinType::NotADirectoryError,
            BuiltinType::PermissionError,
            BuiltinType::ProcessLookupError,
            BuiltinType::TimeoutError,
        ] {
            let class = self.builtin_type(kind)?;
            if kind == BuiltinType::Range {
                self.register_source_intrinsic(crate::SourceIntrinsic::Range, class)?;
            }
            self.dict_set(dict, Value::from(kind.name()), Value::Object(class))?;
        }
        for (name, code) in [
            ("print", builtin_print as NativeCode),
            ("len", builtin_len),
            ("dir", crate::native_dir::builtin_dir),
            ("hash", crate::native_hash::builtin_hash),
            ("id", native_id::builtin_id),
            ("ord", crate::code_points::builtin_ord),
            ("chr", crate::code_points::builtin_chr),
            ("hex", crate::native_integers::builtin_hex),
            ("min", crate::extrema::builtin_min),
            ("max", crate::extrema::builtin_max),
            ("sum", crate::summation::builtin_sum),
            ("sorted", crate::sorting::builtin_sorted),
            ("abs", crate::native_operator::builtin_abs),
            ("pow", crate::native_pow::builtin_pow),
            ("divmod", crate::arithmetic::builtin_divmod),
            ("round", crate::rounding::builtin_round),
            ("all", crate::truth_reductions::builtin_all),
            ("any", crate::truth_reductions::builtin_any),
            ("getattr", builtin_getattr),
            ("setattr", builtin_setattr),
            ("hasattr", builtin_hasattr),
            ("delattr", builtin_delattr),
            ("globals", crate::frame_builtins::builtin_globals),
            ("open", crate::native_io::builtin_open),
            ("locals", crate::frame_builtins::builtin_locals),
            ("vars", crate::frame_builtins::builtin_vars),
            ("callable", builtin_callable),
            ("isinstance", builtin_isinstance),
            ("issubclass", crate::subclass_checks::builtin_issubclass),
            ("iter", builtin_iter),
            ("next", builtin_next),
            ("aiter", crate::anext::builtin_aiter),
            ("anext", crate::anext::builtin_anext),
            ("repr", crate::formatting::builtin_repr),
            ("ascii", crate::formatting::builtin_ascii),
            ("format", crate::formatting::builtin_format),
            ("__import__", crate::import_hooks::builtin_import),
        ] {
            // The C builtin distinguishes an omitted globals argument from an
            // explicit None for relative imports. This private identity is not
            // a Python module or an alternate import implementation.
            let environment = if name == "__import__" {
                Some(self.tuple(vec![])?)
            } else {
                None
            };
            let function = self.builtin_function(NativeFunction {
                code,
                environment,
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: name.into(),
                    module: "builtins".into(),
                    signature: if name == "__import__" {
                        Signature {
                            parameters: vec![
                                crate::Parameter::required(
                                    "name",
                                    crate::ParameterKind::PositionalOrKeyword,
                                ),
                                crate::Parameter::defaulted(
                                    "globals",
                                    crate::ParameterKind::PositionalOrKeyword,
                                    Value::Object(environment.expect("import omission marker")),
                                ),
                                crate::Parameter::defaulted(
                                    "locals",
                                    crate::ParameterKind::PositionalOrKeyword,
                                    Value::None,
                                ),
                                crate::Parameter::defaulted(
                                    "fromlist",
                                    crate::ParameterKind::PositionalOrKeyword,
                                    Value::Object(self.tuple(vec![])?),
                                ),
                                crate::Parameter::defaulted(
                                    "level",
                                    crate::ParameterKind::PositionalOrKeyword,
                                    Value::from(0i64),
                                ),
                            ],
                            ..Default::default()
                        }
                    } else if name == "pow" {
                        crate::native_pow::signature()
                    } else {
                        Signature {
                            varargs: Some("arguments".into()),
                            varkw: if matches!(
                                name,
                                "globals"
                                    | "dir"
                                    | "hash"
                                    | "id"
                                    | "abs"
                                    | "ord"
                                    | "chr"
                                    | "hex"
                                    | "min"
                                    | "max"
                                    | "sum"
                                    | "sorted"
                                    | "divmod"
                                    | "round"
                                    | "locals"
                                    | "vars"
                                    | "open"
                                    | "aiter"
                                    | "anext"
                                    | "all"
                                    | "any"
                                    | "callable"
                                    | "iter"
                                    | "issubclass"
                            ) {
                                Some("keywords".into())
                            } else {
                                None
                            },
                            ..Default::default()
                        }
                    },
                    ..Default::default()
                },
            })?;
            match name {
                "len" => self.register_source_intrinsic(crate::SourceIntrinsic::Len, function)?,
                "abs" => self.register_source_intrinsic(crate::SourceIntrinsic::Abs, function)?,
                _ => {}
            }
            self.dict_set(dict, Value::from(name), Value::Object(function))?;
        }
        for (name, value) in [
            ("None", Value::None),
            ("True", Value::Bool(true)),
            ("False", Value::Bool(false)),
            ("NotImplemented", Value::NotImplemented),
            ("Ellipsis", Value::Object(self.ellipsis()?)),
        ] {
            self.dict_set(dict, Value::from(name), value)?;
        }
        let os_error = Value::Object(self.builtin_type(BuiltinType::OSError)?);
        self.dict_set(dict, Value::from("IOError"), os_error.clone())?;
        self.dict_set(dict, Value::from("EnvironmentError"), os_error.clone())?;
        if cfg!(windows) {
            self.dict_set(dict, Value::from("WindowsError"), os_error)?;
        }
        Ok(dict)
    }
    pub fn lookup_builtin(&self, name: &str) -> RuntimeResult<Option<RootGuard>> {
        self.dict_get(self.builtins()?, &Value::from(name))?
            .map(|value| self.root(value))
            .transpose()
    }
    pub fn load_global(&self, globals: ObjectHandle, name: &str) -> RuntimeResult<Value> {
        let builtins = match self.current_frame_builtins()? {
            Some(value) => value,
            None => Value::Object(self.builtins()?),
        };
        self.load_global_with_builtins(globals, builtins, name)
    }
    /// Explicit module-frame snapshot adapter for AOT module initializers.
    pub fn load_global_with_builtins(
        &self,
        globals: ObjectHandle,
        builtins: Value,
        name: &str,
    ) -> RuntimeResult<Value> {
        if let Some(value) = self.find_global_with_builtins(globals, &builtins, name)? {
            return Ok(value);
        }
        if !self.has_source_execution_frame()? {
            return Err(RuntimeError::NameError(name.into()));
        }
        let error = self.builtin_exception(
            BuiltinType::NameError,
            vec![Value::from(format!("name '{name}' is not defined"))],
            None,
        )?;
        self.set_attr(error, "name", Value::from(name))?;
        Err(self.raise(error)?)
    }

    fn find_global_with_builtins(
        &self,
        globals: ObjectHandle,
        builtins: &Value,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        if let Some(value) = self.global_mapping_lookup(self.module_dict(globals)?,name)? {
            return Ok(Some(value));
        }
        if let Some(handle) = builtins.object() {
            match self.kind(handle)? {
                ObjectKind::Dict => return self.global_mapping_lookup(handle, name),
                ObjectKind::Module => {
                    return self.global_mapping_lookup(self.module_dict(handle)?, name);
                }
                _ => {}
            }
            return match crate::get_item(self, builtins.clone(), Value::from(name)) {
                Ok(value) => Ok(Some(value)),
                Err(error) if self.error_matches(&error, BuiltinType::KeyError)? => {
                    if let RuntimeError::Raised(exception) = error {
                        self.clear_exception(exception)?;
                    }
                    Ok(None)
                }
                Err(error) => Err(error),
            };
        }
        crate::get_item(self, builtins.clone(), Value::from(name)).map(Some)
    }

    /// The compiler emits this only for the pinned collections.namedtuple
    /// constructor. An application-provided eval stays an ordinary callable.
    pub fn source_eval_namedtuple(
        &mut self,
        globals: ObjectHandle,
        code: Value,
        namespace: Value,
        fields: Value,
    ) -> RuntimeResult<Value> {
        let builtins = match self.current_frame_builtins()? {
            Some(value) => value,
            None => Value::Object(self.builtins()?),
        };
        if let Some(eval) = self.find_global_with_builtins(globals, &builtins, "eval")? {
            let mut arguments = crate::CallArgs::default();
            arguments.positional(code);
            arguments.positional(namespace);
            return self.call_value(eval, arguments)?.get();
        }
        self.namedtuple_constructor(fields, namespace)
    }

    pub(crate) fn construct_builtin(
        &mut self,
        class: ObjectHandle,
        arguments: &crate::CallArgs,
    ) -> RuntimeResult<Option<RootGuard>> {
        if self.cached_builtin_type(BuiltinType::DefaultDict)?==Some(class){return self.construct_defaultdict(arguments).map(Some);}
        if self.cached_builtin_type(BuiltinType::Reversed)?==Some(class){return self.construct_reversed(arguments).map(Some);}
        if self.cached_builtin_type(BuiltinType::Int)?==Some(class){return self.construct_integer_value(class,arguments).map(Some);}
        if self.cached_builtin_type(BuiltinType::Float)? == Some(class) {
            return crate::native_float::construct(self, arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::Str)? == Some(class) {
            return self.construct_str(class, arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::Bytes)? == Some(class) {
            return self.construct_bytes(class, arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::Range)?==Some(class){return self.construct_range(arguments.clone()).map(Some);}
        for kind in [BuiltinType::RangeIterator,BuiltinType::LongRangeIterator] {
            if self.cached_builtin_type(kind)?==Some(class){return Err(RuntimeError::TypeError(format!("cannot create '{}' instances",kind.name())));}
        }
        if self.cached_builtin_type(BuiltinType::Function)?==Some(class){return self.construct_function_type(arguments).map(Some);}
        if let Some(result)=self.construct_itertools_builtin(class,arguments)? { return Ok(Some(result)); }
        if let Some(result)=self.construct_context_builtin(class,arguments)? { return Ok(Some(result)); }
        for kind in [BuiltinType::ProxyType,BuiltinType::CallableProxyType] { if self.cached_builtin_type(kind)?==Some(class) {return Err(RuntimeError::TypeError(format!("cannot create 'weakref.{}' instances",kind.name())));}}
        if self.cached_builtin_type(BuiltinType::ReferenceType)? == Some(class) {
            return self.construct_weak_reference(arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::TypeAliasType)? == Some(class) {
            return self.construct_type_alias(arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::NoDefaultType)? == Some(class) {
            if !arguments.arguments.is_empty() {
                return Err(RuntimeError::TypeError(
                    "NoDefaultType takes no arguments".into(),
                ));
            }
            return self.root(Value::Object(self.no_default()?)).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::ConstEvaluator)? == Some(class) {
            return Err(RuntimeError::TypeError(
                "cannot create 'constevaluator' instances".into(),
            ));
        }
        for kind in [
            crate::TypeParameterKind::TypeVar,
            crate::TypeParameterKind::ParamSpec,
            crate::TypeParameterKind::TypeVarTuple,
        ] {
            if self.cached_builtin_type(kind.builtin())? == Some(class) {
                return self.construct_type_parameter(kind, arguments).map(Some);
            }
        }
        for kind in [BuiltinType::ParamSpecArgs, BuiltinType::ParamSpecKwargs] {
            if self.cached_builtin_type(kind)? == Some(class) {
                let call = Signature {
                    parameters: vec![crate::Parameter::required(
                        "origin",
                        crate::ParameterKind::PositionalOrKeyword,
                    )],
                    ..Default::default()
                }
                .bind(arguments)?;
                return self
                    .root(Value::Object(self.param_spec_projection(
                        call.get("origin").unwrap().clone(),
                        kind == BuiltinType::ParamSpecKwargs,
                    )?))
                    .map(Some);
            }
        }
        if self.cached_builtin_type(BuiltinType::StatResult)? == Some(class) {
            return Err(RuntimeError::Unsupported(
                "explicit stat_result struct-sequence construction is not implemented",
            ));
        }
        if self.cached_builtin_type(BuiltinType::TimeStruct)? == Some(class) {
            return self.construct_time_struct(arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::SysFlags)? == Some(class) {
            return Err(RuntimeError::TypeError("cannot create 'sys.flags' instances".into()));
        }
        if self.cached_builtin_type(BuiltinType::GenericAlias)? == Some(class) {
            if arguments
                .arguments
                .iter()
                .any(|a| matches!(a, crate::Argument::Keyword(..)))
            {
                return Err(RuntimeError::TypeError(
                    "GenericAlias() takes no keyword arguments".into(),
                ));
            }
            let values = arguments.values().cloned().collect::<Vec<_>>();
            if values.len() != 2 {
                return Err(RuntimeError::TypeError(format!(
                    "GenericAlias expected 2 arguments, got {}",
                    values.len()
                )));
            }
            return self
                .root(Value::Object(self.generic_alias(
                    values[0].clone(),
                    values[1].clone(),
                    false,
                )?))
                .map(Some);
        }
        if self.cached_builtin_type(BuiltinType::Union)? == Some(class) {
            return Err(RuntimeError::TypeError(
                "cannot create 'typing.Union' instances".into(),
            ));
        }
        if self.cached_builtin_type(BuiltinType::GenericAliasIterator)? == Some(class) {
            return Err(RuntimeError::TypeError(
                "cannot create 'generic_alias_iterator' instances".into(),
            ));
        }
        if let Some(kind) = self.cached_builtin_kind(class)? {
            if crate::iterator_types::concrete_iterator_type(kind) {
                return Err(RuntimeError::TypeError(format!("cannot create '{}' instances", kind.name())));
            }
        }
        if self.cached_builtin_type(BuiltinType::EllipsisType)? == Some(class) {
            if !arguments.arguments.is_empty() {
                return Err(RuntimeError::TypeError(
                    "EllipsisType takes no arguments".into(),
                ));
            }
            return self.root(Value::Object(self.ellipsis()?)).map(Some);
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
                return Err(RuntimeError::TypeError(format!(
                    "cannot create '{}' instances",
                    kind.name()
                )));
            }
        }
        for kind in [BuiltinType::Set, BuiltinType::FrozenSet] {
            if self.cached_builtin_type(kind)? == Some(class) {
                return self
                    .construct_set(kind == BuiltinType::FrozenSet, arguments)
                    .map(Some);
            }
        }
        for kind in [BuiltinType::DictKeys,BuiltinType::DictValues,BuiltinType::DictItems,BuiltinType::DictKeyIterator,BuiltinType::DictValueIterator,BuiltinType::DictItemIterator,BuiltinType::DictReverseKeyIterator,BuiltinType::DictReverseValueIterator,BuiltinType::DictReverseItemIterator] {
            if self.cached_builtin_type(kind)?==Some(class) {return Err(RuntimeError::TypeError(format!("cannot create '{}' instances",kind.name())));}
        }
        if self.cached_builtin_type(BuiltinType::SetIterator)? == Some(class) {
            return Err(RuntimeError::TypeError(
                "cannot create 'set_iterator' instances".into(),
            ));
        }
        if self.cached_builtin_type(BuiltinType::Generator)? == Some(class) {
            return Err(RuntimeError::TypeError(
                "cannot create 'generator' instances".into(),
            ));
        }
        if self.cached_builtin_type(BuiltinType::MappingProxy)? == Some(class) {
            if arguments.arguments.len() != 1
                || arguments
                    .arguments
                    .iter()
                    .any(|argument| matches!(argument, crate::Argument::Keyword(..)))
            {
                return Err(RuntimeError::TypeError(
                    "mappingproxy() takes exactly 1 positional argument".into(),
                ));
            }
            let crate::Argument::Positional(value) = &arguments.arguments[0] else {
                unreachable!()
            };
            let dictionary = match value.object() {
                Some(proxy) if self.kind(proxy)? == ObjectKind::MappingProxy => {
                    self.mapping_proxy_dictionary(proxy)?
                }
                Some(dictionary) if self.kind(dictionary)? == ObjectKind::Dict => dictionary,
                _ => {
                    return Err(RuntimeError::Unsupported(
                        "native mappingproxy currently requires an actual dict backing",
                    ));
                }
            };
            return self
                .root(Value::Object(self.mapping_proxy(dictionary)?))
                .map(Some);
        }
        if self.cached_builtin_type(BuiltinType::Property)? == Some(class) {
            return self.construct_property(arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::Super)? == Some(class) {
            return self.construct_super(arguments).map(Some);
        }
        for kind in [BuiltinType::ClassMethod, BuiltinType::StaticMethod] {
            if self.cached_builtin_type(kind)? == Some(class) {
                if arguments
                    .arguments
                    .iter()
                    .any(|argument| matches!(argument, crate::Argument::Keyword(..)))
                {
                    return Err(RuntimeError::TypeError(format!(
                        "{}() takes no keyword arguments",
                        kind.name()
                    )));
                }
                if arguments.arguments.len() != 1 {
                    return Err(RuntimeError::TypeError(format!(
                        "{} expected 1 argument, got {}",
                        kind.name(),
                        arguments.arguments.len()
                    )));
                }
                let crate::Argument::Positional(value)=&arguments.arguments[0]else{unreachable!()};
                let wrapper=self.allocate_method_decorator(class,value.clone())?;
                let _wrapper=self.root(Value::Object(wrapper))?;
                self.initialize_method_decorator(wrapper,value.clone())?;
                return self.root(Value::Object(wrapper)).map(Some);
            }
        }
        if self.cached_builtin_type(BuiltinType::Template)? == Some(class) {
            return self.construct_template(arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::Interpolation)? == Some(class) {
            return self.construct_interpolation(arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::TemplateIter)? == Some(class) {
            return Err(RuntimeError::TypeError(
                "cannot create 'string.templatelib.TemplateIter' instances".into(),
            ));
        }
        if self.cached_builtin_type(BuiltinType::Cell)? == Some(class) {
            if arguments
                .arguments
                .iter()
                .any(|argument| matches!(argument, crate::Argument::Keyword(..)))
            {
                return Err(RuntimeError::TypeError(
                    "cell() takes no keyword arguments".into(),
                ));
            }
            if arguments.arguments.len() > 1 {
                return Err(RuntimeError::TypeError(format!(
                    "cell expected at most 1 argument, got {}",
                    arguments.arguments.len()
                )));
            }
            let value = arguments.arguments.first().map(|argument| match argument {
                crate::Argument::Positional(value) => value.clone(),
                _ => unreachable!(),
            });
            let cell = self.cell(value)?;
            return self.root(Value::Object(cell)).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::GetSetDescriptor)?==Some(class) {
            return Err(RuntimeError::TypeError("cannot create 'getset_descriptor' instances".into()));
        }
        for (kind,reentrant) in [(BuiltinType::ThreadLock,false),(BuiltinType::ThreadRLock,true)] {if self.cached_builtin_type(kind)?==Some(class){return self.construct_thread_lock(reentrant,arguments).map(Some);}}
        for kind in [crate::NativeIteratorKind::Enumerate,crate::NativeIteratorKind::Map,crate::NativeIteratorKind::Zip,crate::NativeIteratorKind::Filter]{if self.cached_builtin_type(kind.builtin())?==Some(class){return self.construct_native_iterator(kind,arguments).map(Some);}}
        for (kind,name) in [(BuiltinType::RegexPattern,"re.Pattern"),(BuiltinType::RegexMatch,"re.Match")] {if self.cached_builtin_type(kind)?==Some(class){return Err(RuntimeError::TypeError(format!("cannot create '{name}' instances")));}}
        if self.cached_builtin_type(BuiltinType::MemberDescriptor)?==Some(class) {return Err(RuntimeError::TypeError("cannot create 'member_descriptor' instances".into()));}
        for kind in [
            BuiltinType::Code,
            BuiltinType::MethodDescriptor,
            BuiltinType::ClassMethodDescriptor,
            BuiltinType::WrapperDescriptor,
            BuiltinType::MethodWrapper,
            BuiltinType::Frame,
            BuiltinType::Traceback,
            BuiltinType::FrameLocalsProxy,
            BuiltinType::BuiltinFunctionOrMethod,
            BuiltinType::Module,
        ] {
            if self.cached_builtin_type(kind)? == Some(class) {
                return Err(RuntimeError::Unsupported(
                    "constructing this native runtime type is not implemented",
                ));
            }
        }
        if self.cached_builtin_type(BuiltinType::ByteArray)? == Some(class) {
            return self.construct_bytearray(arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::Deque)? == Some(class) {
            return self.construct_deque(arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::MemoryView)? == Some(class) {
            return self.construct_memory_view(arguments).map(Some);
        }
        if self.cached_builtin_type(BuiltinType::Slice)? == Some(class) {
            return self.construct_slice(arguments).map(Some);
        }
        let builtin = [
            BuiltinType::Type,
            BuiltinType::Bool,
            BuiltinType::Int,
            BuiltinType::Float,
            BuiltinType::List,
            BuiltinType::Tuple,
            BuiltinType::Dict,
            BuiltinType::NoneType,
            BuiltinType::NotImplementedType,
        ]
        .into_iter()
        .find(|kind| self.cached_builtin_type(*kind).ok().flatten() == Some(class));
        let Some(kind) = builtin else {
            return Ok(None);
        };
        let positional = arguments
            .arguments
            .iter()
            .filter_map(|argument| match argument {
                crate::Argument::Positional(value) => Some(value.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let keywords = arguments
            .arguments
            .iter()
            .filter_map(|argument| match argument {
                crate::Argument::Keyword(name, value) => Some((name.clone(), value.clone())),
                _ => None,
            })
            .collect::<Vec<_>>();
        if kind == BuiltinType::Type {
            return self.construct_dynamic_type(arguments).map(Some);
        }
        if !keywords.is_empty() && kind != BuiltinType::Dict {
            if kind==BuiltinType::Tuple {return Err(RuntimeError::TypeError("tuple() takes no keyword arguments".into()));}
            return Err(RuntimeError::TypeError(format!(
                "{} constructor does not accept these keyword arguments",
                kind.name()
            )));
        }
        if positional.len() > 1 {
            if kind==BuiltinType::Tuple {return Err(RuntimeError::TypeError(format!("tuple expected at most 1 argument, got {}",positional.len())));}
            if kind==BuiltinType::Dict{return Err(RuntimeError::TypeError(format!("dict expected at most 1 argument, got {}",positional.len())));}
            return Err(RuntimeError::Unsupported(
                "multi-argument builtin constructors are not implemented",
            ));
        }
        let value = positional.first();
        let result = match kind {
            BuiltinType::Bool => Value::Bool(
                value
                    .map(|value| crate::truthy(self, value))
                    .transpose()?
                    .unwrap_or(false),
            ),
            BuiltinType::Int => match value {
                None => Value::from(0i64),
                Some(value @ Value::Object(handle))
                    if self.kind(*handle)? == ObjectKind::IntEnumMember =>
                {
                    Value::Int(
                        self.native_integer(value)?
                            .expect("actual IntEnum integer layout"),
                    )
                }
                Some(Value::Int(value)) => Value::Int(value.clone()),
                Some(Value::Bool(value)) => Value::from(i64::from(*value)),
                Some(Value::Float(value)) if value.is_nan() => {
                    return Err(RuntimeError::ValueError(
                        "cannot convert float NaN to integer".into(),
                    ));
                }
                Some(Value::Float(value)) => {
                    Value::Int(num_bigint::BigInt::from_f64(value.trunc()).ok_or_else(|| {
                        RuntimeError::OverflowError(
                            "cannot convert float infinity to integer".into(),
                        )
                    })?)
                }
                Some(Value::Unicode(value)) if !value.contains('_') => Value::Int(
                    num_bigint::BigInt::parse_bytes(value.trim().as_bytes(), 10).ok_or_else(
                        || {
                            RuntimeError::ValueError(
                                "invalid literal for int() with base 10".into(),
                            )
                        },
                    )?,
                ),
                _ => {
                    return Err(RuntimeError::Unsupported(
                        "custom/base/underscore int conversion is not implemented",
                    ));
                }
            },
            BuiltinType::Tuple => self.tuple_construct(class,value.cloned())?,
            BuiltinType::List => {
                let list = self.list(vec![])?;
                let root = self.root(Value::Object(list))?;
                self.list_initialize(list,value.cloned())?;
                root.get()?
            }
            BuiltinType::Dict => {
                let dict = self.dict()?;
                let root = self.root(Value::Object(dict))?;
                if let Some(value) = value {
                    self.dictionary_update_into(dict,value.clone())?;
                }
                for (key, value) in keywords {
                    self.dict_set(dict, Value::from(key), value)?;
                }
                root.get()?
            }
            BuiltinType::NoneType if value.is_none() => Value::None,
            BuiltinType::NotImplementedType if value.is_none() => Value::NotImplemented,
            _ => {
                return Err(RuntimeError::Unsupported(
                    "this builtin constructor is not implemented",
                ));
            }
        };
        self.root(result).map(Some)
    }

    /// Lazily create canonical identities. The cache is a tracing GC root.
    pub fn builtin_type(&self, kind: BuiltinType) -> RuntimeResult<ObjectHandle> {
        if let Some(handle) = self.cached_builtin_type(kind)? {
            return Ok(handle);
        }
        // Bootstrap the object/type cycle with low-level type_object, which does
        // not itself request builtin defaults or execute user callbacks.
        if self.cached_builtin_type(BuiltinType::Object)?.is_none() {
            let object = self.type_object(TypeMetadata {
                name: "object".into(),
                module: "builtins".into(),
                bases: vec![],
            })?;
            self.cache_builtin_type(BuiltinType::Object, object)?;
        }
        if self.cached_builtin_type(BuiltinType::Type)?.is_none() {
            let object = self.cached_builtin_type(BuiltinType::Object)?.unwrap();
            let typ = self.type_object(TypeMetadata {
                name: "type".into(),
                module: "builtins".into(),
                bases: vec![object],
            })?;
            self.cache_builtin_type(BuiltinType::Type, typ)?;
            self.set_metaclass(object, Some(typ))?;
            self.set_metaclass(typ, Some(typ))?;
            let constructor = self.builtin_function(NativeFunction {
                code: crate::type_construction::type_new,
                environment: None,
                metadata: FunctionMetadata {
                    name: "__new__".into(),
                    qualname: "type.__new__".into(),
                    module: "builtins".into(),
                    signature: Signature {
                        varargs: Some("arguments".into()),
                        varkw: Some("keywords".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })?;
            self.set_attr(typ, "__new__", Value::Object(constructor))?;
            self.bind_builtin_receiver(constructor, Value::Object(typ))?;
            self.initialize_type_call_slot(typ)?;
            self.install_object_bootstrap(object, typ)?;
            self.initialize_native_dir_type(BuiltinType::Object, object)?;
            self.initialize_native_dir_type(BuiltinType::Type, typ)?;
            self.initialize_union_type(BuiltinType::Type, typ)?;
            self.initialize_native_hash_type(BuiltinType::Object, object)?;
            self.initialize_native_hash_type(BuiltinType::Type, typ)?;
        }
        if let Some(handle) = self.cached_builtin_type(kind)? {
            return Ok(handle);
        }
        let parent = self.builtin_type(kind.parent())?;
        let typ = self.cached_builtin_type(BuiltinType::Type)?.unwrap();
        let class = self.type_object(TypeMetadata {
            name: kind.name().into(),
            module: if matches!(
                kind,
                BuiltinType::Template | BuiltinType::Interpolation | BuiltinType::TemplateIter
            ) {
                "string.templatelib".into()
            } else if matches!(
                kind,
                BuiltinType::TypeVar
                    | BuiltinType::TypeAliasType
                    | BuiltinType::ParamSpec
                    | BuiltinType::TypeVarTuple
                    | BuiltinType::ParamSpecArgs
                    | BuiltinType::ParamSpecKwargs
                    | BuiltinType::Generic
            ) {
                "typing".into()
            } else if matches!(kind,BuiltinType::ThreadLock|BuiltinType::ThreadRLock){
                "_thread".into()
            } else if matches!(kind,BuiltinType::RegexPattern|BuiltinType::RegexMatch){
                "re".into()
            } else if kind == BuiltinType::StatResult {
                "os".into()
            } else if matches!(kind, BuiltinType::Deque | BuiltinType::DequeIterator | BuiltinType::DequeReverseIterator | BuiltinType::DefaultDict) {
                "collections".into()
            } else if kind == BuiltinType::TimeStruct {
                "time".into()
            } else if kind == BuiltinType::SysFlags {
                "sys".into()
            } else if kind == BuiltinType::ArrayIterator {
                "array".into()
            } else if kind == BuiltinType::GenericAlias {
                "types".into()
            } else if kind == BuiltinType::Union {
                "typing".into()
            } else if matches!(kind,BuiltinType::ContextVar|BuiltinType::ContextToken|BuiltinType::Context) {
                "_contextvars".into()
            } else if kind==BuiltinType::TokenMissing {
                "Token".into()
            } else if matches!(kind,BuiltinType::ItertoolsCount|BuiltinType::ItertoolsRepeat|BuiltinType::ItertoolsCycle|BuiltinType::ItertoolsChain|BuiltinType::ItertoolsIslice|BuiltinType::ItertoolsStarmap|BuiltinType::ItertoolsFilterFalse|BuiltinType::ItertoolsBatched|BuiltinType::ItertoolsZipLongest|BuiltinType::ItertoolsPermutations|BuiltinType::ItertoolsProduct|BuiltinType::ItertoolsAccumulate|BuiltinType::ItertoolsTee|BuiltinType::ItertoolsGroupBy|BuiltinType::ItertoolsGrouper) {
                "itertools".into()
            } else if matches!(kind,BuiltinType::ReferenceType|BuiltinType::ProxyType|BuiltinType::CallableProxyType) {
                "weakref".into()
            } else {
                "builtins".into()
            },
            bases: if kind==BuiltinType::ExceptionGroup{vec![parent,self.builtin_type(BuiltinType::Exception)?]}else{vec![parent]},
        })?;
        self.set_metaclass(class, Some(typ))?;
        self.cache_builtin_type(kind, class)?;
        self.initialize_builtin_exception_layout(kind, class)?;
        if kind == BuiltinType::Module {
            self.initialize_native_dir_type(kind, class)?;
        }
        if kind == BuiltinType::Function { self.initialize_function_descriptor_type(class)?; }
        if kind == BuiltinType::Method {
            let constructor = self.builtin_function(NativeFunction {
                code: method_new,
                environment: Some(class),
                metadata: FunctionMetadata {
                    name: "__new__".into(),
                    qualname: "method.__new__".into(),
                    module: "builtins".into(),
                    signature: Signature {
                        varargs: Some("args".into()),
                        varkw: Some("kwargs".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })?;
            let _constructor = self.root(Value::Object(constructor))?;
            self.bind_builtin_receiver(constructor, Value::Object(class))?;
            self.set_attr(class, "__new__", Value::Object(constructor))?;
        }
        if let Some(doc) = builtin_docs::canonical_builtin_doc(kind) {
            self.set_attr(class,"__doc__",Value::from(doc))?;
        }
        if kind == BuiltinType::Int {self.initialize_integer_type(class)?;}
        if kind == BuiltinType::Float { self.initialize_float_type(class)?; }
        if kind == BuiltinType::Complex { self.initialize_complex_type(class)?; }
        if kind == BuiltinType::SysFlags { self.initialize_sys_flags_type(class)?; }
        if kind == BuiltinType::TimeStruct { self.initialize_time_struct_type(class)?; }
        self.initialize_range_type(kind,class)?;
        self.initialize_native_iterator_type(kind,class)?;
        if kind == BuiltinType::ByteArray { self.initialize_bytearray_type(class)?; }
        if kind == BuiltinType::Deque { self.initialize_deque_type(class)?; }
        if kind == BuiltinType::DefaultDict { self.initialize_defaultdict_type(class)?; }
        if kind == BuiltinType::MemoryView { self.initialize_memory_view_type(class)?; }
        if kind == BuiltinType::Slice { self.initialize_slice_type(class)?; }
        if kind == BuiltinType::Str {
            self.initialize_unicode_subclass_type(class)?;
            self.initialize_unicode_methods(class)?;
            self.initialize_unicode_translation_type(class)?;
            for (name, method) in [
                ("isidentifier", crate::strings::isidentifier as NativeCode),
                ("isalnum", crate::strings::isalnum),
                ("isascii", crate::strings::isascii),
                ("isupper", crate::strings::isupper),
                ("islower", crate::strings::islower),
                ("isdigit", crate::strings::isdigit),
            ] {
                let descriptor = self.method_descriptor(class, name, None, method)?;
                self.set_attr(class, name, Value::Object(descriptor))?;
            }
        }
        self.initialize_concrete_iterator_type(kind,class)?;
        self.initialize_regex_type(kind,class)?;
        self.initialize_context_type(kind,class)?;
        self.initialize_itertools_type(kind,class)?;
        self.initialize_generic_parameter_type(kind, class)?;
        self.initialize_descriptor_layout_type(kind,class)?;
        self.initialize_dictionary_subclass_type(kind,class)?;
        self.initialize_builtin_representation_slot(kind, class)?;
        self.initialize_dictionary_view_type(kind,class)?;
        self.initialize_tuple_subclass_type(kind,class)?;
        self.initialize_list_subclass_type(kind,class)?;
        self.initialize_set_subclass_type(kind, class)?;
        if kind==BuiltinType::GetSetDescriptor {self.initialize_getset_descriptor_type(class)?;}
        self.initialize_thread_lock_type(kind,class)?;
        if kind==BuiltinType::MemberDescriptor {self.initialize_member_descriptor_type(class)?;}
        self.initialize_type_alias_type(kind, class)?;
        self.initialize_generic_type(kind, class)?;
        self.initialize_union_type(kind, class)?;
        if kind == BuiltinType::ReferenceType { self.initialize_weak_reference_type(class)?; }
        self.initialize_weak_proxy_type(kind,class)?;
        self.initialize_exception_group_type(kind,class)?;
        if kind == BuiltinType::EllipsisType {
            self.set_attr(
                class,
                "__doc__",
                Value::from("The type of the Ellipsis singleton."),
            )?;
        }
        if matches!(
            kind,
            BuiltinType::List | BuiltinType::Dict | BuiltinType::Tuple | BuiltinType::Bytes
        ) {
            self.initialize_container_type(class, kind)?;
        }
        if kind == BuiltinType::BaseException {
            self.install_base_exception_bootstrap(class)?;
        }
        if kind == BuiltinType::ImportError {
            self.install_import_error_slots(class)?;
        }
        if kind == BuiltinType::KeyError {self.install_key_error_str_slot(class)?;}
        if kind == BuiltinType::StopIteration {
            self.install_stop_iteration_bootstrap(class)?;
        }
        if kind == BuiltinType::OSError {
            self.install_os_error_bootstrap(class)?;
        }
        if kind == BuiltinType::Property {
            self.set_attr(class, "__module__", Value::from("builtins"))?;
            self.set_attr(class, "__qualname__", Value::from("property"))?;
            self.initialize_property_type(class)?;
        }
        if kind == BuiltinType::Super {
            self.install_super_protocol(class)?;
        }
        if matches!(
            kind,
            BuiltinType::Template | BuiltinType::Interpolation | BuiltinType::TemplateIter
        ) {
            self.set_attr(class, "__module__", Value::from("string.templatelib"))?;
            self.set_attr(class, "__qualname__", Value::from(kind.name()))?;
        }
        if kind == BuiltinType::Interpolation {
            let names = self.tuple(
                ["value", "expression", "conversion", "format_spec"]
                    .into_iter()
                    .map(Value::from)
                    .collect(),
            )?;
            self.set_attr(class, "__match_args__", Value::Object(names))?;
        }
        self.initialize_native_hash_type(kind, class)?;
        Ok(class)
    }

    /// Build a typed exception. Legacy exception(name, message, cause) objects
    /// deliberately remain unclassified: spelling a name cannot forge a type.
    pub fn exception_of(
        &self,
        class: ObjectHandle,
        arguments: Vec<Value>,
        cause: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        let base = self.builtin_type(BuiltinType::BaseException)?;
        if !self.is_subclass(class, base)? {
            return Err(RuntimeError::TypeError(
                "exceptions must derive from BaseException".into(),
            ));
        }
        if let Some(group)=self.cached_builtin_type(BuiltinType::BaseExceptionGroup)?{if self.is_subclass(class,group)?{return self.create_exception_group(class,arguments,cause);}}
        if let Some(os_error) = self.cached_builtin_type(BuiltinType::OSError)? {
            if self.is_subclass(class, os_error)? {
                return self.create_os_error(class, arguments, cause, true);
            }
        }
        let import_message = match arguments.as_slice() {
            [message] if self.is_import_error_class(class)? => Some(message.clone()),
            _ => None,
        };
        let exception = self.typed_exception(class, arguments, cause)?;
        if let Some(message) = import_message {
            self.store_import_error_member(exception, crate::import_errors::ImportErrorMember::Message, message)?;
        }
        Ok(exception)
    }

    pub fn builtin_exception(
        &self,
        kind: BuiltinType,
        arguments: Vec<Value>,
        cause: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        self.exception_of(self.builtin_type(kind)?, arguments, cause)
    }

    pub fn exception_matches(
        &self,
        exception: ObjectHandle,
        class: ObjectHandle,
    ) -> RuntimeResult<bool> {
        let info = self.exception_info(exception)?;
        let base = self.builtin_type(BuiltinType::BaseException)?;
        if !self.is_subclass(class, base)? {
            return Err(RuntimeError::TypeError(
                "catching classes that do not inherit from BaseException is not allowed".into(),
            ));
        }
        match info.class {
            Some(actual) => self.is_subclass(actual, class),
            None => Ok(false),
        }
    }

    /// Match structured native error variants or an explicitly typed raised
    /// exception. Classification never uses an exception's type_name string.
    pub fn error_matches(&self, error: &RuntimeError, kind: BuiltinType) -> RuntimeResult<bool> {
        let class = self.builtin_type(kind)?;
        let actual = match error {
            RuntimeError::Raised(exception) => return self.exception_matches(*exception, class),
            RuntimeError::TypeError(_) | RuntimeError::Binding(_) | RuntimeError::Unhashable(_) => {
                BuiltinType::TypeError
            }
            RuntimeError::ValueError(_) => BuiltinType::ValueError,
            RuntimeError::IndexError(_) => BuiltinType::IndexError,
            RuntimeError::KeyError(_) => BuiltinType::KeyError,
            RuntimeError::OverflowError(_) => BuiltinType::OverflowError,
            RuntimeError::BufferError(_) => BuiltinType::BufferError,
            RuntimeError::ZeroDivisionError(_) => BuiltinType::ZeroDivisionError,
            RuntimeError::NameError(_) => BuiltinType::NameError,
            RuntimeError::UnboundLocalError(_) => BuiltinType::UnboundLocalError,
            RuntimeError::ImportError(_) => BuiltinType::ImportError,
            RuntimeError::ModuleNotFoundError(_) => BuiltinType::ModuleNotFoundError,
            RuntimeError::RuntimeError(_) => BuiltinType::RuntimeError,
            RuntimeError::AttributeMissing { .. } => BuiltinType::AttributeError,
            _ => return Ok(false),
        };
        self.is_subclass(self.builtin_type(actual)?, class)
    }
}

fn arity(arguments: &BoundCall, minimum: usize, maximum: usize, name: &str) -> RuntimeResult<()> {
    if (minimum..=maximum).contains(&arguments.varargs.len()) {
        Ok(())
    } else {
        Err(RuntimeError::TypeError(format!(
            "{name} expects {minimum}..={maximum} arguments"
        )))
    }
}
fn builtin_print(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    crate::print_values(heap, &arguments.varargs)?;
    Ok(Value::None)
}
fn builtin_len(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    arity(&arguments, 1, 1, "len")?;
    Ok(Value::Int(
        crate::length(heap, &arguments.varargs[0])?.into(),
    ))
}
fn builtin_getattr(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    arity(&arguments, 2, 3, "getattr")?;
    let Value::Unicode(name) = &arguments.varargs[1] else {
        return Err(RuntimeError::TypeError(
            "attribute name must be string".into(),
        ));
    };
    match heap.get_attribute(arguments.varargs[0].clone(), name) {
        Ok(value) => value.get(),
        Err(error)
            if heap.error_matches(&error, BuiltinType::AttributeError)?
                && arguments.varargs.len() == 3 =>
        {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            Ok(arguments.varargs[2].clone())
        }
        Err(error) => Err(error),
    }
}
fn builtin_setattr(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    arity(&arguments, 3, 3, "setattr")?;
    let Value::Unicode(name) = &arguments.varargs[1] else {
        return Err(RuntimeError::TypeError(
            "attribute name must be string".into(),
        ));
    };
    heap.set_attribute(
        arguments.varargs[0].clone(),
        name,
        arguments.varargs[2].clone(),
    )?;
    Ok(Value::None)
}
fn builtin_hasattr(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    arity(&arguments, 2, 2, "hasattr")?;
    let Value::Unicode(name) = &arguments.varargs[1] else {
        return Err(RuntimeError::TypeError(format!(
            "attribute name must be string, not '{}'",
            heap.type_metadata(heap.type_of(&arguments.varargs[1])?)?
                .name
        )));
    };
    match heap.get_attribute(arguments.varargs[0].clone(), name) {
        Ok(_) => Ok(Value::Bool(true)),
        Err(error) if heap.error_matches(&error, BuiltinType::AttributeError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            Ok(Value::Bool(false))
        }
        Err(error) => Err(error),
    }
}
fn builtin_delattr(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    arity(&arguments, 2, 2, "delattr")?;
    let Value::Unicode(name) = &arguments.varargs[1] else {
        return Err(RuntimeError::TypeError(format!(
            "attribute name must be string, not '{}'",
            heap.type_metadata(heap.type_of(&arguments.varargs[1])?)?
                .name
        )));
    };
    heap.delete_attribute(arguments.varargs[0].clone(), name)?;
    Ok(Value::None)
}
fn builtin_callable(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    if !arguments.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "callable() takes no keyword arguments".into(),
        ));
    }
    let [value] = arguments.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(format!(
            "callable() takes exactly one argument ({} given)",
            arguments.varargs.len()
        )));
    };
    heap.annotation_callable(value).map(Value::Bool)
}

fn method_new(
    heap: &mut Heap,
    class: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let Some((owner, values)) = arguments.varargs.split_first() else {
        return Err(RuntimeError::TypeError(
            "method.__new__(): not enough arguments".into(),
        ));
    };
    let Some(owner_type) = owner
        .object()
        .filter(|owner| heap.kind(*owner) == Ok(ObjectKind::Type))
    else {
        let name = heap.type_metadata(heap.type_of(owner)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "method.__new__(X): X is not a type object ({name})"
        )));
    };
    if Some(owner_type) != class {
        let name = heap.type_metadata(owner_type)?.name;
        return Err(RuntimeError::TypeError(format!(
            "method.__new__({name}): {name} is not a subtype of method"
        )));
    }
    if !arguments.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "method() takes no keyword arguments".into(),
        ));
    }
    let [function, receiver] = values else {
        return Err(RuntimeError::TypeError(format!(
            "method expected 2 arguments, got {}",
            values.len()
        )));
    };
    let function = match function.object() {
        Some(handle) if heap.annotation_callable(function)? => handle,
        _ => return Err(RuntimeError::TypeError("first argument must be callable".into())),
    };
    if matches!(receiver, Value::None) {
        return Err(RuntimeError::TypeError("instance must not be None".into()));
    }
    heap.bound_method(function, receiver.clone()).map(Value::Object)
}

pub(crate) fn builtin_isinstance(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    arity(&arguments, 2, 2, "isinstance")?;
    let value = &arguments.varargs[0];
    let mut classes = vec![arguments.varargs[1].clone()];
    while let Some(class) = classes.pop() {
        let Some(handle) = class.object() else {
            return Err(RuntimeError::TypeError(
                "isinstance() arg 2 must be a type or tuple of types".into(),
            ));
        };
        match heap.kind(handle)? {
            ObjectKind::Tuple => classes.extend(heap.tuple_items(handle)?.into_iter().rev()),
            ObjectKind::Union => classes.extend(
                heap.tuple_items(heap.union_info(handle)?.arguments)?
                    .into_iter()
                    .rev(),
            ),
            ObjectKind::GenericAlias => {
                return Err(RuntimeError::TypeError(
                    "isinstance() argument 2 cannot be a parameterized generic".into(),
                ));
            }
            ObjectKind::Type => {
                if !heap.uses_default_type_check(handle, "__instancecheck__")?
                    && let Some(result) = crate::invoke_special(
                    heap,
                    &class,
                    "__instancecheck__",
                    std::slice::from_ref(value),
                )? {
                    if crate::truthy(heap, &result.get()?)? {
                        return Ok(Value::Bool(true));
                    }
                    continue;
                }
                if heap.type_instance_matches(handle, value)? {
                    return Ok(Value::Bool(true));
                }
            }
            _ => {
                return Err(RuntimeError::TypeError(
                    "isinstance() arg 2 must be a type or tuple of types".into(),
                ));
            }
        }
    }
    Ok(Value::Bool(false))
}
fn builtin_iter(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    if !arguments.varkw.is_empty() {
        return Err(RuntimeError::TypeError("iter() takes no keyword arguments".into()));
    }
    match arguments.varargs.as_slice() {
        [value] => crate::iter_value(heap, value)?.get(),
        [callable, sentinel] => heap.callable_iterator(callable.clone(), sentinel.clone())?.get(),
        [] => Err(RuntimeError::TypeError("iter expected at least 1 argument, got 0".into())),
        values => Err(RuntimeError::TypeError(format!("iter expected at most 2 arguments, got {}", values.len()))),
    }
}
fn builtin_next(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    arity(&arguments, 1, 2, "next")?;
    if arguments.varargs.len() == 2 {
        crate::next_or_default(heap, &arguments.varargs[0], &arguments.varargs[1])?.get()
    } else {
        crate::next_value(heap, &arguments.varargs[0])?.get()
    }
}
