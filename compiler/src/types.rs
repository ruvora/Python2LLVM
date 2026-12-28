use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DictViewKind {
    Keys,
    Values,
    Items,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Type {
    Int,
    Float,
    Bool,
    None,
    Str,
    Bytes,
    List(Box<Type>),
    Tuple(Vec<Type>),
    TupleVar(Box<Type>),
    Dict(Box<Type>, Box<Type>),
    DictView(DictViewKind, Box<Type>),
    Set(Box<Type>),
    Union(Vec<Type>),
    Function(Vec<Type>, Box<Type>),
    Range,
    Error,
    ExceptionClass(String),
    ErrorType,
    Traceback,
    Class(String),
    ClassObject(String),
    Coroutine(Box<Type>),
    Task(Box<Type>),
    Thread(Box<Type>),
    Queue(Box<Type>),
    Generator(Box<Type>, Box<Type>, Box<Type>),
    Native {
        name: String,
        rust_path: String,
        send: bool,
    },
    ModuleState,
    ModuleEpoch,
}

impl Type {
    pub fn tuple_concat_type(&self, other: &Type) -> Option<Type> {
        match (self, other) {
            (Type::Tuple(left), Type::Tuple(right)) if left.len() + right.len() <= 12 => {
                Some(Type::Tuple(left.iter().chain(right).cloned().collect()))
            }
            (Type::Tuple(_) | Type::TupleVar(_), Type::Tuple(_) | Type::TupleVar(_)) => {
                let mut items = self.tuple_elements()?;
                items.extend(other.tuple_elements()?);
                Some(Type::TupleVar(Box::new(if items.is_empty() {
                    Type::None
                } else {
                    Type::union(items)
                })))
            }
            _ => None,
        }
    }
    pub fn tuple_repeat_type(&self) -> Option<Type> {
        let items = self.tuple_elements()?;
        Some(Type::TupleVar(Box::new(if items.is_empty() {
            Type::None
        } else {
            Type::union(items)
        })))
    }
    fn tuple_elements(&self) -> Option<Vec<Type>> {
        match self {
            Type::Tuple(items) => Some(items.clone()),
            Type::TupleVar(item) => Some(vec![(**item).clone()]),
            _ => None,
        }
    }
    pub fn is_exception(&self) -> bool {
        matches!(self, Type::Error | Type::ExceptionClass(_))
    }
    pub fn graph_bearing(&self) -> bool {
        match self {
            Type::Int
            | Type::Float
            | Type::Bool
            | Type::None
            | Type::Str
            | Type::Bytes
            | Type::Range
            | Type::ClassObject(_)
            | Type::ErrorType
            | Type::Traceback => false,
            Type::Tuple(items) | Type::Union(items) => items.iter().any(Type::graph_bearing),
            Type::TupleVar(item) => item.graph_bearing(),
            _ => true,
        }
    }
    pub fn union(types: impl IntoIterator<Item = Type>) -> Self {
        let mut alternatives = Vec::new();
        for ty in types {
            match ty {
                Type::Union(items) => alternatives.extend(items),
                item => alternatives.push(item),
            }
        }
        alternatives.sort();
        alternatives.dedup();
        if alternatives.len() == 1 {
            alternatives.pop().unwrap()
        } else {
            Self::Union(alternatives)
        }
    }

    pub fn accepts(&self, source: &Type) -> bool {
        if self == source {
            return true;
        }
        match (self, source) {
            (Type::Error, Type::ExceptionClass(_)) => true,
            (Type::Union(expected), Type::Union(actual)) => actual
                .iter()
                .all(|item| expected.iter().any(|ty| ty.accepts(item))),
            (Type::Union(expected), actual) => expected.iter().any(|ty| ty.accepts(actual)),
            (Type::TupleVar(expected), Type::Tuple(actual)) => {
                actual.iter().all(|item| expected.accepts(item))
            }
            (Type::TupleVar(expected), Type::TupleVar(actual)) => expected.accepts(actual),
            // Mutable containers are invariant. A shared list[int] cannot become
            // list[int | str] because a later write would invalidate its aliases.
            _ => false,
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Type::Int | Type::Float | Type::Bool)
    }
    pub fn supports_ordering(&self) -> bool {
        match self {
            Type::Int | Type::Float | Type::Bool | Type::Str | Type::Bytes | Type::None => true,
            Type::List(item) | Type::TupleVar(item) => item.supports_ordering(),
            Type::Tuple(items) | Type::Union(items) => items.iter().all(Type::supports_ordering),
            Type::DictView(DictViewKind::Keys | DictViewKind::Items, _) => true,
            _ => false,
        }
    }

    pub fn is_hashable(&self) -> bool {
        match self {
            Type::Int
            | Type::Float
            | Type::Bool
            | Type::None
            | Type::Str
            | Type::Bytes
            | Type::ErrorType => true,
            Type::Tuple(items) | Type::Union(items) => items.iter().all(Type::is_hashable),
            Type::TupleVar(item) => item.is_hashable(),
            _ => false,
        }
    }

    pub fn iterable_element(&self) -> Option<Type> {
        match self {
            Type::List(item) | Type::Set(item) | Type::TupleVar(item) => Some((**item).clone()),
            Type::Dict(key, _) => Some((**key).clone()),
            Type::DictView(_, item) => Some((**item).clone()),
            Type::Tuple(items) if !items.is_empty() => Some(Type::union(items.clone())),
            Type::Str => Some(Type::Str),
            Type::Bytes => Some(Type::Int),
            Type::Range => Some(Type::Int),
            Type::Generator(item, _, _) => Some((**item).clone()),
            _ => None,
        }
    }

    pub fn is_thread_safe_value(&self) -> bool {
        match self {
            Type::Native { send, .. } => *send,
            Type::ModuleState | Type::ModuleEpoch => true,
            Type::Int
            | Type::Float
            | Type::Bool
            | Type::None
            | Type::Str
            | Type::Bytes
            | Type::Range
            | Type::Error
            | Type::ExceptionClass(_)
            | Type::ErrorType
            | Type::Traceback => true,
            Type::List(item)
            | Type::Set(item)
            | Type::TupleVar(item)
            | Type::Thread(item)
            | Type::Queue(item) => item.is_thread_safe_value(),
            Type::Dict(key, value) => key.is_thread_safe_value() && value.is_thread_safe_value(),
            Type::Tuple(items) | Type::Union(items) => items.iter().all(Type::is_thread_safe_value),
            _ => false,
        }
    }

    pub fn is_thread_safe_in(
        &self,
        classes: &std::collections::BTreeMap<String, crate::classes::ClassInfo>,
    ) -> bool {
        fn check(
            ty: &Type,
            classes: &std::collections::BTreeMap<String, crate::classes::ClassInfo>,
            visiting: &mut std::collections::BTreeSet<String>,
        ) -> bool {
            match ty {
                Type::Class(base) => {
                    let cases = classes
                        .values()
                        .filter(|class| class.mro.contains(base))
                        .collect::<Vec<_>>();
                    !cases.is_empty()
                        && cases.into_iter().all(|class| {
                            if !visiting.insert(class.name.clone()) {
                                return true;
                            }
                            let safe = class.fields.values().all(|ty| check(ty, classes, visiting));
                            visiting.remove(&class.name);
                            safe
                        })
                }
                Type::ClassObject(_) => true,
                Type::List(item)
                | Type::Set(item)
                | Type::TupleVar(item)
                | Type::Thread(item)
                | Type::Queue(item) => check(item, classes, visiting),
                Type::Dict(key, value) => {
                    check(key, classes, visiting) && check(value, classes, visiting)
                }
                Type::Tuple(items) | Type::Union(items) => {
                    items.iter().all(|item| check(item, classes, visiting))
                }
                _ => ty.is_thread_safe_value(),
            }
        }
        check(self, classes, &mut std::collections::BTreeSet::new())
    }
}

impl fmt::Display for Type {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::Native { name, .. } => output.write_str(name),
            Type::ModuleState => output.write_str("<internal module state>"),
            Type::ModuleEpoch => output.write_str("<internal module epoch>"),
            Type::Int => output.write_str("int"),
            Type::Float => output.write_str("float"),
            Type::Bool => output.write_str("bool"),
            Type::None => output.write_str("None"),
            Type::Str => output.write_str("str"),
            Type::Bytes => output.write_str("bytes"),
            Type::List(item) => write!(output, "list[{item}]"),
            Type::Set(item) => write!(output, "set[{item}]"),
            Type::Dict(key, value) => write!(output, "dict[{key}, {value}]"),
            Type::DictView(kind, item) => write!(
                output,
                "{}[{item}]",
                match kind {
                    DictViewKind::Keys => "KeysView",
                    DictViewKind::Values => "ValuesView",
                    DictViewKind::Items => "ItemsView",
                }
            ),
            Type::Tuple(items) => {
                output.write_str("tuple[")?;
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        output.write_str(", ")?;
                    }
                    write!(output, "{item}")?;
                }
                output.write_str("]")
            }
            Type::TupleVar(item) => write!(output, "tuple[{item}, ...]"),
            Type::Union(items) => {
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        output.write_str(" | ")?;
                    }
                    write!(output, "{item}")?;
                }
                Ok(())
            }
            Type::Function(parameters, result) => {
                output.write_str("Callable[[")?;
                for (index, parameter) in parameters.iter().enumerate() {
                    if index > 0 {
                        output.write_str(", ")?;
                    }
                    write!(output, "{parameter}")?;
                }
                write!(output, "], {result}]")
            }
            Type::Range => output.write_str("range"),
            Type::Error => output.write_str("Exception"),
            Type::ExceptionClass(name) => output.write_str(name),
            Type::ErrorType => output.write_str("type[Exception]"),
            Type::Traceback => output.write_str("TracebackType"),
            Type::Class(name) => output.write_str(name),
            Type::ClassObject(name) => write!(output, "type[{name}]"),
            Type::Coroutine(result) => write!(output, "Coroutine[{result}]"),
            Type::Task(result) => write!(output, "Task[{result}]"),
            Type::Thread(result) => write!(output, "Thread[{result}]"),
            Type::Queue(item) => write!(output, "Queue[{item}]"),
            Type::Generator(yielded, sent, result) => {
                write!(output, "Generator[{yielded}, {sent}, {result}]")
            }
        }
    }
}
