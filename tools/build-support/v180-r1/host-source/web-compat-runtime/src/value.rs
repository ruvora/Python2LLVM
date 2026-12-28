use crate::BindError;
use num_bigint::BigInt;
use num_traits::FromPrimitive;
use std::rc::Rc;
use std::thread::ThreadId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ObjectHandle {
    pub(crate) heap: u64,
    pub(crate) slot: usize,
    pub(crate) generation: u64,
    pub(crate) owner: ThreadId,
}

impl ObjectHandle {
    pub fn heap_id(self) -> u64 {
        self.heap
    }
    pub fn slot(self) -> usize {
        self.slot
    }
    pub fn generation(self) -> u64 {
        self.generation
    }
    pub fn owner_thread(self) -> ThreadId {
        self.owner
    }
}

/// Primitive values or a shared arena identity. Cloning never clones an object graph.
#[derive(Clone, Debug)]
pub enum Value {
    None,
    /// The sole native NotImplemented value, distinct from None and errors.
    NotImplemented,
    Bool(bool),
    Int(BigInt),
    Float(f64),
    Unicode(Rc<str>),
    Bytes(Rc<[u8]>),
    Object(ObjectHandle),
}

impl Value {
    pub fn object(&self) -> Option<ObjectHandle> {
        match self {
            Self::Object(handle) => Some(*handle),
            _ => None,
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Self::None => "None",
            Self::NotImplemented => "NotImplementedType",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Unicode(_) => "str",
            Self::Bytes(_) => "bytes",
            Self::Object(_) => "object",
        }
    }
    fn integer_key(&self) -> Option<BigInt> {
        match self {
            Self::Int(n) => Some(n.clone()),
            Self::Bool(b) => Some(BigInt::from(u8::from(*b))),
            Self::Float(f) if f.is_finite() && f.fract() == 0.0 => BigInt::from_f64(*f),
            _ => None,
        }
    }
}

/// Primitive equality plus object identity. Container/custom __eq__ dispatch is not implemented.
impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        if let (Some(a), Some(b)) = (self.integer_key(), other.integer_key()) {
            return a == b;
        }
        match (self, other) {
            (Self::None, Self::None) => true,
            (Self::NotImplemented, Self::NotImplemented) => true,
            (Self::Float(a), Self::Float(b)) => a == b,
            (Self::Unicode(a), Self::Unicode(b)) => a == b,
            (Self::Bytes(a), Self::Bytes(b)) => a == b,
            (Self::Object(a), Self::Object(b)) => a == b,
            _ => false,
        }
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Self::Int(value.into())
    }
}
impl From<BigInt> for Value {
    fn from(value: BigInt) -> Self {
        Self::Int(value)
    }
}
impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}
impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::Unicode(Rc::from(value))
    }
}
impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::Unicode(Rc::from(value))
    }
}
impl From<Vec<u8>> for Value {
    fn from(value: Vec<u8>) -> Self {
        Self::Bytes(Rc::from(value))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeError {
    NameError(String),
    UnboundLocalError(String),
    Raised(ObjectHandle),
    AttributeMissing {
        object: ObjectHandle,
        name: String,
    },
    WrongThread {
        expected: ThreadId,
        actual: ThreadId,
    },
    ForeignHeap {
        expected: u64,
        actual: u64,
    },
    StaleHandle(ObjectHandle),
    HeapDropped,
    RootReleased,
    Unhashable(&'static str),
    Unsupported(&'static str),
    TypeError(String),
    IndexError(String),
    KeyError(String),
    OverflowError(String),
    BufferError(String),
    ValueError(String),
    ZeroDivisionError(String),
    ImportError(String),
    ModuleNotFoundError(String),
    RuntimeError(String),
    Binding(BindError),
    BorrowConflict,
}

impl std::fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for RuntimeError {}
pub type RuntimeResult<T> = Result<T, RuntimeError>;
