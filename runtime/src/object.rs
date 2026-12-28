include!("object_core.rs");

#[derive(Clone)]
pub struct ClassToken {
    name: Arc<ClassTokenData>,
    epoch: Option<crate::ModuleEpoch>,
    dependencies: Vec<crate::ModuleEpoch>,
}
struct ClassTokenData {
    name: String,
    members: Mutex<std::collections::HashMap<String, crate::MethodToken>>,
}

impl ClassToken {
    pub fn new(name: &str) -> Self {
        Self {
            name: Arc::new(ClassTokenData {
                name: name.to_owned(),
                members: Mutex::new(std::collections::HashMap::new()),
            }),
            epoch: None,
            dependencies: Vec::new(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name.name
    }
    pub fn with_module_epoch(mut self, epoch: Option<crate::ModuleEpoch>) -> Self {
        self.epoch = epoch;
        self
    }
    pub fn with_dependency_epochs(mut self, epochs: Vec<crate::ModuleEpoch>) -> Self {
        self.dependencies = epochs;
        self
    }
    pub fn module_epoch(&self) -> Option<crate::ModuleEpoch> {
        self.epoch
            .clone()
            .map(|epoch| epoch.with_dependencies(self.dependencies.clone()))
    }
    pub fn ensure_current(&self) -> PyResult<()> {
        if let Some(epoch) = &self.epoch {
            epoch.ensure_current()?;
        }
        for dependency in &self.dependencies {
            dependency.ensure_current()?;
        }
        Ok(())
    }
    pub fn checked_name(&self) -> PyResult<String> {
        self.ensure_current()?;
        Ok(self.name().to_owned())
    }
    pub fn member_token(&self, name: &str) -> PyResult<crate::MethodToken> {
        self.ensure_current()?;
        Ok(self
            .name
            .members
            .lock()
            .map_err(|_| PyError::runtime("class member identities were poisoned"))?
            .entry(name.to_owned())
            .or_insert_with(crate::MethodToken::new)
            .clone())
    }
}

impl PyDisplay for ClassToken {
    fn py_repr(&self) -> PyResult<String> {
        self.ensure_current()?;
        Ok(format!("<class '{}'>", self.checked_name()?))
    }
}

impl PyTruth for ClassToken {
    fn truthy(&self) -> PyResult<bool> {
        self.ensure_current()?;
        Ok(true)
    }
}

impl PyIdentity for ClassToken {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        self.ensure_current()?;
        other.ensure_current()?;
        Ok(Arc::ptr_eq(&self.name, &other.name))
    }

    fn object_identity(&self) -> Option<usize> {
        Some(Arc::as_ptr(&self.name) as usize)
    }
}

impl PyEq for ClassToken {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        self.py_is(other)
    }

    fn equality_identity(&self) -> Option<usize> {
        self.object_identity()
    }
}

impl PyKey for ClassToken {
    fn validate_key(&self) -> PyResult<()> {
        self.ensure_current()
    }
    fn key_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.name, &other.name)
    }

    fn key_hash(&self) -> u64 {
        let mut state = DefaultHasher::new();
        state.write_u8(5);
        state.write_usize(Arc::as_ptr(&self.name) as usize);
        state.finish()
    }
}

pub fn read_class(slot: &Global<ClassToken>, name: &str) -> PyResult<ClassToken> {
    let token = slot.lookup()?.ok_or_else(|| {
        PyError::new_named(
            ErrorKind::NameError,
            format!("class {name:?} is not defined"),
            name,
        )
    })?;
    token.ensure_current()?;
    Ok(token)
}

pub fn class_token_epoch(token: ClassToken) -> ClassToken {
    token.with_module_epoch(crate::current_module_epoch())
}

pub fn class_matches(token: &ClassToken, slot: &Global<ClassToken>) -> PyResult<bool> {
    match slot.lookup()? {
        Some(actual) => token.py_is(&actual),
        None => Ok(false),
    }
}

pub fn class_type_error<T>(message: &str) -> PyResult<T> {
    Err(PyError::new(ErrorKind::TypeError, message))
}

pub fn attribute_error<T>(class: &str, field: &str) -> PyResult<T> {
    Err(PyError::new(
        ErrorKind::AttributeError,
        format!("{class:?} has no initialized attribute {field:?}"),
    ))
}

pub fn has_attribute_result<T>(result: PyResult<T>) -> PyResult<bool> {
    match result {
        Ok(_) => Ok(true),
        Err(error) if error.kind == ErrorKind::AttributeError => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn attribute_result_or<T>(result: PyResult<T>, default: T) -> PyResult<T> {
    match result {
        Ok(value) => Ok(value),
        Err(error) if error.kind == ErrorKind::AttributeError => Ok(default),
        Err(error) => Err(error),
    }
}

pub fn class_has_field<T: Clone>(defaults: &[&Global<T>]) -> PyResult<bool> {
    for slot in defaults {
        if slot.lookup()?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn object_has_field<T: Clone>(own: &Global<T>, defaults: &[&Global<T>]) -> PyResult<bool> {
    if own.lookup()?.is_some() {
        return Ok(true);
    }
    class_has_field(defaults)
}

pub fn read_class_field<T: Clone>(
    defaults: &[&Global<T>],
    class_name: &str,
    field: &str,
) -> PyResult<T> {
    for slot in defaults {
        if let Some(value) = slot.lookup()? {
            return Ok(value);
        }
    }
    Err(PyError::new(
        ErrorKind::AttributeError,
        format!("class {class_name:?} has no initialized attribute {field:?}"),
    ))
}

pub fn read_object_field<T: Clone>(
    own: &Global<T>,
    defaults: &[&Global<T>],
    class_name: &str,
    field: &str,
) -> PyResult<T> {
    if let Some(value) = own.lookup()? {
        return Ok(value);
    }
    read_class_field(defaults, class_name, field)
}

pub fn truth_from_length(length: i64) -> PyResult<bool> {
    validate_length(length).map(|length| length != 0)
}

pub fn validate_length(length: i64) -> PyResult<i64> {
    if length < 0 {
        return Err(PyError::new(
            ErrorKind::ValueError,
            "__len__() must return a nonnegative integer",
        ));
    }
    Ok(length)
}

pub fn class_cast_error<T>(expected: &str) -> PyResult<T> {
    Err(PyError::new(
        ErrorKind::TypeError,
        format!("object does not have expected class {expected}"),
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExceptionType {
    kind: ErrorKind,
    custom_class: Option<Arc<crate::error::CustomExceptionClass>>,
}

impl ExceptionType {
    pub fn new(kind: ErrorKind) -> Self {
        Self {
            kind,
            custom_class: None,
        }
    }

    pub fn from_error(error: &PyError) -> Self {
        Self {
            kind: error.kind,
            custom_class: error.custom_class.clone(),
        }
    }

    pub fn custom(kind: ErrorKind, name: &str, display_name: &str, mro: &[&str]) -> Self {
        Self {
            kind,
            custom_class: Some(Arc::new(crate::error::CustomExceptionClass {
                name: name.into(),
                display_name: display_name.into(),
                mro: mro.iter().map(|name| (*name).to_owned()).collect(),
                epoch: crate::current_module_epoch(),
            })),
        }
    }

    pub fn with_module_epoch(mut self, epoch: Option<crate::ModuleEpoch>) -> Self {
        if let Some(class) = &mut self.custom_class {
            Arc::make_mut(class).epoch = epoch;
        }
        self
    }
    pub fn ensure_current(&self) -> PyResult<()> {
        if let Some(epoch) = self
            .custom_class
            .as_ref()
            .and_then(|class| class.epoch.as_ref())
        {
            epoch.ensure_current()?;
        }
        Ok(())
    }
    pub fn checked_name(&self) -> PyResult<String> {
        self.ensure_current()?;
        Ok(self.name())
    }
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub fn name(&self) -> String {
        self.custom_class
            .as_ref()
            .map(|class| class.display_name.clone())
            .unwrap_or_else(|| self.kind.to_string())
    }

    pub fn is_subclass(&self, selector: &str) -> bool {
        let mut error = PyError::new(self.kind, "");
        error.custom_class = self.custom_class.clone();
        error.matches(selector)
    }
}

impl PyDisplay for ExceptionType {
    fn py_repr(&self) -> PyResult<String> {
        Ok(format!("<class '{}'>", self.name()))
    }
}

impl PyTruth for ExceptionType {
    fn truthy(&self) -> PyResult<bool> {
        self.ensure_current()?;
        Ok(true)
    }
}

impl PyEq for ExceptionType {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        self.ensure_current()?;
        other.ensure_current()?;
        Ok(self == other)
    }
}

impl PyIdentity for ExceptionType {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        self.ensure_current()?;
        other.ensure_current()?;
        Ok(self == other)
    }
}

impl PyKey for ExceptionType {
    fn key_eq(&self, other: &Self) -> bool {
        self == other
    }

    fn key_hash(&self) -> u64 {
        let mut state = DefaultHasher::new();
        state.write_u8(6);
        state.write_u64(self.kind as u64);
        if let Some(class) = &self.custom_class {
            state.write(class.name.as_bytes());
            if let Some(epoch) = &class.epoch {
                let (identity, generation) = epoch.identity();
                state.write_usize(identity);
                state.write_u64(generation);
            }
        }
        state.finish()
    }
}

#[derive(Clone, Debug)]
pub struct Traceback {
    frames: Arc<Vec<Frame>>,
}

impl Traceback {
    pub fn from_error(error: &PyError) -> Self {
        Self {
            frames: error.traceback_arc(),
        }
    }

    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }
    pub(crate) fn shared_frames(&self) -> Arc<Vec<Frame>> {
        self.frames.clone()
    }
}

impl PyDisplay for Traceback {
    fn py_repr(&self) -> PyResult<String> {
        Ok("<traceback object>".to_owned())
    }
}

impl PyTruth for Traceback {
    fn truthy(&self) -> PyResult<bool> {
        Ok(true)
    }
}

impl PyEq for Traceback {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        self.py_is(other)
    }
}

impl PyIdentity for Traceback {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(Arc::ptr_eq(&self.frames, &other.frames))
    }
}
