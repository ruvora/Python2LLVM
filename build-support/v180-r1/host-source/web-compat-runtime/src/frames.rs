//! Source metadata for actual AOT execution frames, code and traceback objects.
//! No Python bytecode or synthetic co_code/instruction offsets are generated.
use crate::ObjectHandle;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NativeCodeMetadata {
    /// Stable identity of the actual AOT code (for example its Rust symbol).
    pub native_key: String,
    pub filename: String,
    pub name: String,
    pub qualname: String,
    pub first_lineno: u32,
    pub argcount: u32,
    pub posonlyargcount: u32,
    pub kwonlyargcount: u32,
    pub flags: u32,
    pub varnames: Vec<String>,
    pub cellvars: Vec<String>,
    pub freevars: Vec<String>,
}
impl NativeCodeMetadata {
    pub fn new(filename: &str, name: &str, qualname: &str, first_lineno: u32) -> Self {
        Self {
            native_key: format!("{filename}:{qualname}:{first_lineno}"),
            filename: filename.into(),
            name: name.into(),
            qualname: qualname.into(),
            first_lineno,
            argcount: 0,
            posonlyargcount: 0,
            kwonlyargcount: 0,
            flags: 0,
            varnames: Vec::new(),
            cellvars: Vec::new(),
            freevars: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct NativeFrameInfo {
    pub(crate) callee: Option<ObjectHandle>,
    pub(crate) module_snapshot: crate::Value,
    pub id: u64,
    pub code: ObjectHandle,
    pub globals: ObjectHandle,
    pub locals: ObjectHandle,
    /// Persistent fast slots for inlined module/class comprehensions. Saved
    /// FrameLocalsProxy objects keep viewing these slots after f_locals has
    /// reverted to the module/class dictionary.
    pub fast_locals: Option<ObjectHandle>,
    /// Opaque native annotation-evaluation context, explicitly installed per
    /// callable. Ordinary callees do not inherit it from their caller.
    pub annotation_context: Option<ObjectHandle>,
    /// Captured builtin namespace. A module is normalized to its actual dict;
    /// other user-supplied values retain their identity, as CPython does.
    pub builtins: crate::Value,
    pub back: Option<ObjectHandle>,
    pub lineno: u32,
    /// AOT source byte offset, deliberately not exposed as Python f_lasti.
    pub source_offset: u32,
    pub optimized: bool,
    pub active: bool,
}
#[derive(Clone, Debug)]
pub struct NativeTracebackInfo {
    pub frame: ObjectHandle,
    pub next: Option<ObjectHandle>,
    pub lineno: u32,
    /// AOT source byte offset, deliberately not exposed as Python tb_lasti.
    pub source_offset: u32,
}

/// One propagation step can cross several generated try/cleanup boundaries.
/// Function return starts a new step, allowing the same caller/source line to
/// appear again after a bare re-raise in a separate helper invocation.
#[derive(Clone, Debug, Default)]
pub struct ExceptionTraceState {
    /// Context is attached once per logical raise, independently of how many
    /// AOT cleanup/call boundaries propagate that same event.
    pub context_ready: bool,
    pub step: u64,
    pub recorded: Option<(u64, u64)>,
    pub bare_frame: Option<u64>,
}

#[derive(Clone, Debug)]
pub(crate) struct FrameSource {
    pub code: ObjectHandle,
    pub globals: ObjectHandle,
    pub locals: ObjectHandle,
    pub lineno: u32,
    pub offset: u32,
    pub optimized: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct CodeObject {
    pub name:crate::Value,
    pub qualname:crate::Value,
    pub entry:Option<NativeCodeEntry>,
    pub entry_conflict:bool,
    pub metadata: NativeCodeMetadata,
    pub varnames: ObjectHandle,
    pub cellvars: ObjectHandle,
    pub freevars: ObjectHandle,
}
#[derive(Clone, Debug)]
pub(crate) struct NativeCodeEntry {
    pub code:crate::NativeCode,
    pub signature:crate::Signature,
    /// None is pending source-doc installation, distinct from a known None.
    pub doc:Option<crate::Value>,
}

impl crate::Heap {
    pub fn format_exception(&self, error: &crate::RuntimeError) -> crate::RuntimeResult<String> {
        use crate::{RuntimeError, Value};
        let RuntimeError::Raised(exception) = error else {
            return Ok(format!("{error}\n"));
        };
        let _root = self.root(Value::Object(*exception))?;
        let mut chain = Vec::new();
        let mut current = Some(*exception);
        let mut seen = std::collections::HashSet::new();
        while let Some(exception) = current {
            if !seen.insert(exception) {
                break;
            }
            let info = self.exception_info(exception)?;
            let next = if let Some(cause) = info.cause {
                Some((
                    cause,
                    "The above exception was the direct cause of the following exception:\n\n",
                ))
            } else if !info.suppress_context {
                info.context.map(|context| {
                    (
                        context,
                        "During handling of the above exception, another exception occurred:\n\n",
                    )
                })
            } else {
                None
            };
            chain.push((exception, next.map(|(_, separator)| separator)));
            current = next.map(|(next, _)| next);
        }
        let mut output = String::new();
        for (index, (exception, _)) in chain.iter().enumerate().rev() {
            let info = self.exception_info(*exception)?;
            if let Some(mut traceback) = info.traceback {
                output.push_str("Traceback (most recent call last):\n");
                let mut visited = std::collections::HashSet::new();
                loop {
                    if !visited.insert(traceback) {
                        return Err(RuntimeError::ValueError("traceback loop detected".into()));
                    }
                    let tb = self.traceback_info(traceback)?;
                    let frame = self.frame_info(tb.frame)?;
                    let code = self.code_info(frame.code)?;
                    output.push_str(&format!(
                        "  File \"{}\", line {}, in {}\n",
                        code.filename, tb.lineno, code.name
                    ));
                    match tb.next {
                        Some(next) => traceback = next,
                        None => break,
                    }
                }
            }
            let name = if let Some(class) = info.class {
                let metadata = self.type_metadata(class)?;
                let qualname = self.type_qualname(class)?;
                if metadata.module == "builtins" || metadata.module == "__main__" {
                    qualname
                } else {
                    format!("{}.{qualname}", metadata.module)
                }
            } else {
                info.type_name
            };
            let text = crate::string_value(self, &Value::Object(*exception))?;
            output.push_str(&name);
            if !text.is_empty() {
                output.push_str(": ");
                output.push_str(&text);
            }
            output.push('\n');
            for note in info.notes {
                output.push_str(&note);
                output.push('\n');
            }
            self.append_python_exception_notes(*exception, &mut output)?;
            if index > 0 {
                if let Some(separator) = chain[index - 1].1 {
                    output.push('\n');
                    output.push_str(separator);
                }
            }
        }
        Ok(output)
    }
    /// Render while the heap is alive; SDK/capability errors keep their original
    /// explicit diagnostic rather than degrading into a stale Raised(handle).
    pub fn render_error(&self, error: &crate::RuntimeError) -> String {
        match self.format_exception(error) {
            Ok(text) => text,
            Err(failure) => format!("{error}\n(native exception rendering failed: {failure})\n"),
        }
    }
}
