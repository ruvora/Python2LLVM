//! Owner-thread context-local state. Contexts are real GC objects; coroutines
//! do not capture a context implicitly. An executor selects its context at each
//! synchronous source step and releases it before awaiting external I/O.
use crate::*;
use std::{collections::HashMap, rc::Rc};
mod protocol;
pub(crate) use protocol::contextvars_definition;
pub use protocol::initialize_contextvars;

#[derive(Clone, Debug)]
pub struct NativeContextVarInfo {
    pub name: String,
    pub default: Option<Value>,
}
impl NativeContextVarInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.default.iter().cloned().collect()
    }
}
#[derive(Debug)]
pub(crate) struct ContextMappingReference {
    pub handle: ObjectHandle,
}
#[derive(Clone, Debug)]
pub struct NativeContextInfo {
    pub(crate) mapping: Rc<ContextMappingReference>,
}
impl NativeContextInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        vec![Value::Object(self.mapping.handle)]
    }
}
#[derive(Clone, Debug)]
pub(crate) struct NativeContextMapping {
    pub values: HashMap<ObjectHandle, Value>,
}
impl NativeContextMapping {
    pub fn edges(&self) -> Vec<Value> {
        self.values
            .iter()
            .flat_map(|(key, value)| [Value::Object(*key), value.clone()])
            .collect()
    }
}
#[derive(Clone, Debug)]
pub struct NativeContextTokenInfo {
    pub variable: ObjectHandle,
    pub context: ObjectHandle,
    pub old_value: Option<Value>,
    pub used: bool,
}
impl NativeContextTokenInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        [Value::Object(self.variable), Value::Object(self.context)]
            .into_iter()
            .chain(self.old_value.iter().cloned())
            .collect()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextIterationKind {
    Keys,
    Values,
    Items,
}
impl ContextIterationKind {
    pub(crate) fn builtin(self) -> BuiltinType {
        match self {
            Self::Keys => BuiltinType::ContextKeysIterator,
            Self::Values => BuiltinType::ContextValuesIterator,
            Self::Items => BuiltinType::ContextItemsIterator,
        }
    }
}
#[derive(Clone, Debug)]
pub struct NativeContextIteratorInfo {
    pub(crate) mapping: Rc<ContextMappingReference>,
    pub(crate) keys: Vec<ObjectHandle>,
    pub index: usize,
    pub kind: ContextIterationKind,
}
impl NativeContextIteratorInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        vec![Value::Object(self.mapping.handle)]
    }
}

pub(crate) fn context_identity(handle: ObjectHandle) -> String {
    let identity = (u128::from(handle.heap_id()) << 64)
        | (u128::from(handle.generation()) << 32)
        | (handle.slot() as u128 + 1);
    format!("0x{identity:x}")
}

impl Heap {
    pub fn context_var_get(
        &self,
        variable: ObjectHandle,
        default: Option<Value>,
    ) -> RuntimeResult<RootGuard> {
        if let Some(value) = &default {
            self.validate(value)?;
        }
        let info = self.context_var_info(variable)?;
        let context = self.context_info(self.current_context()?)?;
        let value = self
            .context_map_get(context.mapping.handle, variable)?
            .or(default)
            .or(info.default);
        match value {
            Some(value) => self.root(value),
            None => {
                let error = self.builtin_exception(
                    BuiltinType::LookupError,
                    vec![Value::Object(variable)],
                    None,
                )?;
                Err(self.raise(error)?)
            }
        }
    }
    pub fn context_var_set(
        &self,
        variable: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<RootGuard> {
        self.context_var_info(variable)?;
        self.validate(&value)?;
        let context = self.current_context()?;
        let old_value = {
            let info = self.context_info(context)?;
            self.context_map_get(info.mapping.handle, variable)?
        };
        // Allocate/root the token before mutating: failed allocation never
        // exposes a partially applied assignment.
        let token = self.allocate_context_token(NativeContextTokenInfo {
            variable,
            context,
            old_value,
            used: false,
        })?;
        let token = self.root(Value::Object(token))?;
        self.context_map_store(context, variable, Some(value))?;
        Ok(token)
    }
    pub fn context_var_reset(
        &self,
        variable: ObjectHandle,
        token: ObjectHandle,
    ) -> RuntimeResult<()> {
        self.context_var_info(variable)?;
        let info = self.context_token_info(token)?;
        if info.used {
            return Err(RuntimeError::RuntimeError(format!(
                "{} has already been used once",
                self.context_repr(token)?
            )));
        }
        if info.variable != variable {
            return Err(RuntimeError::ValueError(format!(
                "{} was created by a different ContextVar",
                self.context_repr(token)?
            )));
        }
        if info.context != self.current_context()? {
            return Err(RuntimeError::ValueError(format!(
                "{} was created in a different Context",
                self.context_repr(token)?
            )));
        }
        self.context_map_store(info.context, variable, info.old_value)?;
        self.context_mark_token_used(token)
    }
    fn context_key(&self, key: &Value) -> RuntimeResult<ObjectHandle> {
        self.validate(key)?;
        match key.object() {
            Some(h) if self.kind(h)? == ObjectKind::ContextVar => Ok(h),
            _ => Err(RuntimeError::TypeError(format!(
                "a ContextVar key was expected, got {}",
                crate::formatting::representation_value(self, key)?
            ))),
        }
    }
    pub fn context_get(
        &self,
        context: ObjectHandle,
        key: &Value,
        default: Value,
    ) -> RuntimeResult<RootGuard> {
        self.validate(&default)?;
        let key = self.context_key(key)?;
        let info = self.context_info(context)?;
        self.root(
            self.context_map_get(info.mapping.handle, key)?
                .unwrap_or(default),
        )
    }
    pub fn context_item(&self, context: ObjectHandle, key: &Value) -> RuntimeResult<RootGuard> {
        let key = self.context_key(key)?;
        let info = self.context_info(context)?;
        match self.context_map_get(info.mapping.handle, key)? {
            Some(value) => self.root(value),
            None => {
                let error =
                    self.builtin_exception(BuiltinType::KeyError, vec![Value::Object(key)], None)?;
                Err(self.raise(error)?)
            }
        }
    }
    pub fn context_contains(&self, context: ObjectHandle, key: &Value) -> RuntimeResult<bool> {
        let key = self.context_key(key)?;
        let info = self.context_info(context)?;
        Ok(self.context_map_get(info.mapping.handle, key)?.is_some())
    }
    pub fn context_len(&self, context: ObjectHandle) -> RuntimeResult<usize> {
        self.context_map_len(self.context_info(context)?.mapping.handle)
    }
    pub fn context_iterator(
        &self,
        context: ObjectHandle,
        kind: ContextIterationKind,
    ) -> RuntimeResult<RootGuard> {
        let info = self.context_info(context)?;
        let keys = self
            .context_map_entries(info.mapping.handle)?
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        let iterator = self.allocate_context_iterator(NativeContextIteratorInfo {
            mapping: info.mapping,
            keys,
            index: 0,
            kind,
        })?;
        self.root(Value::Object(iterator))
    }
    pub fn context_iterator_next(&self, iterator: ObjectHandle) -> RuntimeResult<Value> {
        let info = self.context_iterator_info(iterator)?;
        let Some(key) = info.keys.get(info.index).copied() else {
            let error = self.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
            return Err(self.raise(error)?);
        };
        let value = match info.kind {
            ContextIterationKind::Keys => Value::Object(key),
            ContextIterationKind::Values => self
                .context_map_get(info.mapping.handle, key)?
                .expect("snapshot key"),
            ContextIterationKind::Items => Value::Object(self.tuple(vec![
                    Value::Object(key),
                    self.context_map_get(info.mapping.handle, key)?
                        .expect("snapshot key"),
                ])?),
        };
        self.context_iterator_advance(iterator)?;
        Ok(value)
    }
    pub fn context_equal(&self, context: ObjectHandle, other: &Value) -> RuntimeResult<Value> {
        let _operation = self.begin_context_operation()?;
        self.validate(other)?;
        let Some(other) = other
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Context))
        else {
            return Ok(Value::NotImplemented);
        };
        let left = self.context_info(context)?;
        let right = self.context_info(other)?;
        if left.mapping.handle == right.mapping.handle {
            return Ok(Value::Bool(true));
        }
        let _roots = [
            self.root(Value::Object(left.mapping.handle))?,
            self.root(Value::Object(right.mapping.handle))?,
        ];
        if self.context_map_len(left.mapping.handle)?
            != self.context_map_len(right.mapping.handle)?
        {
            return Ok(Value::Bool(false));
        }
        for (key, value) in self.context_map_entries(left.mapping.handle)? {
            let Some(other) = self.context_map_get(right.mapping.handle, key)? else {
                return Ok(Value::Bool(false));
            };
            if value.object().is_some() && value.object() == other.object() {
                continue;
            }
            if matches!(&value,Value::Float(f)if f.is_nan())
                || matches!(&other,Value::Float(f)if f.is_nan())
            {
                return Err(RuntimeError::Unsupported(
                    "NaN context value equality requires boxed float object identities",
                ));
            }
            if !truthy(
                self,
                &crate::compare_values(self, value, other, crate::Comparison::Equal)?,
            )? {
                return Ok(Value::Bool(false));
            }
        }
        Ok(Value::Bool(true))
    }
    pub(crate) fn context_repr(&self, handle: ObjectHandle) -> RuntimeResult<String> {
        let _operation = self.begin_context_operation()?;
        Ok(match self.kind(handle)? {
            ObjectKind::Context => format!(
                "<_contextvars.Context object at {}>",
                context_identity(handle)
            ),
            ObjectKind::ContextVar => {
                let info = self.context_var_info(handle)?;
                let name = crate::formatting::representation_value(self, &Value::from(info.name))?;
                let default = info
                    .default
                    .map(|value| {
                        crate::formatting::representation_value(self, &value)
                            .map(|s| format!(" default={s}"))
                    })
                    .transpose()?
                    .unwrap_or_default();
                format!(
                    "<ContextVar name={name}{default} at {}>",
                    context_identity(handle)
                )
            }
            ObjectKind::ContextToken => {
                let info = self.context_token_info(handle)?;
                format!(
                    "<Token{} var={} at {}>",
                    if info.used { " used" } else { "" },
                    self.context_repr(info.variable)?,
                    context_identity(handle)
                )
            }
            ObjectKind::ContextMissing => "<Token.MISSING>".into(),
            ObjectKind::ContextIterator => format!(
                "<{} object at {}>",
                self.context_iterator_info(handle)?.kind.builtin().name(),
                context_identity(handle)
            ),
            _ => return Err(RuntimeError::TypeError("expected context object".into())),
        })
    }
}
