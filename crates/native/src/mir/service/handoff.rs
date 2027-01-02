//! Request-to-Native handoff and owned checkpoint arguments.

#[cfg(feature = "service-runtime-http")]
use super::binding::BindingFailure;
use super::binding::{
    ArgumentValue, BindingProgram, BoundArguments, Issue, LocationItem, PathValueRef, PathValues, Rejection,
    RequestView, ResponseBytes,
};
use super::materialize;
use crate::hir::service::{Concurrency, Service, Symbol};
use crate::mir::VerifiedMir;
use crate::{CompileOptions, Language, ListElement, SemanticType as Ty, Span, hir, parse_source};
use rustpython_parser::{
    Parse,
    ast::{self as py, Ranged},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::{marker::PhantomData, ptr};
use std::sync::Mutex;

pub const ADAPTER: &str = "<service-entry>";
pub const DEPENDENCIES_ADAPTER: &str = "<service-dependencies>";
pub const REQUEST_FACTORY: &str = "<service-request-frame>";
pub const REQUEST_CLEANUP: &str = "<service-request-cleanup>";

#[repr(C)]
pub struct InputSlot {
    pub number: u64,
    pub length: u64,
    pub data: *const u8,
    pub present: u64,
}

impl Default for InputSlot {
    fn default() -> Self {
        Self {
            number: 0,
            length: 0,
            data: ptr::null(),
            present: 0,
        }
    }
}

#[derive(Default)]
#[repr(C)]
pub struct OutputSlot {
    pub bits: u64,
    pub entered: u64,
    exception_site: u64,
    body: NativeBody,
}

#[derive(Default)]
#[repr(C)]
pub(crate) struct NativeBody {
    pub(crate) data: *const u8,
    pub(crate) length: usize,
    pub(crate) owner: *mut std::ffi::c_void,
}

#[cfg(target_arch = "x86_64")]
const _: () = {
    assert!(std::mem::size_of::<NativeBody>() == 24);
    assert!(std::mem::size_of::<OutputSlot>() == 48);
    assert!(std::mem::offset_of!(OutputSlot, body) == 24);
    assert!(std::mem::size_of::<InputSlot>() == 32);
};

impl OutputSlot {
    #[cfg(feature = "service-runtime-http-client")]
    pub(crate) fn set_dynamic_http(&mut self, status: u16, body: NativeBody) {
        self.bits = u64::from(status);
        self.body = body;
    }

    #[cfg(feature = "service-runtime-http-client")]
    pub(crate) fn take_body_owner(&mut self) -> *mut std::ffi::c_void {
        std::mem::take(&mut self.body).owner
    }

    #[cfg(feature = "service-runtime-http")]
    pub(crate) fn has_owned_body(&self) -> bool {
        !self.body.owner.is_null()
    }

    /// # Safety
    /// The slot is populated by a matching generated entry and its owner
    /// remains live for the returned borrow.
    pub unsafe fn body(&self) -> &[u8] {
        if self.body.length == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.body.data, self.body.length) }
        }
    }
}

// The external mailbox extends the original coroutine prefix. The generated
// program may write borrowed arguments only during a Native step. The host
// copies the inputs before polling an operation.
#[cfg(feature = "service-runtime-http")]
#[repr(C)]
#[derive(Default)]
pub(crate) struct OperationInput {
    pub data: *const u8,
    pub length: usize,
}

#[cfg(any(feature = "llvm", feature = "service-runtime-http"))]
#[repr(u64)]
#[derive(Clone, Copy)]
pub(crate) enum SqlArgumentKind {
    Null = 0,
    Int,
    Bool,
    Float,
    Text,
    Bytes,
}

#[cfg(feature = "service-runtime-http")]
#[repr(C)]
#[derive(Default)]
pub(crate) struct SqlArgument {
    pub data: *const u8,
    pub length: usize,
    pub representation: u64,
    pub auxiliary: usize,
    pub unused_owner: *mut std::ffi::c_void,
    pub kind: u64,
    pub bits: u64,
}

#[cfg(feature = "service-runtime-http")]
#[repr(C)]
#[derive(Default)]
pub(crate) struct OperationSlot {
    pub kind: u32,
    pub status: i32,
    pub scalars: [u64; 3],
    pub inputs: [OperationInput; 2],
    pub result: NativeBody,
    pub arguments: [SqlArgument; crate::hir::PostgresOperation::MAX_ARGUMENTS],
}

#[cfg(any(feature = "llvm", feature = "service-runtime-http"))]
pub(crate) const COROUTINE_CANCEL_OFFSET: i64 = 60;
#[cfg(any(feature = "llvm", feature = "service-runtime-http"))]
pub(crate) const COROUTINE_OPERATION_OFFSET: i64 = 64;

#[cfg(feature = "service-runtime-http")]
#[repr(C)]
#[derive(Default)]
pub(crate) struct CoroutineSlot {
    pub output: OutputSlot,
    pub continuation: *mut std::ffi::c_void,
    pub status: i32,
    pub cancelled: u8,
    pub operation: OperationSlot,
}

#[cfg(all(feature = "service-runtime-http", target_arch = "x86_64"))]
const _: () = {
    assert!(std::mem::offset_of!(CoroutineSlot, output) == 0);
    assert!(std::mem::offset_of!(CoroutineSlot, continuation) == 48);
    assert!(std::mem::offset_of!(CoroutineSlot, status) == 56);
    assert!(std::mem::offset_of!(CoroutineSlot, cancelled) == COROUTINE_CANCEL_OFFSET as usize);
    assert!(std::mem::offset_of!(CoroutineSlot, operation) == COROUTINE_OPERATION_OFFSET as usize);
    assert!(std::mem::size_of::<OperationInput>() == 16);
    assert!(std::mem::offset_of!(OperationSlot, scalars) == 8);
    assert!(std::mem::offset_of!(OperationSlot, inputs) == 32);
    assert!(std::mem::offset_of!(OperationSlot, result) == 64);
    assert!(std::mem::offset_of!(OperationSlot, arguments) == 88);
    assert!(std::mem::size_of::<SqlArgument>() == 56);
    assert!(std::mem::offset_of!(SqlArgument, kind) == 40);
};

pub type NativeEntryPoint = unsafe extern "C" fn(
    *mut OutputSlot,
    *const InputSlot,
    *mut std::ffi::c_void,
    *mut std::ffi::c_void,
    *mut std::ffi::c_void,
) -> i32;

/// Shared by every route using the same sequential service state.
#[derive(Default)]
pub struct SequentialGate(Mutex<()>);

#[derive(Serialize, Deserialize)]
pub(super) enum Input {
    Leaf(Ty),
    Record { symbol: Symbol, fields: Vec<Input> },
    RecordColumns { symbol: Symbol, fields: Vec<ListElement> },
}

pub struct NativeEntry {
    pub(super) verified: VerifiedMir,
    pub(crate) endpoint: String,
    pub(crate) state: super::state::Classes,
    pub(crate) request: Option<usize>,
    pub(super) runtime: RuntimeEntry,
}

#[cfg(any(feature = "llvm", feature = "service-runtime-http"))]
pub(crate) const SERVICE_TABLE_ABI: u32 = 5;
#[cfg(any(feature = "llvm", feature = "service-runtime-http"))]
pub(crate) const LIFESPAN_SERVICE_TABLE_ABI: u32 = 6;
#[cfg(any(feature = "llvm", feature = "service-runtime-http"))]
pub(crate) const COROUTINE_SERVICE_TABLE_ABI: u32 = 7;
#[cfg(any(feature = "llvm", feature = "service-runtime-http"))]
pub(crate) const EXTERNAL_IO_SERVICE_TABLE_ABI: u32 = 8;
#[cfg(any(feature = "llvm", feature = "service-runtime-http"))]
pub(crate) const POSTGRES_SERVICE_TABLE_ABI: u32 = 9;
#[cfg(any(feature = "llvm", feature = "service-runtime-http"))]
pub(crate) const POSTGRES_ROWS_SERVICE_TABLE_ABI: u32 = 10;
#[cfg(any(feature = "llvm", feature = "service-runtime-http"))]
pub(crate) const HTTP_CLIENT_SERVICE_TABLE_ABI: u32 = 11;

#[derive(Serialize, Deserialize)]
pub struct RuntimeEntry {
    pub(super) result: Ty,
    pub(super) binding: BindingProgram,
    pub(super) inputs: Vec<Input>,
    pub(super) path_captures: Vec<String>,
    pub(super) state: (bool, bool),
    pub(super) concurrency: Concurrency,
    pub(super) response_status: u16,
    pub(super) http: Vec<(u16, String)>,
    pub(super) initial_yields: u16,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) coroutine: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) external_io: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) http_client: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) postgresql: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) postgres_rows: bool,
    pub(crate) dependencies_on_invalid: bool,
    pub(crate) request_cleanup: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl NativeEntry {
    pub fn verified(&self) -> &VerifiedMir {
        &self.verified
    }

    pub fn result(&self) -> &Ty {
        self.runtime.result()
    }

    pub fn state_scopes(&self) -> (bool, bool) {
        self.runtime.state_scopes()
    }

    pub fn runtime(&self) -> &RuntimeEntry {
        &self.runtime
    }

    /// Compare the complete record layout of the shared storage prefix.
    /// Route-local records added later are independent of the shared ABI.
    #[cfg(feature = "llvm")]
    pub fn shares_state_layout(&self, other: &Self) -> bool {
        if self.state.module != other.state.module
            || self.state.application != other.state.application
        {
            return false;
        }
        let Some(last) = self.state.module.max(self.state.application) else {
            return true;
        };
        let count = last + 1;
        let left = self.verified.records();
        let right = other.verified.records();
        left[..count]
            .iter()
            .zip(&right[..count])
            .all(|(left, right)| left.fields == right.fields)
            && self.verified.record_field_modes()[..count]
                == other.verified.record_field_modes()[..count]
            && self
                .verified
                .reference_list_layouts(self.verified.functions().len())
                .field_list
                == other
                    .verified
                    .reference_list_layouts(other.verified.functions().len())
                    .field_list
            && self.verified.packed_dict_values() == other.verified.packed_dict_values()
    }
}

impl RuntimeEntry {
    #[cfg(feature = "service-runtime-http")]
    pub(crate) fn initial_yields(&self) -> u16 {
        self.initial_yields
    }

    #[cfg(feature = "service-runtime-http")]
    pub(crate) fn prepare_checkpoint(
        &self,
        request: RequestView<'_>,
    ) -> Result<BoundArguments<'_>, Rejection> {
        if self.initial_yields == 0 || !self.path_captures.is_empty() {
            return Err(Rejection::unsupported(
                "invalid Native request checkpoint layout",
            ));
        }
        self.binding.bind(request)
    }

    /// # Safety
    /// The prepared inputs and the entry must belong to this exact route.
    /// The host must complete the declared leading checkpoints first.
    #[cfg(feature = "service-runtime-http")]
    pub(crate) unsafe fn resume_checkpoint(
        &self,
        entry: NativeEntryPoint,
        prepared: BoundArguments<'_>,
        state: [*mut std::ffi::c_void; 2],
        sequential_gate: &SequentialGate,
    ) -> Result<(i32, OutputSlot), Rejection> {
        unsafe {
            self.invoke_bound(entry, Some(&prepared), None, [state[0], state[1], ptr::null_mut()], Some(sequential_gate))
        }
    }

    #[cfg(feature = "service-runtime-http")]
    pub(crate) fn bind_coroutine(&self, request: RequestView<'_>) -> Result<BoundArguments<'_>, BindingFailure> {
        self.binding.bind_for_execution(request)
    }

    pub fn result(&self) -> &Ty {
        &self.result
    }

    pub fn state_scopes(&self) -> (bool, bool) {
        self.state
    }

    #[cfg(feature = "service-runtime-http")]
    pub(crate) fn http_exception_status(&self, output: &OutputSlot) -> Result<u16, &'static str> {
        self.http.get(output.exception_site as usize).map(|(status, _)| *status)
            .ok_or("unrecognized Native HTTPException source site")
    }

    pub fn response_status(&self) -> u16 {
        self.response_status
    }

    pub fn project_response(
        &self,
        status: i32,
        output: &OutputSlot,
        body: &[u8],
    ) -> Result<ResponseBytes, String> {
        if status == crate::hir::Fault::ServiceHttp as i32 {
            let (status, detail) = self
                .http
                .get(output.exception_site as usize)
                .ok_or("unrecognized Native HTTPException source site")?;
            return ResponseBytes::detail(*status, detail);
        }
        if status != 0 {
            let body = b"Internal Server Error".to_vec();
            return Ok(ResponseBytes {
                status: 500,
                content_type: Some("text/plain; charset=utf-8"),
                content_length: Some(body.len()),
                body,
            });
        }
        if self.result == Ty::Bytes {
            return Ok(ResponseBytes {
                status: self.response_status,
                content_type: Some("application/json"),
                content_length: Some(body.len()),
                body: body.to_vec(),
            });
        }
        let http_status = self.response_status;
        if http_status == 204 && self.result == Ty::None {
            return Ok(ResponseBytes {
                status: 204,
                content_type: Some("application/json"),
                content_length: None,
                body: Vec::new(),
            });
        }
        if http_status < 200 || matches!(http_status, 204 | 205 | 304) {
            return Err("HTTP status requires a verified empty response".into());
        }
        match self.result {
            Ty::Int => ResponseBytes::json(http_status, &(output.bits as i64)),
            Ty::Bool => ResponseBytes::json(http_status, &(output.bits != 0)),
            Ty::Float => {
                let value = f64::from_bits(output.bits);
                if !value.is_finite() {
                    return Err("cannot publish a non-finite Native JSON result".into());
                }
                let number = serde_json::Number::from_f64(value).ok_or("invalid Native f64")?;
                ResponseBytes::json(http_status, &number)
            }
            Ty::None => ResponseBytes::json(http_status, &()),
            _ => Err("Native handoff has no verified scalar response layout".into()),
        }
    }

    /// # Safety
    ///
    /// The entry point must be emitted from this exact plan. It must not
    /// retain input slots or their borrowed data past the synchronous return.
    pub unsafe fn invoke(
        &self,
        entry: NativeEntryPoint,
        request: RequestView<'_>,
    ) -> Result<(i32, OutputSlot), Rejection> {
        unsafe { self.invoke_with_state(entry, request, ptr::null_mut(), ptr::null_mut(), None) }
    }

    /// # Safety
    ///
    /// Use an entry emitted from this Native plan. Each non-null state handle
    /// must be live and exclusively loaned to this call, with the matching
    /// lifetime and factory layout from the same generated module. For a
    /// sequential service, all routes sharing these handles use the same gate.
    pub unsafe fn invoke_with_state(
        &self,
        entry: NativeEntryPoint,
        request: RequestView<'_>,
        module: *mut std::ffi::c_void,
        application: *mut std::ffi::c_void,
        sequential_gate: Option<&SequentialGate>,
    ) -> Result<(i32, OutputSlot), Rejection> {
        if self.initial_yields != 0 || self.coroutine {
            return Err(Rejection::unsupported(
                "Native request requires its checkpoint executor",
            ));
        }
        let path = request.path;
        let bound = self.binding.bind(request)?;
        unsafe { self.invoke_bound(entry, Some(&bound), Some(path), [module, application, ptr::null_mut()], sequential_gate) }
    }

    /// Invoke the generated dependency-only entry on a semantic input failure.
    /// A malformed body fails before FastAPI begins resolving dependencies.
    ///
    /// # Safety
    /// Both callbacks must match this route and the supplied shared state.
    #[cfg(feature = "service-runtime-http")]
    pub(crate) unsafe fn invoke_http(
        &self,
        entry: NativeEntryPoint,
        invalid: Option<NativeEntryPoint>,
        request: RequestView<'_>,
        state: [*mut std::ffi::c_void; 3],
        gate: &SequentialGate,
    ) -> Result<(i32, OutputSlot), Rejection> {
        let path = request.path;
        match self.binding.bind_for_execution(request) {
            Ok(bound) => unsafe {
                self.invoke_bound(entry, Some(&bound), Some(path), state, Some(gate))
            },
            Err(BindingFailure::Preflight(rejection)) => Err(rejection),
            Err(BindingFailure::Arguments(rejection)) => unsafe {
                self.invoke_invalid(invalid, path, state, gate, rejection)
            },
        }
    }

    /// # Safety
    /// The optional callback and state frames must belong to this route.
    #[cfg(feature = "service-runtime-http")]
    pub(crate) unsafe fn invoke_invalid(
        &self,
        invalid: Option<NativeEntryPoint>,
        path: PathValues<'_>,
        state: [*mut std::ffi::c_void; 3],
        gate: &SequentialGate,
        rejection: Rejection,
    ) -> Result<(i32, OutputSlot), Rejection> {
        if let Some(invalid) = invalid
            && rejection.status == Some(422)
        {
            let result = unsafe { self.invoke_bound(invalid, None, Some(path), state, Some(gate)) }?;
            if result.0 != 0 {
                return Ok(result);
            }
        }
        Err(rejection)
    }

    unsafe fn invoke_bound(
        &self,
        entry: NativeEntryPoint,
        bound: Option<&BoundArguments<'_>>,
        path: Option<PathValues<'_>>,
        [module, application, frame]: [*mut std::ffi::c_void; 3],
        sequential_gate: Option<&SequentialGate>,
    ) -> Result<(i32, OutputSlot), Rejection> {
        if self.state.0 == module.is_null() || self.state.1 == application.is_null()
            || self.request_cleanup == frame.is_null()
        {
            return Err(Rejection::unsupported(
                "missing or unexpected shared state frame",
            ));
        }
        let _permit = if self.concurrency == Concurrency::Sequential {
            let gate = sequential_gate.ok_or_else(|| {
                Rejection::unsupported("sequential service requires its shared execution gate")
            })?;
            Some(gate.0.lock().map_err(|_| {
                Rejection::unsupported("sequential service execution gate was poisoned")
            })?)
        } else {
            None
        };
        let packet = self.pack_request(bound, path)?;
        let mut output = OutputSlot::default();
        let status = unsafe { entry(&mut output, packet.as_ptr(), module, application, frame) };
        Ok((status, output))
    }

    pub(crate) fn pack_request<'a>(
        &self,
        bound: Option<&'a BoundArguments<'_>>,
        path: Option<PathValues<'a>>,
    ) -> Result<Packet<'a>, Rejection> {
        let mut packet = Packet::default();
        if let Some(bound) = bound {
            let values = bound.values();
            if self.inputs.len() != values.len() {
                return Err(bad_slot());
            }
            for (input, argument) in self.inputs.iter().zip(values) {
                packet.pack(input, argument)?;
            }
        }
        packet
            .slots
            .try_reserve_exact(self.path_captures.len())
            .map_err(|_| Rejection::unsupported("handoff path allocation failed"))?;
        for name in &self.path_captures {
            match path.and_then(|path| path.get(name)) {
                Some(PathValueRef::Text(text)) => packet.slots.push(string_slot(text)),
                other => {
                    let (code, input) = match other {
                        Some(PathValueRef::Integer(number)) => {
                            ("string_type", serde_json::Value::from(number))
                        }
                        _ => ("missing", serde_json::Value::Null),
                    };
                    return Err(Rejection {
                        status: Some(422),
                        detail: None,
                        issues: vec![Issue {
                            loc: vec![
                                LocationItem::Name("path".into()),
                                LocationItem::Name(name.clone()),
                            ],
                            code,
                            input,
                            ctx: None,
                        }],
                    });
                }
            }
        }
        Ok(packet)
    }
}

#[derive(Default)]
pub(crate) struct Packet<'a> {
    slots: smallvec::SmallVec<[InputSlot; 8]>,
    arrays: Vec<Vec<u8>>,
    references: Vec<Vec<ReferenceInput>>,
    borrowed: PhantomData<&'a str>,
}

// Pointers refer to owned arrays or immutable arguments held for 'a.
// Moving the packet between reactor polls keeps all referenced backing live.
#[cfg(feature = "service-runtime-http")]
unsafe impl Send for Packet<'_> {}

// PyrRefInput from ref_list_support.h. Each view points into the bound
// arguments until the native list acquires an independent owner.
#[repr(C)]
struct ReferenceInput {
    data: *const u8,
    characters: u64,
    kind: u64,
    bytes: u64,
    owner: *mut std::ffi::c_void,
    transfer: *mut *mut std::ffi::c_void,
    program_static: u64,
}

fn string_slot(value: &str) -> InputSlot {
    InputSlot {
        number: value.chars().count() as u64,
        length: value.len() as u64,
        data: value.as_ptr(),
        present: 1,
    }
}

fn bad_slot() -> Rejection {
    Rejection::unsupported("validated argument disagrees with Native handoff layout")
}

impl<'a> Packet<'a> {
    pub(crate) fn as_ptr(&self) -> *const InputSlot {
        self.slots.as_ptr()
    }

    fn pack(&mut self, input: &Input, value: &'a ArgumentValue) -> Result<(), Rejection> {
        match (input, value) {
            (Input::Leaf(ty), _) => {
                let slot = self.leaf(ty, value)?;
                self.slots
                    .try_reserve(1)
                    .map_err(|_| Rejection::unsupported("handoff slot allocation failed"))?;
                self.slots.push(slot);
            }
            (
                Input::Record { symbol, fields },
                ArgumentValue::Record {
                    model,
                    fields: values,
                },
            ) if symbol == model.as_ref() && fields.len() == values.len() => {
                for (field, value) in fields.iter().zip(values) {
                    self.pack(field, value)?;
                }
            }
            (Input::RecordColumns { symbol, fields }, ArgumentValue::List(rows)) => {
                for (index, element) in fields.iter().enumerate() {
                    let mut column = Vec::new();
                    column.try_reserve_exact(rows.len()).map_err(|_| bad_slot())?;
                    for row in rows {
                        let ArgumentValue::Record { model, fields: values } = row else { return Err(bad_slot()); };
                        if symbol != model.as_ref() || values.len() != fields.len() { return Err(bad_slot()); }
                        column.push(&values[index]);
                    }
                    let slot = self.list_slot(*element, column.into_iter())?;
                    self.slots.try_reserve(1).map_err(|_| bad_slot())?;
                    self.slots.push(slot);
                }
            }
            _ => return Err(bad_slot()),
        }
        Ok(())
    }

    fn leaf(&mut self, ty: &Ty, value: &'a ArgumentValue) -> Result<InputSlot, Rejection> {
        let payload = match (ty, value) {
            (Ty::Optional(_), ArgumentValue::Null) => return Ok(InputSlot::default()),
            (Ty::Optional(inner), _) => return self.leaf(inner, value),
            (ty, value) => (ty, value),
        };
        let mut slot = InputSlot {
            present: 1,
            ..InputSlot::default()
        };
        match payload {
            (Ty::Int, ArgumentValue::I64(value)) => slot.number = *value as u64,
            (Ty::Bool, ArgumentValue::Bool(value)) => slot.number = u64::from(*value),
            (Ty::Float, ArgumentValue::F64(value)) => slot.number = value.to_bits(),
            (Ty::Str, ArgumentValue::Str(value)) => return Ok(string_slot(value)),
            (Ty::List(element), ArgumentValue::List(values)) => return self.list_slot(*element, values.iter()),
            _ => return Err(bad_slot()),
        }
        Ok(slot)
    }

    fn list_slot(
        &mut self, element: ListElement, values: impl ExactSizeIterator<Item = &'a ArgumentValue>,
    ) -> Result<InputSlot, Rejection> {
        let count = values.len();
        let mut slot = InputSlot { present: 1, ..InputSlot::default() };
        match element {
            ListElement::Str => {
                let mut views = Vec::new();
                views.try_reserve_exact(count).map_err(|_| {
                    Rejection::unsupported("handoff reference list allocation failed")
                })?;
                for value in values {
                    let ArgumentValue::Str(value) = value else {
                        return Err(bad_slot());
                    };
                    views.push(ReferenceInput {
                        data: value.as_ptr(),
                        characters: value.chars().count() as u64,
                        kind: crate::mir::string::Representation::Utf8.kind().unwrap() as u64,
                        bytes: value.len() as u64,
                        owner: ptr::null_mut(),
                        transfer: ptr::null_mut(),
                        program_static: 0,
                    });
                }
                self.references
                    .try_reserve(1)
                    .map_err(|_| Rejection::unsupported("handoff owner allocation failed"))?;
                slot.number = views.len() as u64;
                slot.data = views.as_ptr().cast();
                self.references.push(views);
            }
            element => {
                let stride = element.bytes() as usize;
                let bytes = count.checked_mul(stride).ok_or_else(bad_slot)?;
                let mut buffer = Vec::new();
                buffer
                    .try_reserve_exact(bytes)
                    .map_err(|_| Rejection::unsupported("handoff list allocation failed"))?;
                for value in values {
                    match (&element, value) {
                        (ListElement::Int, ArgumentValue::I64(value)) => {
                            buffer.extend(value.to_ne_bytes())
                        }
                        (ListElement::Float, ArgumentValue::F64(value)) => {
                            buffer.extend(value.to_ne_bytes())
                        }
                        (ListElement::Bool, ArgumentValue::Bool(value)) => {
                            buffer.push(u8::from(*value))
                        }
                        _ => return Err(bad_slot()),
                    }
                }
                self.arrays
                    .try_reserve(1)
                    .map_err(|_| Rejection::unsupported("handoff owner allocation failed"))?;
                slot.number = count as u64;
                slot.length = bytes as u64;
                slot.data = buffer.as_ptr();
                self.arrays.push(buffer);
            }
        }
        Ok(slot)
    }

}

pub(super) fn construct(
    ty: &Ty,
    models: &[&Symbol],
    records: &[hir::Record],
    leaves: &mut Vec<Ty>,
    span: Span,
) -> Result<(Input, hir::Expression), String> {
    let (input, kind) = match ty {
        Ty::Record(id) => {
            let mut inputs = Vec::new();
            let mut source_order = Vec::new();
            for field in &records[*id].params {
                let (input, expr) = construct(field, models, records, leaves, span)?;
                inputs.push(input);
                source_order.push(expr);
            }
            (
                Input::Record {
                    symbol: models[*id].clone(),
                    fields: inputs,
                },
                hir::Expr::Record {
                    class: *id,
                    args: hir::CallArguments {
                        parameter_order: Some((0..source_order.len()).collect()),
                        source_order,
                    },
                },
            )
        }
        _ => {
            let base = ty.optional_payload().unwrap_or(ty);
            if !matches!(
                base,
                Ty::Int
                    | Ty::Bool
                    | Ty::Float
                    | Ty::Str
                    | Ty::List(
                        ListElement::Int
                            | ListElement::Bool
                            | ListElement::Float
                            | ListElement::Str
                    )
            ) || matches!(ty, Ty::Optional(inner) if matches!(inner.as_ref(), Ty::List(_)))
            {
                return Err("no verified synchronous handoff for this argument layout".into());
            }
            let id = leaves.len();
            leaves.push(ty.clone());
            (Input::Leaf(ty.clone()), hir::Expr::Read(hir::LocalId(id)))
        }
    };
    Ok((
        input,
        hir::Expression {
            ty: ty.clone(),
            span,
            kind,
        },
    ))
}

pub(super) fn annotation(ty: &Ty, records: &[hir::Record]) -> String {
    match ty {
        Ty::Int => "int".into(),
        Ty::Bool => "bool".into(),
        Ty::Float => "float".into(),
        Ty::Str => "str".into(),
        Ty::Bytes => "bytes".into(),
        Ty::None => "None".into(),
        Ty::Record(index) => records[*index].name.clone(),
        Ty::Optional(inner) => format!("{} | None", annotation(inner, records)),
        Ty::List(element) => format!("list[{}]", annotation(&element.ty(), records)),
        Ty::Dict(layout) => format!(
            "dict[{}, {}]",
            annotation(&layout.key(), records),
            annotation(&layout.ty(), records)
        ),
        _ => unreachable!("only declared request annotations"),
    }
}

pub fn lower(service: &Service, route_index: usize) -> Result<NativeEntry, String> {
    let route = service
        .routes
        .get(route_index)
        .ok_or("service route index out of range")?;
    let boundary = &route.boundary;
    let endpoint = &boundary.endpoint;
    let location = &endpoint.source;
    let fail = |message| format!("{location}: {message}");
    let effects = &route.effects;
    let signature = effects
        .cache
        .signatures
        .iter()
        .find(|signature| signature.symbol == *endpoint)
        .ok_or_else(|| fail("missing endpoint signature"))?;
    if signature.asynchronous
        || service.state.calls.iter().any(|call| call.function == *endpoint && call.kind == "project")
        || !effects.cache.uses.is_empty()
        || !service.state.initialization.is_empty()
        || !effects.reads.is_empty()
        || !effects.writes.is_empty()
        || signature
            .inputs
            .iter()
            .any(|input| input.source == "context")
    {
        return super::dependencies::lower(service, route);
    }
    if !effects.serial_sync.contains(endpoint)
        || !effects.cache.uses.is_empty()
        || !effects.reads.is_empty()
        || !effects.writes.is_empty()
        || !effects.obligations.is_empty()
    {
        return Err(fail("handoff requires a closed synchronous endpoint"));
    }
    let binding = BindingProgram::lower(boundary)?;
    let models = materialize::constructors_in_order(&service.models)?;
    let symbols = models.iter().map(|model| &model.symbol).collect::<Vec<_>>();
    let ids = symbols
        .iter()
        .copied()
        .enumerate()
        .map(|(index, symbol)| (symbol, index))
        .collect::<BTreeMap<_, _>>();
    let mut records = models
        .iter()
        .enumerate()
        .map(|(index, model)| {
            materialize::record_layout(model, &ids, format!("_ServiceModel{index}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let params = boundary
        .arguments
        .iter()
        .map(|arg| {
            let ty = arg
                .type_ref
                .as_ref()
                .ok_or_else(|| fail("missing request argument type"))?;
            if !matches!(
                arg.source.as_str(),
                "path" | "query" | "header" | "cookie" | "body"
            ) {
                return Err(fail("handoff requires only HTTP-bound arguments"));
            }
            materialize::lower_type(ty, &ids, &arg.declared_at)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let name = endpoint
        .name
        .split_once(':')
        .map(|(_, name)| name)
        .ok_or_else(|| fail("invalid endpoint symbol name"))?;
    let text = service
        .sources
        .get(&location.file)
        .ok_or_else(|| fail("missing endpoint source"))?;
    let ast =
        parse_source(text, &location.file).map_err(|error| error.located(&location.file, text))?;
    let mut handler = ast
        .into_iter()
        .find_map(|stmt| {
            let py::Stmt::FunctionDef(def) = stmt else {
                return None;
            };
            (def.name.as_str() == name
                && super::location_at(&location.file, text, usize::from(def.start())) == *location)
                .then_some(def)
        })
        .ok_or_else(|| fail("expected matching top-level endpoint function"))?;
    if !handler.args.posonlyargs.is_empty()
        || !handler.args.kwonlyargs.is_empty()
        || handler.args.vararg.is_some()
        || handler.args.kwarg.is_some()
        || handler.args.args.len() != params.len()
    {
        return Err(fail("unsupported endpoint signature for Native handoff"));
    }
    let span = Span(u32::from(handler.start()));
    let mut leaves = Vec::new();
    let mut inputs = Vec::new();
    let mut arguments = Vec::new();
    for ((arg, declared), ty) in handler
        .args
        .args
        .iter_mut()
        .zip(&boundary.arguments)
        .zip(&params)
    {
        if arg.def.arg.as_str() != declared.name {
            return Err(fail("endpoint parameters disagree with the binding plan"));
        }
        let (input, expression) = construct(ty, &symbols, &records, &mut leaves, span)?;
        inputs.push(input);
        arguments.push(expression);
        // Defaults and binding metadata have been resolved by the binder. Only
        // the source function body is lowered here, over its verified types.
        arg.default = None;
        arg.def.annotation = Some(Box::new(
            py::Expr::parse(&annotation(ty, &records), "<binding type>")
                .map_err(|error| error.to_string())?,
        ));
    }
    handler.decorator_list.clear();
    let mut constructors = std::collections::BTreeSet::new();
    let mut http = Vec::new();
    handler.body = super::source_calls::rewrite(
        handler.body,
        service,
        endpoint,
        text,
        &ids,
        &BTreeMap::new(),
        &records,
        &mut constructors,
        &mut http,
    )?;
    let variants = super::objects::lower_alternatives(
        &mut handler.body,
        &boundary.response,
        text,
        &ids,
        &service.models,
        &mut records,
        &mut constructors,
    )?;
    let result = if variants {
        handler.returns = Some(Box::new(py::Expr::Name(py::ExprName {
            range: handler.range,
            id: "bytes".into(),
            ctx: py::ExprContext::Load,
        })));
        Ty::Bytes
    } else if let Some(class) = super::objects::lower(
        &mut handler.body,
        &boundary.response,
        &ids,
        &service.models,
        &mut records,
        &mut constructors,
    )? {
        handler.returns = Some(Box::new(py::Expr::Name(py::ExprName {
            range: handler.range,
            id: records[class].name.as_str().into(),
            ctx: py::ExprContext::Load,
        })));
        Ty::Record(class)
    } else {
        let result = match signature.return_type.as_ref() {
            Some(result_type) => super::scalar(&result_type.kind)
                .map(Ok)
                .unwrap_or_else(|| materialize::lower_type(result_type, &ids, location))?,
            None => super::objects::inferred_type(&boundary.response, &ids)?,
        };
        handler.returns = Some(Box::new(
            py::Expr::parse(&annotation(&result, &records), "<response type>")
                .map_err(|error| error.to_string())?,
        ));
        result
    };
    let mut program = hir::lower_with_service_records(
        &[py::Stmt::FunctionDef(handler)],
        CompileOptions {
            language: Language::Native,
            bridge_probe: false,
        },
        records,
        &constructors,
        http.len(),
    )
    .map_err(|error| error.located(&location.file, text))?;
    let [original] = program.functions.as_slice() else {
        return Err(fail("expected one endpoint"));
    };
    if original.params != params || original.result != result {
        return Err(fail("endpoint type disagrees with the binding plan"));
    }
    let mut locals = leaves.clone();
    let mut body = Vec::new();
    let result = super::projection::lower(
        &mut body,
        &mut locals,
        hir::Expression {
            ty: result,
            span,
            kind: hir::Expr::Call {
                function: 0,
                args: hir::CallArguments {
                    parameter_order: Some((0..arguments.len()).collect()),
                    source_order: arguments,
                },
            },
        },
        &boundary.response,
        &ids,
        &models,
        &mut program.records,
    )?;
    program.functions.push(hir::Function {
        name: ADAPTER.into(),
        params: leaves,
        locals,
        result: result.clone(),
        body,
        recurrent_records: Vec::new(),
    });
    let verified = super::super::lower_with_export(program, Some(ADAPTER))
        .map_err(|error| error.located(&location.file, text))?;
    Ok(NativeEntry {
        verified,
        endpoint: name.into(),
        state: Default::default(),
        request: None,
        runtime: RuntimeEntry {
            result,
            binding,
            inputs,
            path_captures: Vec::new(),
            state: (false, false),
            concurrency: service.concurrency,
            response_status: boundary.response.status,
            http,
            initial_yields: 0,
            coroutine: false,
            external_io: false,
            http_client: false,
            postgresql: false,
            postgres_rows: false,
            dependencies_on_invalid: false,
            request_cleanup: false,
        },
    })
}
