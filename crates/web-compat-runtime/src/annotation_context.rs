//! Private AOT annotation execution state. No source evaluator is stored here.
use crate::{Heap, ObjectHandle, ObjectKind, RuntimeError, RuntimeResult, Value};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationMode {
    Value,
    String,
    ForwardRef,
}
#[derive(Clone, Debug)]
pub struct AnnotationContextSpec {
    pub mode: AnnotationMode,
    pub allow_evaluation: bool,
    pub owner: Value,
    /// The exact exposed globals dictionary: copied known namespace or empty.
    pub lookup_dict: ObjectHandle,
    /// Actual source globals retained for later ForwardRef reevaluation.
    pub origin_globals: Option<ObjectHandle>,
    pub captured_builtins: Value,
    pub original_closure: Option<ObjectHandle>,
    pub fake_closure: Option<ObjectHandle>,
    pub override_locals: Option<ObjectHandle>,
    pub type_params: Option<ObjectHandle>,
    pub extra_names: Option<ObjectHandle>,
}
impl AnnotationContextSpec {
    pub(crate) fn edges(&self) -> Vec<Value> {
        [
            Value::Object(self.lookup_dict),
            self.owner.clone(),
            self.captured_builtins.clone(),
        ]
        .into_iter()
        .chain(
            [
                self.origin_globals,
                self.original_closure,
                self.fake_closure,
                self.override_locals,
                self.type_params,
                self.extra_names,
            ]
            .into_iter()
            .flatten()
            .map(Value::Object),
        )
        .collect()
    }
}
impl Heap {
    pub fn annotation_context(&self, spec: AnnotationContextSpec) -> RuntimeResult<ObjectHandle> {
        if self.kind(spec.lookup_dict)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "annotation lookup globals must be an actual dictionary".into(),
            ));
        }
        for closure in [spec.original_closure, spec.fake_closure]
            .into_iter()
            .flatten()
        {
            if self.kind(closure)? != ObjectKind::Tuple {
                return Err(RuntimeError::TypeError(
                    "annotation closure must be tuple".into(),
                ));
            }
        }
        for value in spec.edges() {
            self.validate(&value)?;
        }
        let lookup = spec.lookup_dict;
        let symbolic = spec.mode != AnnotationMode::Value;
        let context = self.allocate_annotation_context(spec)?;
        let _context = self.root(Value::Object(context))?;
        if symbolic {
            let class = self.annotation_dictionary_type()?;
            self.configure_annotation_dictionary(lookup, class, context)?;
        }
        Ok(context)
    }
}
