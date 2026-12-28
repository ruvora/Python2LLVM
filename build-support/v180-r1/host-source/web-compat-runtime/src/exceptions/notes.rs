//! Exception notes are normal, live Python attributes, independent of the
//! host diagnostic notes retained by ExceptionInfo's existing public API.
use crate::{
    BoundCall, BuiltinType, Heap, ObjectHandle, ObjectKind, RuntimeError, RuntimeResult, Value,
};

impl Heap {
    pub(crate) fn install_base_exception_note_method(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let descriptor = self.method_descriptor(
            class,
            "add_note",
            Some("Add a note to the exception"),
            add_note,
        )?;
        self.set_attr(class, "add_note", Value::Object(descriptor))
    }

    /// Append current Python notes when rendering an exception. A fresh lookup
    /// observes replacement, deletion, list mutation and actual attribute hooks.
    /// Invalid manually assigned notes use repr, as CPython's exception display
    /// does; add_note itself still requires an actual list.
    pub(crate) fn append_python_exception_notes(
        &self,
        exception: ObjectHandle,
        output: &mut String,
    ) -> RuntimeResult<()> {
        let _exception = self.root(Value::Object(exception))?;
        let Some(notes) = self.optional_type_attribute(Value::Object(exception), "__notes__")?
        else {
            return Ok(());
        };
        let _notes = self.root(notes.clone())?;
        if notes == Value::None {
            return Ok(());
        }
        if notes
            .object()
            .is_some_and(|h| matches!(self.kind(h), Ok(ObjectKind::List | ObjectKind::Tuple)))
        {
            let iterator = crate::iter_value(self, &notes)?;
            loop {
                let note = match crate::next_value(self, &iterator.get()?) {
                    Ok(note) => note,
                    Err(error) if self.error_matches(&error, BuiltinType::StopIteration)? => {
                        if let RuntimeError::Raised(error) = error {
                            self.clear_exception(error)?;
                        }
                        break;
                    }
                    Err(error) => return Err(error),
                };
                output.push_str(&crate::string_value(self, &note.get()?)?);
                output.push('\n');
            }
        } else {
            output.push_str(&crate::representation_value(self, &notes)?);
            output.push('\n');
        }
        Ok(())
    }
}

fn add_note(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "BaseException.add_note() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "BaseException.add_note() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    let note = call.varargs[0].clone();
    let _note = heap.root(note.clone())?;
    if heap.native_unicode(&note)?.is_none() {
        let name = if note == Value::None {
            "None".into()
        } else {
            heap.type_metadata(heap.type_of(&note)?)?.name
        };
        return Err(RuntimeError::TypeError(format!(
            "add_note() argument must be str, not {name}"
        )));
    }
    let receiver = heap.native_method_receiver(environment)?;
    let _receiver = heap.root(receiver.clone())?;
    // GetOptionalAttr suppresses only AttributeError, and assignment must run
    // the real descriptor/__setattr__ hook before the append is attempted.
    let notes = match heap.optional_type_attribute(receiver.clone(), "__notes__")? {
        Some(notes) => heap.root(notes)?,
        None => {
            let notes = heap.root(Value::Object(heap.list(Vec::new())?))?;
            heap.set_attribute(receiver, "__notes__", notes.get()?)?;
            notes
        }
    };
    let notes = notes
        .get()?
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::List))
        .ok_or_else(|| {
            RuntimeError::TypeError("Cannot add note: __notes__ is not a list".into())
        })?;
    // Native list append accepts real list subclasses and deliberately bypasses
    // an overridden Python append method. Preserve the actual str subclass.
    heap.list_append(notes, note)?;
    Ok(Value::None)
}
