//! CPython-compatible ImportError member descriptors and initialization.
use crate::member_descriptors::{MemberDescriptorInfo, MemberStorage};
use crate::*;

#[derive(Clone, Copy, Debug)]
pub(crate) enum ImportErrorMember {
    Message,
    Name,
    Path,
    NameFrom,
}

impl ImportErrorMember {
    const ALL: [Self; 4] = [Self::Message, Self::Name, Self::Path, Self::NameFrom];

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "msg" => Some(Self::Message),
            "name" => Some(Self::Name),
            "path" => Some(Self::Path),
            "name_from" => Some(Self::NameFrom),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Message => "msg",
            Self::Name => "name",
            Self::Path => "path",
            Self::NameFrom => "name_from",
        }
    }

    pub(crate) fn doc(self) -> &'static str {
        match self {
            Self::Message => "exception message",
            Self::Name => "module name",
            Self::Path => "module path",
            Self::NameFrom => "name imported from module",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ImportErrorFields([Value; 4]);

impl Default for ImportErrorFields {
    fn default() -> Self {
        Self(std::array::from_fn(|_| Value::None))
    }
}

impl ImportErrorFields {
    pub(crate) fn get(&self, member: ImportErrorMember) -> &Value {
        &self.0[member as usize]
    }

    pub(crate) fn set(&mut self, member: ImportErrorMember, value: Value) {
        self.0[member as usize] = value;
    }

    pub(crate) fn edges(&self) -> impl Iterator<Item = &Value> {
        self.0.iter()
    }
}

impl Heap {
    pub(crate) fn is_import_error_class(&self, class: ObjectHandle) -> RuntimeResult<bool> {
        match self.cached_builtin_type(BuiltinType::ImportError)? {
            Some(import_error) => self.is_subclass(class, import_error),
            None => Ok(false),
        }
    }

    pub(crate) fn install_import_error_slots(&self, class: ObjectHandle) -> RuntimeResult<()> {
        for member in ImportErrorMember::ALL {
            let name = member.name();
            let descriptor = self.allocate_member_descriptor(MemberDescriptorInfo {
                owner: class,
                name: name.into(),
                name_value: Value::from(name),
                storage: MemberStorage::ImportError(member),
                qualname: None,
            })?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        for (name, code) in [
            ("__init__", import_error_init as NativeCode),
            ("__str__", import_error_str),
        ] {
            let slot = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(slot))?;
        }
        Ok(())
    }
}

fn import_error_init(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let exception = heap.native_method_receiver(env)?.object().expect("ImportError receiver");
    let mut fields = ImportErrorFields::default();
    if let [message] = call.varargs.as_slice() {
        fields.set(ImportErrorMember::Message, message.clone());
    }
    // BaseException initializes args first, including on a failed reinitialization.
    let args = heap.tuple(call.varargs)?;
    heap.set_exception_arguments_tuple(exception, args)?;
    for (name, value) in call.varkw {
        let member = match name.as_str() {
            "name" => ImportErrorMember::Name,
            "path" => ImportErrorMember::Path,
            "name_from" => ImportErrorMember::NameFrom,
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "ImportError() got an unexpected keyword argument '{name}'"
                )));
            }
        };
        fields.set(member, value);
    }
    heap.store_import_error_fields(exception, fields)?;
    Ok(Value::None)
}

fn import_error_str(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("ImportError.__str__() takes no arguments".into()));
    }
    let exception = heap.native_method_receiver(env)?.object().expect("ImportError receiver");
    let msg = heap.import_error_member(exception, ImportErrorMember::Message)?;
    if let Some(text) = heap.native_unicode(&msg)? {
        return Ok(Value::Unicode(text));
    }
    crate::ops::base_exception_representation(heap, exception, false).map(Value::from)
}
