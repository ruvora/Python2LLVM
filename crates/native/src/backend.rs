//! The only application emitter. The parser and MIR have no LLVM dependency.
#![allow(unsafe_op_in_unsafe_fn)]
use crate::hir::{Binary, BridgeMode, Constant, Fault, FieldInit, IoKind, JsonOutput, Unary};
use crate::mir::memory::{OwnerSlot, ReturnAbi};
use crate::mir::optional_presence::{self, Presence};
use crate::mir::list_layout::{FunctionLayouts, RefListLayout};
use crate::mir::{
    BlockId, Edge, Fallible, Function, InfallibleFieldInitialization, Op, RuntimeService, Term,
    ValueId, VerifiedMir,
};
use crate::{ListElement, SemanticType as Ty, TypeLayout};
use crate::mir::record_lists::Mode as RecordListMode;
use llvm_sys::analysis::{LLVMVerifierFailureAction, LLVMVerifyModule};
use llvm_sys::core::*;
use llvm_sys::debuginfo::{LLVMMetadataReplaceAllUsesWith, LLVMTemporaryMDNode};
use llvm_sys::error::{LLVMDisposeErrorMessage, LLVMGetErrorMessage};
use llvm_sys::prelude::*;
use llvm_sys::support::LLVMParseCommandLineOptions;
use llvm_sys::target::*;
use llvm_sys::target_machine::*;
use llvm_sys::transforms::pass_builder::*;
use llvm_sys::{LLVMIntPredicate as Int, LLVMLinkage, LLVMOpcode, LLVMRealPredicate as Real};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString};
use std::path::Path;
use std::ptr::null_mut;
use std::sync::OnceLock;

mod dicts;
mod bytes;
mod json;
mod io;
mod lists;
mod coroutine;
mod optional;
mod strings;
use crate::mir::string::Representation;
mod support;

const TRIPLE: &CStr = c"x86_64-unknown-linux-gnu";
const CPU: &CStr = c"x86-64";

// LLVM can expose bounded arithmetic only after scalarizing containers. Each
// successful rule bounds the unsigned value on every defined execution.
unsafe fn unsigned_upper_bound(value: LLVMValueRef, budget: &mut usize) -> Option<u64> {
    *budget = budget.checked_sub(1)?;
    let width = LLVMGetIntTypeWidth(LLVMTypeOf(value));
    if width > 64 {
        return None;
    }
    if !LLVMIsAConstantInt(value).is_null() {
        return Some(LLVMConstIntGetZExtValue(value));
    }
    if width <= 32 {
        return Some((1 << width) - 1);
    }
    if LLVMIsAInstruction(value).is_null() {
        return None;
    }
    let operand = |index| LLVMGetOperand(value, index);
    match LLVMGetInstructionOpcode(value) {
        LLVMOpcode::LLVMZExt => unsigned_upper_bound(operand(0), budget),
        LLVMOpcode::LLVMURem if !LLVMIsAConstantInt(operand(1)).is_null() =>
            LLVMConstIntGetZExtValue(operand(1)).checked_sub(1),
        LLVMOpcode::LLVMAdd => unsigned_upper_bound(operand(0), budget)?
            .checked_add(unsigned_upper_bound(operand(1), budget)?),
        LLVMOpcode::LLVMMul => unsigned_upper_bound(operand(0), budget)?
            .checked_mul(unsigned_upper_bound(operand(1), budget)?),
        LLVMOpcode::LLVMPHI => {
            let mut bound = 0;
            for index in 0..LLVMCountIncoming(value) {
                bound = bound.max(unsigned_upper_bound(LLVMGetIncomingValue(value, index), budget)?);
            }
            Some(bound)
        }
        _ => None,
    }
}

fn bounded_remainder_multiplier(divisor: u64, upper: u64) -> Option<(u64, u32)> {
    for shift in 1..32 {
        let scale = 1u64 << shift;
        let multiplier = scale.div_ceil(divisor);
        let error = multiplier * divisor - scale;
        // For n <= upper the approximation error is below 1/divisor.
        // The rounded quotient therefore cannot cross the next integer.
        if upper * error < scale && upper * multiplier <= u64::from(u32::MAX) {
            return Some((multiplier, shift));
        }
    }
    None
}

#[derive(Clone, Copy)]
struct Callee {
    function: LLVMValueRef,
    signature: LLVMTypeRef,
}

#[derive(Clone, Copy)]
struct Heap {
    allocate: Callee,
    release: Callee,
    shared: Option<(Callee, Callee)>,
}

pub struct Emitted {
    pub llvm: String,
    pub optimized_llvm: String,
    pub layouts: Vec<TypeLayout>,
    pub string_support: bool,
    pub json_syntax_support: bool,
    pub json_scalar_output_support: bool,
    pub bytes_support: bool,
    pub startup_environment: bool,
    pub io_support: bool,
    pub io_reactor: bool,
    pub io_task: bool,
    pub explicit_error_message: bool,
    pub list_support: bool,
    pub record_list_support: bool,
    pub list_layout: Option<TypeLayout>,
    pub dict_support: bool,
    pub dict_layout: Option<TypeLayout>,
    pub strdict_support: bool,
    pub strrefdict_support: bool,
    pub record_dict_support: bool,
    pub compound_record_dict_support: bool,
    pub strrecord_dict_support: bool,
    pub strrecord_dict_hash_memo: bool,
    pub packed_dict_values: bool,
    pub ref_list_support: bool,
    pub string_field_support: bool,
    pub ref_list_element_stride: Option<u64>,
    pub ref_list_layouts: Vec<&'static str>,
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn string_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-string.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn string_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn json_syntax_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-json_syntax.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn json_syntax_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn json_scalar_output_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-json_scalar_output.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn json_scalar_output_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn service_json_scalar_output_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-service_json_scalar_output.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
fn service_json_scalar_output_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn bytes_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-bytes.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn bytes_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn io_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-io.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn io_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn io_reactor_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-io_reactor.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn io_reactor_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn io_task_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-io_task.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn io_task_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn ref_string_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-ref_string.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn ref_string_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn error_string_support_object(reference_lists: bool) -> &'static [u8] {
    if reference_lists {
        include_bytes!(concat!(env!("OUT_DIR"), "/native-ref_error_string.o"))
    } else {
        include_bytes!(concat!(env!("OUT_DIR"), "/native-error_string.o"))
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn error_string_support_object(_: bool) -> &'static [u8] {
    &[]
}
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn list_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-list.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn list_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn record_list_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-record_list.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn record_list_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn dict_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-dict.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn dict_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn strdict_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-strdict.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn strdict_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(feature = "llvm", target_os = "linux", target_arch = "x86_64"))]
pub fn strrefdict_support_object(packed: bool) -> &'static [u8] {
    if packed {
        include_bytes!(concat!(env!("OUT_DIR"), "/native-strpackeddict.o"))
    } else {
        include_bytes!(concat!(env!("OUT_DIR"), "/native-strrefdict.o"))
    }
}

#[cfg(not(all(feature = "llvm", target_os = "linux", target_arch = "x86_64")))]
pub fn strrefdict_support_object(_: bool) -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn record_dict_support_object(string: bool, hash_memo: bool, compound: bool) -> &'static [u8] {
    if string && hash_memo {
        include_bytes!(concat!(env!("OUT_DIR"), "/native-strrecord_dict.o"))
    } else if string {
        include_bytes!(concat!(env!("OUT_DIR"), "/native-strrecord_dict_uncached.o"))
    } else if compound {
        include_bytes!(concat!(env!("OUT_DIR"), "/native-compound_record_dict.o"))
    } else {
        include_bytes!(concat!(env!("OUT_DIR"), "/native-record_dict.o"))
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn record_dict_support_object(_: bool, _: bool, _: bool) -> &'static [u8] {
    &[]
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub fn ref_list_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-ref_list.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub fn ref_list_support_object() -> &'static [u8] {
    &[]
}

#[cfg(all(feature = "llvm", target_os = "linux", target_arch = "x86_64"))]
pub fn ref_elements_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-ref_elements.o"))
}

#[cfg(not(all(feature = "llvm", target_os = "linux", target_arch = "x86_64")))]
pub fn ref_elements_support_object() -> &'static [u8] {
    &[]
}

struct Module {
    context: LLVMContextRef,
    module: LLVMModuleRef,
    builder: LLVMBuilderRef,
    machine: LLVMTargetMachineRef,
    data: LLVMTargetDataRef,
    records: Vec<LLVMTypeRef>,
    reference_lists: bool,
    service_json: bool,
    encoded_json_layout_keys: bool,
    reference_dicts: bool,
    strrecord_dict_hash_memo: Cell<bool>,
    packed_dict_values: bool,
    literal_descriptors: bool,
    field_string_list_layout: RefListLayout,
}

impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            LLVMDisposeBuilder(self.builder);
            LLVMDisposeModule(self.module);
            LLVMDisposeTargetData(self.data);
            LLVMDisposeTargetMachine(self.machine);
            LLVMContextDispose(self.context);
        }
    }
}

unsafe fn message(raw: *mut std::ffi::c_char) -> String {
    if raw.is_null() {
        return String::new();
    }
    let text = CStr::from_ptr(raw).to_string_lossy().into_owned();
    LLVMDisposeMessage(raw);
    text
}

unsafe fn check(failed: i32, error: *mut std::ffi::c_char) -> Result<(), String> {
    let detail = message(error);
    if failed == 0 {
        Ok(())
    } else if detail.is_empty() {
        Err("LLVM failed without a diagnostic".into())
    } else {
        Err(detail)
    }
}

impl Module {
    unsafe fn new(name: &str, optimized: bool) -> Result<Self, String> {
        if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            return Err("the V160 LLVM emitter requires a Linux x86-64 host".into());
        }
        static TARGET: OnceLock<Result<(), String>> = OnceLock::new();
        TARGET
            .get_or_init(|| {
                if LLVM_InitializeNativeTarget() != 0 || LLVM_InitializeNativeAsmPrinter() != 0 {
                    return Err("LLVM x86-64 target or assembly printer is unavailable".into());
                }
                // Checked operations can exit a loop before its latch. LLVM 19's
                // runtime unroller needs both options to consider these loops.
                // LLVM still chooses the factor and retains each error edge.
                let options = [
                    c"pyrustc-native".as_ptr(),
                    c"-unroll-runtime".as_ptr(),
                    c"-unroll-runtime-multi-exit".as_ptr(),
                ];
                LLVMParseCommandLineOptions(options.len() as i32, options.as_ptr(), null_mut());
                Ok(())
            })
            .clone()?;
        let name = CString::new(name).map_err(|e| e.to_string())?;
        let mut target = null_mut();
        let mut error = null_mut();
        let failed = LLVMGetTargetFromTriple(TRIPLE.as_ptr(), &mut target, &mut error);
        check(failed, error)?;
        let opt = if optimized {
            LLVMCodeGenOptLevel::LLVMCodeGenLevelDefault
        } else {
            LLVMCodeGenOptLevel::LLVMCodeGenLevelNone
        };
        let machine = LLVMCreateTargetMachine(
            target,
            TRIPLE.as_ptr(),
            CPU.as_ptr(),
            c"".as_ptr(),
            opt,
            LLVMRelocMode::LLVMRelocPIC,
            LLVMCodeModel::LLVMCodeModelDefault,
        );
        if machine.is_null() {
            return Err("LLVM failed to create the x86-64 target machine".into());
        }
        let context = LLVMContextCreate();
        let module = LLVMModuleCreateWithNameInContext(name.as_ptr(), context);
        let builder = LLVMCreateBuilderInContext(context);
        let data = LLVMCreateTargetDataLayout(machine);
        LLVMSetTarget(module, TRIPLE.as_ptr());
        LLVMSetModuleDataLayout(module, data);
        Ok(Self {
            context,
            module,
            builder,
            machine,
            data,
            records: Vec::new(),
            reference_lists: false,
            service_json: false,
            encoded_json_layout_keys: false,
            reference_dicts: false,
            strrecord_dict_hash_memo: Cell::new(false),
            packed_dict_values: false,
            literal_descriptors: false,
            field_string_list_layout: RefListLayout::Wide,
        })
    }

    unsafe fn int(&self, bits: u32) -> LLVMTypeRef {
        LLVMIntTypeInContext(self.context, bits)
    }
    unsafe fn c_int(&self, bits: u32, value: i64) -> LLVMValueRef {
        LLVMConstInt(self.int(bits), value as u64, 1)
    }
    unsafe fn ptr(&self) -> LLVMTypeRef {
        LLVMPointerTypeInContext(self.context, 0)
    }
    unsafe fn aggregate(&self, fields: &mut [LLVMTypeRef]) -> LLVMTypeRef {
        LLVMStructTypeInContext(self.context, fields.as_mut_ptr(), fields.len() as u32, 0)
    }
    unsafe fn value_type(&self, ty: &Ty) -> LLVMTypeRef {
        match ty {
            Ty::Int => self.int(64),
            Ty::Float => LLVMDoubleTypeInContext(self.context),
            Ty::Bool => self.int(1),
            Ty::None => self.int(8),
            Ty::Str => self.string_abi(Representation::Carrier, true),
            Ty::Bytes => self.aggregate(&mut [self.ptr(), self.int(64), self.ptr()]),
            Ty::ByteSlot => self.int(8),
            Ty::Record(_) | Ty::List(_) | Ty::Dict(_) => self.ptr(),
            Ty::Optional(payload) => {
                if payload.identity_reference() { self.ptr() }
                else { self.aggregate(&mut [self.int(8), self.value_type(payload)]) }
            }
            Ty::Tuple(types) => self.aggregate(
                &mut types
                    .iter()
                    .map(|ty| self.value_type(ty))
                    .collect::<Vec<_>>(),
            ),
            Ty::Projection(fields) => self.aggregate(
                &mut fields
                    .iter()
                    .map(|(_, ty)| self.value_type(ty))
                    .collect::<Vec<_>>(),
            ),
        }
    }
    unsafe fn memory_type(&self, ty: &Ty) -> LLVMTypeRef {
        if *ty == Ty::Bool {
            self.int(8)
        } else {
            self.value_type(ty)
        }
    }
    unsafe fn outcome(&self, payload: LLVMTypeRef) -> LLVMTypeRef {
        self.aggregate(&mut [payload, self.int(32), self.int(32)])
    }

    unsafe fn return_type(&self, function: &Function) -> LLVMTypeRef {
        if function.memory.result == ReturnAbi::CallerSlot {
            self.value_type(&Ty::None)
        } else if let Some(repr) = function.strings.result {
            self.string_abi(repr, function.memory.string_result.owns())
        } else {
            self.value_type(&function.result)
        }
    }
    unsafe fn mixed_numeric_compare(
        &self,
        op: Binary,
        left_type: &Ty,
        left: LLVMValueRef,
        right: LLVMValueRef,
    ) -> LLVMValueRef {
        let (op, integer, float) = if *left_type == Ty::Int {
            (op, left, right)
        } else {
            let reversed = match op {
                Binary::Lt => Binary::Gt,
                Binary::Le => Binary::Ge,
                Binary::Gt => Binary::Lt,
                Binary::Ge => Binary::Le,
                _ => op,
            };
            (reversed, right, left)
        };

        let float_type = self.value_type(&Ty::Float);
        let zero = LLVMConstReal(float_type, 0.0);
        let limit = LLVMConstReal(float_type, -(i64::MIN as f64));
        let minimum = LLVMConstReal(float_type, i64::MIN as f64);
        let above_minimum = self.binary(Binary::Ge, &Ty::Float, float, minimum);
        let below_limit = self.binary(Binary::Lt, &Ty::Float, float, limit);
        let in_range = LLVMBuildAnd(self.builder, above_minimum, below_limit, c"".as_ptr());

        // Guard the conversion against NaN, infinity and values outside i64.
        let safe_float = self.choose(in_range, float, zero);
        let truncated = LLVMBuildFPToSI(self.builder, safe_float, self.int(64), c"".as_ptr());
        let same_integer = self.icmp(Int::LLVMIntEQ, integer, truncated);
        let whole = self.binary(op, &Ty::Int, integer, truncated);

        // Truncating a binary64 value gives an integer exactly representable
        // as binary64. Only equal integer parts need a fractional comparison.
        let truncated_float = LLVMBuildSIToFP(self.builder, truncated, float_type, c"".as_ptr());
        let fractional = self.binary(op, &Ty::Float, truncated_float, safe_float);
        let bounded = self.choose(same_integer, fractional, whole);

        // Any ordered out-of-range float is on the same side of both zero
        // and every i64. The ordered/unordered predicates also handle NaN.
        let outside = self.binary(op, &Ty::Float, zero, float);
        self.choose(in_range, bounded, outside)
    }

    unsafe fn constant(&self, value: Constant) -> LLVMValueRef {
        match value {
            Constant::Int(n) => self.c_int(64, n),
            Constant::Float(n) => LLVMConstReal(self.value_type(&Ty::Float), n),
            Constant::Bool(n) => self.c_int(1, i64::from(n)),
            Constant::None => self.c_int(8, 0),
        }
    }
    unsafe fn define(
        &self,
        name: &CStr,
        result: LLVMTypeRef,
        args: &mut [LLVMTypeRef],
        internal: bool,
        varargs: bool,
    ) -> Callee {
        let signature = LLVMFunctionType(
            result,
            args.as_mut_ptr(),
            args.len() as u32,
            i32::from(varargs),
        );
        let existing = LLVMGetNamedFunction(self.module, name.as_ptr());
        let function = if existing.is_null() {
            LLVMAddFunction(self.module, name.as_ptr(), signature)
        } else {
            existing
        };
        if internal {
            LLVMSetLinkage(function, LLVMLinkage::LLVMInternalLinkage);
        }
        Callee {
            function,
            signature,
        }
    }
    unsafe fn call(&self, target: Callee, args: &mut [LLVMValueRef]) -> LLVMValueRef {
        LLVMBuildCall2(
            self.builder,
            target.signature,
            target.function,
            args.as_mut_ptr(),
            args.len() as u32,
            c"".as_ptr(),
        )
    }
    unsafe fn block(&self, callee: Callee, name: &CStr) -> LLVMBasicBlockRef {
        LLVMAppendBasicBlockInContext(self.context, callee.function, name.as_ptr())
    }
    unsafe fn at(&self, block: LLVMBasicBlockRef) {
        LLVMPositionBuilderAtEnd(self.builder, block);
    }
    unsafe fn go(&self, block: LLVMBasicBlockRef) {
        LLVMBuildBr(self.builder, block);
    }
    unsafe fn loop_alignment(&self) -> LLVMValueRef {
        // Align native loop headers to a fetch boundary independently of the
        // instruction sizes in the preheader or adjacent cold code.
        const NAME: &[u8] = b"llvm.loop.align";
        let name = LLVMMDStringInContext2(self.context, NAME.as_ptr().cast(), NAME.len());
        let bytes = LLVMValueAsMetadata(self.c_int(32, 64));
        let hint = LLVMMDNodeInContext2(self.context, [name, bytes].as_mut_ptr(), 2);
        let temporary = LLVMTemporaryMDNode(self.context, null_mut(), 0);
        let loop_id = LLVMMDNodeInContext2(self.context, [temporary, hint].as_mut_ptr(), 2);
        LLVMMetadataReplaceAllUsesWith(temporary, loop_id);
        LLVMMetadataAsValue(self.context, loop_id)
    }
    unsafe fn branch(&self, value: LLVMValueRef, yes: LLVMBasicBlockRef, no: LLVMBasicBlockRef) {
        LLVMBuildCondBr(self.builder, value, yes, no);
    }
    unsafe fn checked_branch(
        &self,
        value: LLVMValueRef,
        yes: LLVMBasicBlockRef,
        no: LLVMBasicBlockRef,
    ) {
        let expectation = self.define(
            c"llvm.expect.i1",
            self.int(1),
            &mut [self.int(1), self.int(1)],
            false,
            false,
        );
        self.branch(
            self.call(expectation, &mut [value, self.c_int(1, 1)]),
            yes,
            no,
        );
    }
    unsafe fn icmp(&self, pred: Int, a: LLVMValueRef, b: LLVMValueRef) -> LLVMValueRef {
        LLVMBuildICmp(self.builder, pred, a, b, c"".as_ptr())
    }
    unsafe fn choose(
        &self,
        predicate: LLVMValueRef,
        yes: LLVMValueRef,
        no: LLVMValueRef,
    ) -> LLVMValueRef {
        LLVMBuildSelect(self.builder, predicate, yes, no, c"".as_ptr())
    }
    unsafe fn extract(&self, value: LLVMValueRef, index: usize) -> LLVMValueRef {
        LLVMBuildExtractValue(self.builder, value, index as u32, c"".as_ptr())
    }
    unsafe fn pack(&self, ty: LLVMTypeRef, values: &[LLVMValueRef]) -> LLVMValueRef {
        values
            .iter()
            .enumerate()
            .fold(LLVMConstNull(ty), |aggregate, (index, &value)| {
                LLVMBuildInsertValue(self.builder, aggregate, value, index as u32, c"".as_ptr())
            })
    }
    unsafe fn load(&self, ty: &Ty, ptr: LLVMValueRef) -> LLVMValueRef {
        let value = LLVMBuildLoad2(self.builder, self.memory_type(ty), ptr, c"".as_ptr());
        match ty {
            Ty::Bool => LLVMBuildTrunc(self.builder, value, self.int(1), c"".as_ptr()),
            Ty::ByteSlot => LLVMBuildZExt(self.builder, value, self.int(64), c"bytearray.element".as_ptr()),
            _ => value,
        }
    }
    unsafe fn store(&self, ty: &Ty, ptr: LLVMValueRef, value: LLVMValueRef) {
        let value = match ty {
            Ty::Bool => LLVMBuildZExt(self.builder, value, self.int(8), c"".as_ptr()),
            Ty::ByteSlot => LLVMBuildTrunc(self.builder, value, self.int(8), c"bytearray.octet".as_ptr()),
            _ => value,
        };
        LLVMBuildStore(self.builder, value, ptr);
    }
    unsafe fn global(&self, string: &str) -> Result<LLVMValueRef, String> {
        let string = CString::new(string).map_err(|error| error.to_string())?;
        Ok(LLVMBuildGlobalStringPtr(
            self.builder,
            string.as_ptr(),
            c"".as_ptr(),
        ))
    }
    unsafe fn truth(&self, ty: &Ty, value: LLVMValueRef) -> LLVMValueRef {
        match ty {
            Ty::Str | Ty::Bytes => self.icmp(Int::LLVMIntNE, self.extract(value, 1), self.c_int(64, 0)),
            Ty::List(_) => self.icmp(Int::LLVMIntNE, self.list_len(value), self.c_int(64, 0)),
            Ty::Dict(_) => self.icmp(Int::LLVMIntNE, self.dict_len(value), self.c_int(64, 0)),
            Ty::Bool => value,
            Ty::None => self.c_int(1, 0),
            Ty::Int => self.icmp(Int::LLVMIntNE, value, self.c_int(64, 0)),
            Ty::Float => LLVMBuildFCmp(
                self.builder,
                Real::LLVMRealUNE,
                value,
                self.constant(Constant::Float(0.0)),
                c"".as_ptr(),
            ),
            _ => unreachable!("verified truth operand"),
        }
    }
    unsafe fn verify(&self) -> Result<(), String> {
        let mut error = null_mut();
        let failed = LLVMVerifyModule(
            self.module,
            LLVMVerifierFailureAction::LLVMReturnStatusAction,
            &mut error,
        );
        check(failed, error)
    }
    unsafe fn passes(&self, pipeline: &CStr) -> Result<(), String> {
        let options = LLVMCreatePassBuilderOptions();
        LLVMPassBuilderOptionsSetVerifyEach(options, 1);
        let issue = LLVMRunPasses(self.module, pipeline.as_ptr(), self.machine, options);
        LLVMDisposePassBuilderOptions(options);
        if issue.is_null() {
            return Ok(());
        }
        let raw = LLVMGetErrorMessage(issue);
        let detail = CStr::from_ptr(raw).to_string_lossy().into_owned();
        LLVMDisposeErrorMessage(raw);
        Err(detail)
    }

    unsafe fn optimize(&self) -> Result<(), String> {
        if !LLVMGetNamedFunction(self.module, c"pyr_native_dict_next".as_ptr()).is_null()
            || !LLVMGetNamedFunction(self.module, c"pyr_native_strdict_next".as_ptr()).is_null()
            || !LLVMGetNamedFunction(self.module, c"pyr_native_strrefdict_next".as_ptr()).is_null()
        {
            // A verified scan holds its entry array stable. Expose the invariant
            // dense/sparse choice to LLVM before the default pipeline unrolls loops.
            // This preparatory pass need only expose invariants within its budget.
            // The IR verifier still runs after each pass, including InstCombine.
            self.passes(c"function(mem2reg,simplifycfg,instcombine<max-iterations=8;no-verify-fixpoint>,loop-simplify,lcssa,loop-mssa(licm,simple-loop-unswitch<nontrivial>))")?;
        }
        self.passes(c"default<O2>")?;
        if self.split_outcome_phis() {
            self.verify()?;
            self.passes(c"default<O2>")?;
        }
        Ok(())
    }

    unsafe fn narrow_unsigned_remainders(&self) {
        let mut candidates = Vec::new();
        let mut function = LLVMGetFirstFunction(self.module);
        while !function.is_null() {
            let mut block = LLVMGetFirstBasicBlock(function);
            while !block.is_null() {
                let mut inst = LLVMGetFirstInstruction(block);
                while !inst.is_null() {
                    if LLVMGetInstructionOpcode(inst) == LLVMOpcode::LLVMURem
                        && LLVMTypeOf(inst) == self.int(64)
                    {
                        let divisor = LLVMGetOperand(inst, 1);
                        if !LLVMIsAConstantInt(divisor).is_null()
                            && let divisor = LLVMConstIntGetZExtValue(divisor)
                            && (1..=u64::from(u32::MAX)).contains(&divisor)
                            && let Some(bound) = unsigned_upper_bound(LLVMGetOperand(inst, 0), &mut 64)
                            && u32::try_from(bound).is_ok()
                        {
                            candidates.push((inst, divisor, bound));
                        }
                    }
                    inst = LLVMGetNextInstruction(inst);
                }
                block = LLVMGetNextBasicBlock(block);
            }
            function = LLVMGetNextFunction(function);
        }
        for (inst, divisor, bound) in candidates {
            LLVMPositionBuilderBefore(self.builder, inst);
            let lhs = LLVMBuildTrunc(self.builder, LLVMGetOperand(inst, 0), self.int(32), c"".as_ptr());
            let rhs = LLVMConstTrunc(LLVMGetOperand(inst, 1), self.int(32));
            let reduced = if let Some((multiplier, shift)) = bounded_remainder_multiplier(divisor, bound) {
                let product = LLVMBuildMul(self.builder, lhs, self.c_int(32, multiplier as i64), c"".as_ptr());
                let quotient = LLVMBuildLShr(self.builder, product, self.c_int(32, i64::from(shift)), c"".as_ptr());
                let divisible = LLVMBuildMul(self.builder, quotient, rhs, c"".as_ptr());
                LLVMBuildSub(self.builder, lhs, divisible, c"".as_ptr())
            } else {
                LLVMBuildURem(self.builder, lhs, rhs, c"".as_ptr())
            };
            let result = LLVMBuildZExt(self.builder, reduced, self.int(64), c"".as_ptr());
            LLVMReplaceAllUsesWith(inst, result);
            LLVMInstructionEraseFromParent(inst);
        }
    }

    unsafe fn split_outcome_phis(&self) -> bool {
        // Inlined fallible functions can leave an aggregate PHI combining
        // payload, status and source location. Scalar joins make status
        // constants visible to CFG simplification while preserving each edge.
        let mut changed = false;
        let mut function = LLVMGetFirstFunction(self.module);
        while !function.is_null() {
            let mut block = LLVMGetFirstBasicBlock(function);
            while !block.is_null() {
                let mut inst = LLVMGetFirstInstruction(block);
                while !inst.is_null() && !LLVMIsAPHINode(inst).is_null() {
                    let current = inst;
                    inst = LLVMGetNextInstruction(inst);
                    if !inst.is_null() && LLVMIsAPHINode(inst).is_null() {
                        inst = null_mut();
                    }
                    changed |= self.split_outcome_phi(current);
                }
                block = LLVMGetNextBasicBlock(block);
            }
            function = LLVMGetNextFunction(function);
        }
        changed
    }

    unsafe fn split_outcome_phi(&self, aggregate: LLVMValueRef) -> bool {
        let ty = LLVMTypeOf(aggregate);
        if llvm_sys::LLVMTypeKind::LLVMStructTypeKind != LLVMGetTypeKind(ty)
            || LLVMCountStructElementTypes(ty) != 3
            || LLVMStructGetTypeAtIndex(ty, 1) != self.int(32)
            || LLVMStructGetTypeAtIndex(ty, 2) != self.int(32)
        {
            return false;
        }
        let mut extracts = [Vec::new(), Vec::new(), Vec::new()];
        let mut use_ref = LLVMGetFirstUse(aggregate);
        while !use_ref.is_null() {
            let user = LLVMGetUser(use_ref);
            if LLVMIsAExtractValueInst(user).is_null() || LLVMGetNumIndices(user) != 1 {
                return false;
            }
            extracts[*LLVMGetIndices(user) as usize].push(user);
            use_ref = LLVMGetNextUse(use_ref);
        }
        if extracts.iter().all(Vec::is_empty) {
            return false;
        }
        let count = LLVMCountIncoming(aggregate);
        if (0..count).any(|index| {
            LLVMGetIncomingValue(aggregate, index)
                == LLVMGetBasicBlockTerminator(LLVMGetIncomingBlock(aggregate, index))
        }) {
            return false;
        }
        for (field, users) in extracts.into_iter().enumerate() {
            if users.is_empty() {
                continue;
            }
            let field = field as u32;
            LLVMPositionBuilderBefore(self.builder, aggregate);
            let scalar = LLVMBuildPhi(
                self.builder,
                LLVMStructGetTypeAtIndex(ty, field),
                c"outcome".as_ptr(),
            );
            let mut values = Vec::new();
            let mut blocks = Vec::new();
            let mut by_predecessor = std::collections::BTreeMap::new();
            for index in 0..count {
                let incoming = LLVMGetIncomingValue(aggregate, index);
                let predecessor = LLVMGetIncomingBlock(aggregate, index);
                let value = *by_predecessor.entry(predecessor).or_insert_with(|| {
                    LLVMPositionBuilderBefore(
                        self.builder,
                        LLVMGetBasicBlockTerminator(predecessor),
                    );
                    self.extract(incoming, field as usize)
                });
                values.push(value);
                blocks.push(predecessor);
            }
            LLVMAddIncoming(
                scalar,
                values.as_mut_ptr(),
                blocks.as_mut_ptr(),
                values.len() as u32,
            );
            for user in users {
                LLVMReplaceAllUsesWith(user, scalar);
                LLVMInstructionEraseFromParent(user);
            }
        }
        LLVMInstructionEraseFromParent(aggregate);
        true
    }
    unsafe fn emit_file(&self, path: &Path, kind: LLVMCodeGenFileType) -> Result<(), String> {
        let mut name = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|e| e.to_string())?
            .into_bytes_with_nul();
        let mut error = null_mut();
        let failed = LLVMTargetMachineEmitToFile(
            self.machine,
            self.module,
            name.as_mut_ptr().cast(),
            kind,
            &mut error,
        );
        check(failed, error)
    }
}

fn reachable(function: &Function) -> Vec<BlockId> {
    let mut discovered = BTreeSet::new();
    let mut pending = vec![(BlockId(0), false)];
    let mut order = Vec::new();
    while let Some((id, expanded)) = pending.pop() {
        if expanded {
            order.push(id);
            continue;
        }
        if !discovered.insert(id) {
            continue;
        }
        pending.push((id, true));
        if let Some(&handler) = function.failure_targets.get(&id) {
            pending.push((handler, false));
        }
        match function.blocks[id.0].end.as_ref().unwrap() {
            Term::Jump(edge) => pending.push((edge.target, false)),
            Term::If(_, left, right) => {
                pending.push((right.target, false));
                pending.push((left.target, false));
            }
            Term::Try { success, .. } => pending.push((*success, false)),
            Term::Return(_) | Term::Throw { .. } | Term::Propagate { .. } => {}
        }
    }
    order.reverse();
    order
}

struct FunctionEmitter<'a> {
    llvm: &'a Module,
    plan: &'a VerifiedMir,
    record_field_releases: &'a BTreeMap<usize, Callee>,
    function: &'a Function,
    optional_presence: &'a Presence,
    static_list_inputs: &'a BTreeSet<ValueId>,
    reference_list_layouts: &'a FunctionLayouts,
    target: Callee,
    targets: &'a [Option<Callee>],
    can_fail: bool,
    fallible_targets: &'a [bool],
    suspending_targets: &'a BTreeSet<usize>,
    suspends: bool,
    coroutine: Option<coroutine::Coroutine>,
    align_loops: bool,
    blocks: Vec<LLVMBasicBlockRef>,
    values: Vec<LLVMValueRef>,
    caught_integer_keys: BTreeMap<BlockId, LLVMValueRef>,
    caught_string_keys: BTreeMap<BlockId, LLVMValueRef>,
    caught_messages: BTreeMap<BlockId, LLVMValueRef>,
    places: Vec<LLVMValueRef>,
    locals: Vec<LLVMValueRef>,
    call_slots: BTreeMap<BlockId, LLVMValueRef>,
    owners: BTreeMap<OwnerSlot, LLVMValueRef>,
    heap: Option<Heap>,
    input: Option<Callee>,
    bridge_roundtrip: Option<Callee>,
    bridge_fixture: Option<Callee>,
    source: &'a str,
    string_out: LLVMValueRef,
    bytes_out: LLVMValueRef,
    io_count_out: LLVMValueRef,
    json_scalar_out: LLVMValueRef,
    json_array_out: LLVMValueRef,
    json_string_out: LLVMValueRef,
    string_field_input: LLVMValueRef,
    stack_concats: BTreeMap<BlockId, LLVMValueRef>,
    string_cursors: BTreeMap<BlockId, (LLVMValueRef, LLVMValueRef)>,
    stack_lists: BTreeMap<BlockId, (LLVMValueRef, LLVMValueRef)>,
    record_pop_lengths: BTreeMap<BlockId, (LLVMValueRef, ValueId)>,
    static_list_read_slots: BTreeMap<ValueId, LLVMValueRef>,
    list_call_data: BTreeMap<BlockId, LLVMValueRef>,
    list_out_preallocated: LLVMValueRef,
    list_result: LLVMValueRef,
    ref_list_inputs: LLVMValueRef,
    dict_result: LLVMValueRef,
    fixed_dicts: BTreeMap<BlockId, LLVMValueRef>,
    dict_entries: BTreeMap<ValueId, LLVMValueRef>,
    dict_scan_rows: BTreeMap<ValueId, LLVMValueRef>,
    dict_read_slots: BTreeMap<BlockId, LLVMValueRef>,
    dict_reinserted: BTreeMap<BlockId, LLVMValueRef>,
    strdict_key: LLVMValueRef,
    removed_record: LLVMValueRef,
    strrefdict_value: LLVMValueRef,
}

impl FunctionEmitter<'_> {
    unsafe fn out_pointer(&self) -> LLVMValueRef {
        LLVMGetParam(self.target.function, self.function.params.len() as u32)
    }

    unsafe fn cleanup(
        &self,
        block: BlockId,
        returned: Option<LLVMValueRef>,
        mut error_owner: LLVMValueRef,
    ) {
        let llvm = self.llvm;
        let Some(cleanup) = self.function.memory.cleanups.get(&block) else {
            return;
        };
        if let Some(pointer) = returned
            && self.function.memory.result == ReturnAbi::SharedHeap
            && cleanup.transfer.is_none()
        {
            self.retain(pointer, None, false);
        }
        let mut returned = returned;
        let mut claimed = llvm.c_int(1, 0);
        let null = LLVMConstNull(llvm.ptr());
        for &owner in &cleanup.owners {
            if Some(owner) == cleanup.transfer {
                continue;
            }
            let slot = self.owners[&owner];
            let mut pointer = LLVMBuildLoad2(llvm.builder, llvm.ptr(), slot, c"owner".as_ptr());
            if !error_owner.is_null() {
                if llvm.reference_lists {
                    if self.owner_type(Some(owner)) == Some(&Ty::Str) {
                        let kept = LLVMBuildAnd(llvm.builder,
                            llvm.icmp(Int::LLVMIntNE, pointer, null),
                            llvm.icmp(Int::LLVMIntEQ, pointer, error_owner), c"error.owns".as_ptr());
                        error_owner = llvm.choose(kept, null, error_owner);
                        claimed = LLVMBuildOr(llvm.builder, claimed, kept, c"error.claimed".as_ptr());
                        pointer = llvm.choose(kept, null, pointer);
                    }
                } else {
                    let kept = llvm.icmp(Int::LLVMIntEQ, pointer, error_owner);
                    pointer = llvm.choose(kept, null, pointer);
                }
            }
            if let Some(keep) = returned
                && (self.function.memory.result == ReturnAbi::OwnedHeap
                    || self.function.memory.string_result.owns())
                && cleanup.transfer.is_none()
            {
                let transfer = llvm.icmp(Int::LLVMIntEQ, pointer, keep);
                if llvm.reference_lists && self.function.memory.string_result.owns() {
                    if self.owner_type(Some(owner)) == Some(&self.function.result) {
                        returned = Some(llvm.choose(transfer, null, keep));
                        pointer = llvm.choose(transfer, null, pointer);
                    }
                } else {
                    pointer = llvm.choose(transfer, null, pointer);
                }
                self.release(owner, pointer);
            } else {
                self.release(owner, pointer);
            }
        }
        if llvm.reference_lists && !error_owner.is_null() {
            self.mark_error_owner(claimed);
        }
    }

    fn owner_type(&self, owner: Option<OwnerSlot>) -> Option<&Ty> {
        Some(match owner {
            None => &self.function.result,
            Some(OwnerSlot::Local(id)) => &self.function.locals[id.0],
            Some(OwnerSlot::Loaded(id)) => &self.function.values[id.0],
            Some(OwnerSlot::Returned(id)) => {
                let Some(Term::Try { success, .. }) = &self.function.blocks[id.0].end else {
                    return None;
                };
                &self.function.values[self.function.blocks[success.0].params[0].0]
            }
            Some(OwnerSlot::Constructor(_)) => return None,
        })
    }

    fn string_dict_owner(&self, owner: Option<OwnerSlot>) -> bool {
        matches!(self.owner_type(owner), Some(Ty::Dict(item)) if item.string_key())
    }

    fn reference_dict_owner(&self, owner: Option<OwnerSlot>) -> bool {
        matches!(self.owner_type(owner), Some(Ty::Dict(item)) if item.reference_value())
    }

    fn owner_list_layout(&self, owner: OwnerSlot) -> RefListLayout {
        match owner {
            OwnerSlot::Local(id) => self.reference_list_layouts.locals[id.0],
            OwnerSlot::Loaded(id) => self.reference_list_layouts.values[id.0],
            OwnerSlot::Returned(id) => {
                let Some(Term::Try { success, .. }) = &self.function.blocks[id.0].end else {
                    unreachable!("verified list owner");
                };
                self.reference_list_layouts.values[self.function.blocks[success.0].params[0].0]
            }
            OwnerSlot::Constructor(_) => unreachable!("reference lists are not records"),
        }
    }

    fn literal_string_owner(&self, owner: OwnerSlot) -> bool {
        let layout = self.reference_list_layouts;
        match owner {
            OwnerSlot::Local(id) => layout.literal_locals.contains(&id),
            OwnerSlot::Loaded(id) => layout.literal_views.contains(&id),
            OwnerSlot::Returned(id) => {
                let Some(Term::Try { success, .. }) = &self.function.blocks[id.0].end else {
                    return false;
                };
                layout.literal_views.contains(&self.function.blocks[success.0].params[0])
            }
            OwnerSlot::Constructor(_) => false,
        }
    }

    unsafe fn retain(&self, pointer: LLVMValueRef, owner: Option<OwnerSlot>, present: bool) {
        if let Some(payload) = self.owner_type(owner).and_then(Ty::optional_payload)
            && payload.identity_reference()
        {
            if present && matches!(payload, Ty::Record(_)) {
                let (retain, _) = self.heap.unwrap().shared.unwrap();
                self.llvm.call(retain, &mut [pointer]);
            } else {
                self.retain_nullable(payload, pointer);
            }
            return;
        }
        if owner.map_or(matches!(self.function.result, Ty::Dict(_)), |slot| {
            self.function.memory.dict_owners.contains(&slot)
        }) {
            let name = if let Some(Ty::Dict(kind)) = self.owner_type(owner)
                && kind.pointer_value()
            {
                Self::record_dictionary_symbol(*kind, c"pyr_native_record_dict_retain",
                    c"pyr_native_strrecord_dict_retain")
            } else if self.reference_dict_owner(owner) {
                c"pyr_native_strrefdict_retain"
            } else if self.string_dict_owner(owner) {
                c"pyr_native_strdict_retain"
            } else {
                c"pyr_native_dict_retain"
            };
            self.llvm.dict_ownership(name, pointer);
            return;
        }
        if owner.map_or(matches!(self.function.result, Ty::List(_)), |slot| {
            self.function.memory.list_owners.contains(&slot)
        }) {
            self.llvm.list_ownership(c"pyr_native_list_retain", pointer);
            return;
        }
        let (retain, _) = self.heap.unwrap().shared.unwrap();
        self.llvm.call(retain, &mut [pointer]);
    }

    unsafe fn release(&self, owner: OwnerSlot, pointer: LLVMValueRef) {
        if let Some(ty) = self.owner_type(Some(owner)) && ty.optional_payload().is_some() {
            self.llvm.release_optional_owner(ty, pointer, self.record_field_releases,
                self.heap.and_then(|heap| heap.shared.map(|(_, release)| release)));
            return;
        }
        if let Some(ty) = self.owner_type(Some(owner)) && ty.nested_element().is_some() {
            let release = self.llvm.descriptor_release(ty, self.record_field_releases);
            self.llvm.call(release, &mut [pointer]);
            return;
        }
        if self.owner_type(Some(owner)) == Some(&Ty::Str) && self.literal_string_owner(owner) {
            // A whole program-lifetime literal cannot carry an allocator token.
            return;
        }
        if self.function.memory.dict_owners.contains(&owner) {
            let shared = self.function.memory.shared_slots.contains(&owner);
            if let Some(Ty::Dict(kind)) = self.owner_type(Some(owner))
                && kind.record_class().is_some()
            {
                self.release_record_dict(*kind, pointer, shared);
                return;
            }
            let name = if self.reference_dict_owner(Some(owner)) {
                if shared { c"pyr_native_strrefdict_release" } else { c"pyr_native_strrefdict_drop" }
            } else {
                match (self.string_dict_owner(Some(owner)), shared) {
                    (true, true) => c"pyr_native_strdict_release",
                    (true, false) => c"pyr_native_strdict_drop",
                    (false, true) => c"pyr_native_dict_release",
                    (false, false) => c"pyr_native_dict_drop",
                }
            };
            self.llvm.dict_ownership(name, pointer);
            return;
        }
        if self.function.memory.list_owners.contains(&owner) {
            let pointer = if !self.list_out_preallocated.is_null()
                && self.function.memory.list_out.map(OwnerSlot::Returned) == Some(owner)
            {
                self.llvm.choose(
                    self.list_out_preallocated,
                    LLVMConstNull(self.llvm.ptr()),
                    pointer,
                )
            } else {
                pointer
            };
            if let Some(mode @ (RecordListMode::Owned | RecordListMode::Shared)) = self.owner_type(Some(owner))
                .and_then(|ty| self.function.memory.record_list_mode(ty))
            {
                let llvm = self.llvm;
                let clear_only = matches!(owner, OwnerSlot::Returned(site)
                    if self.function.memory.managed_stack_lists.contains_key(&site)
                        || self.function.memory.record_slice_call_slots.contains(&site)
                        || self.function.memory.list_out == Some(site));
                if let Some(Ty::List(ListElement::Record(class))) = self.owner_type(Some(owner))
                    && let Some(&release) = self.record_field_releases.get(class)
                {
                    let shared = !clear_only && self.function.memory.shared_slots.contains(&owner);
                    llvm.release_compound_container(pointer, *class, release, None, shared, clear_only);
                    return;
                }
                if clear_only {
                    let clear = llvm.define(c"pyr_native_record_list_clear", LLVMVoidTypeInContext(llvm.context),
                        &mut [llvm.ptr(), llvm.int(64)], false, false);
                    llvm.call(clear, &mut [pointer, llvm.c_int(64, i64::from(mode == RecordListMode::Shared))]);
                    return;
                }
                llvm.release_record_list_storage(pointer, mode, self.function.memory.shared_slots.contains(&owner));
                return;
            }
            if self.owner_type(Some(owner)) == Some(&Ty::List(ListElement::Str)) {
                let layout = self.owner_list_layout(owner);
                if layout.needs_runtime() {
                    let name = if matches!(owner, OwnerSlot::Returned(site)
                        if self.function.memory.managed_stack_lists.contains_key(&site)) {
                        c"pyr_native_ref_list_clear_layout"
                    } else if self.function.memory.shared_slots.contains(&owner) {
                        c"pyr_native_ref_list_release_layout"
                    } else {
                        c"pyr_native_ref_list_drop_layout"
                    };
                    self.llvm.release_string_list(pointer, layout, name);
                    return;
                }
                if matches!(owner, OwnerSlot::Returned(site)
                    if self.function.memory.managed_stack_lists.contains_key(&site)) {
                    return;
                }
            }
            let name = if self.function.memory.list_buffer_owners.contains(&owner) {
                c"pyr_native_list_drop_buffer"
            } else if self.function.memory.shared_slots.contains(&owner) {
                c"pyr_native_list_release"
            } else {
                c"pyr_native_list_drop"
            };
            self.llvm.list_ownership(name, pointer);
            return;
        }
        if self.llvm.reference_lists && self.owner_type(Some(owner)) == Some(&Ty::Str) {
            let llvm = self.llvm;
            if llvm.reference_dicts {
                llvm.drop_string_owner_if_present(pointer);
            } else {
                llvm.list_ownership(c"pyr_native_ref_owner_drop", pointer);
            }
            return;
        }
        if let OwnerSlot::Constructor(place) = owner
            && self.function.memory.stack_string_parent == Some(place)
        {
            self.release_stack_string_parent(place, pointer);
            return;
        }
        let heap = self.heap.unwrap();
        let release = if self.function.memory.shared_slots.contains(&owner) {
            let class = match owner {
                OwnerSlot::Constructor(place) => Some(self.function.records[place.0]),
                _ => match self.owner_type(Some(owner)) {
                    Some(Ty::Record(class)) => Some(*class),
                    _ => None,
                },
            };
            class.and_then(|class| self.record_field_releases.get(&class).copied())
                .unwrap_or(heap.shared.unwrap().1)
        } else {
            heap.release
        };
        self.llvm.call(release, &mut [pointer]);
    }

    unsafe fn publish(&self, owner: OwnerSlot, value: LLVMValueRef, borrow: Option<ValueId>) {
        let llvm = self.llvm;
        let slot = self.owners[&owner];
        if let Some(source) = borrow {
            self.retain(value, Some(owner), self.optional_presence.contains(source));
        }
        if borrow.is_some() || self.function.memory.recycled.contains(&owner) {
            let previous = LLVMBuildLoad2(llvm.builder, llvm.ptr(), slot, c"old.owner".as_ptr());
            self.release(owner, previous);
        }
        LLVMBuildStore(llvm.builder, value, slot);
    }

    unsafe fn generate(&mut self) -> Result<(), String> {
        let llvm = self.llvm;
        let order = reachable(self.function);
        let mut loop_ids = BTreeMap::new();
        let coroutine_entry = self.suspends.then(|| llvm.block(self.target, c"coro.entry"));
        for id in &order {
            self.blocks[id.0] = llvm.block(self.target, c"mir");
        }
        if let Some(entry) = coroutine_entry {
            llvm.at(entry);
            let end = LLVMCountParams(self.target.function);
            let outcome = llvm.outcome(llvm.return_type(self.function));
            let error = llvm.pack(outcome, &[LLVMConstNull(llvm.return_type(self.function)),
                llvm.status(Fault::Memory), llvm.c_int(32, 0)]);
            self.coroutine = Some(coroutine::Coroutine::begin(
                llvm, self.target, LLVMGetParam(self.target.function, end - 2),
                LLVMGetParam(self.target.function, end - 1), error,
            ));
            llvm.go(self.blocks[0]);
        }
        for id in &order {
            llvm.at(self.blocks[id.0]);
            for param in &self.function.blocks[id.0].params {
                let ty = if self.function.strings.scalar_results.contains(param) {
                    llvm.int(32)
                } else {
                    llvm.value_type(&self.function.values[param.0])
                };
                self.values[param.0] = LLVMBuildPhi(llvm.builder, ty, c"value".as_ptr());
            }
        }
        llvm.at(self.blocks[0]);
        if order.iter().any(|site| matches!(self.function.blocks[site.0].end,
            Some(Term::Try { operation: Fallible::BytesConcat(..) | Fallible::BytesFromArray(..) | Fallible::BytesBase64(..)
                | Fallible::JsonEncode(..)
                | Fallible::NativeIo(IoKind::ReadFile | IoKind::TcpExchange | IoKind::TcpReceive | IoKind::AwaitTcpReceive, _), .. })))
        {
            self.bytes_out = LLVMBuildAlloca(llvm.builder, llvm.value_type(&Ty::Bytes), c"bytes.out".as_ptr());
        }
        if order.iter().any(|site| matches!(self.function.blocks[site.0].end,
            Some(Term::Try { operation: Fallible::StartupEnvironment(ref read), .. })
                if matches!(read.result(), Ty::Int | Ty::Bool))) {
            self.io_count_out = LLVMBuildAlloca(llvm.builder, llvm.int(64), c"environment.scalar.out".as_ptr());
        } else if order.iter().any(|site| matches!(self.function.blocks[site.0].end,
            Some(Term::Try { operation: Fallible::NativeIo(IoKind::TcpReadInto, _), .. })))
        {
            self.io_count_out = LLVMBuildAlloca(llvm.builder, llvm.value_type(&IoKind::TcpReadInto.result()),
                c"io.transfer.out".as_ptr());
        } else if order.iter().any(|site| matches!(self.function.blocks[site.0].end,
            Some(Term::Try { operation: Fallible::NativeIo(IoKind::WriteNewFile, _), .. })))
        {
            self.io_count_out = LLVMBuildAlloca(llvm.builder, llvm.int(64), c"io.count.out".as_ptr());
        }
        if let Some(capacity) = order.iter().filter_map(|site| match self.function.blocks[site.0].end {
            Some(Term::Try { operation: Fallible::JsonScalarRecordArgs(_, class, _), .. }) => {
                let shape = crate::hir::json_shape(self.plan.records(), class)
                    .expect("verified JSON scratch shape");
                Some(shape.leaf_types().len())
            }
            Some(Term::Try { operation: Fallible::JsonEncode(_, JsonOutput::Record(class)), .. }) => {
                let shape = crate::hir::json_output_shape(self.plan.records(), class)
                    .expect("verified JSON output scratch shape");
                (!shape.requires_layout()).then(|| shape.leaf_types().len())
            }
            _ => None,
        }).max()
        {
            if order.iter().any(|site| match self.function.blocks[site.0].end {
                Some(Term::Try { operation: Fallible::JsonEncode(_, JsonOutput::Record(class)), .. }) =>
                    crate::hir::json_output_shape(self.plan.records(), class)
                        .is_some_and(|shape| !shape.requires_layout() && shape.contains_string()),
                _ => false,
            }) {
                // The encoder borrows both arrays simultaneously. Use one
                // stack allocation with disjoint members, including after an
                // exported adapter is inlined and the stack slots are colored.
                let scratch_type = llvm.aggregate(&mut [
                    LLVMArrayType2(llvm.json_scalar(), capacity as u64),
                    LLVMArrayType2(llvm.value_type(&Ty::Str), capacity as u64),
                ]);
                let scratch = LLVMBuildAlloca(llvm.builder, scratch_type, c"json.scratch".as_ptr());
                self.json_scalar_out = LLVMBuildStructGEP2(llvm.builder, scratch_type, scratch, 0,
                    c"json.fields.out".as_ptr());
                self.json_string_out = LLVMBuildStructGEP2(llvm.builder, scratch_type, scratch, 1,
                    c"json.strings.out".as_ptr());
            } else {
                self.json_scalar_out = LLVMBuildArrayAlloca(llvm.builder, llvm.json_scalar(),
                    llvm.c_int(64, capacity as i64), c"json.fields.out".as_ptr());
            }
        }
        if order.iter().any(|site| matches!(self.function.blocks[site.0].end,
            Some(Term::Try { operation: Fallible::JsonArrayNext(..), .. }))) {
            self.json_array_out = LLVMBuildAlloca(llvm.builder, llvm.value_type(&Ty::Tuple(vec![Ty::Int, Ty::Int])),
                c"json.array.next".as_ptr());
        }
        let uses_string_fields = self.function.constructs_string_fields || self.function.values.iter()
            .any(|ty| ty.optional_payload() == Some(&Ty::Str)) || order.iter().any(|id| {
            matches!(self.function.blocks[id.0].end, Some(Term::Try {
                operation: Fallible::StringFieldRead(..) | Fallible::StringFieldWrite(..), ..
            }))
        });
        if uses_string_fields {
            self.string_field_input = LLVMBuildAlloca(
                llvm.builder, llvm.value_type(&Ty::Str), c"string.field.input".as_ptr());
        }
        if uses_string_fields || !self.function.memory.detached_strings.is_empty()
            || order.iter().any(|block| {
                matches!(
                    self.function.blocks[block.0].end,
                    Some(Term::Try {
                        operation: Fallible::StringConcat(..)
                            | Fallible::StartupEnvironment(..)
                            | Fallible::JsonMaterializeString(..)
                            | Fallible::StringIndex(..)
                            | Fallible::StringSlice(..),
                        ..
                    })
                )
            })
        {
            self.string_out = LLVMBuildAlloca(
                llvm.builder,
                llvm.value_type(&Ty::Str),
                c"string.out".as_ptr(),
            );
        }
        let mut concat_budget = 512;
        for (&block, &(left, right, _)) in &self.function.strings.small_concats {
            let bytes = left + right;
            if self.function.memory.transient_concats.contains(&block) && bytes <= concat_budget {
                let slot = LLVMBuildArrayAlloca(
                    llvm.builder,
                    llvm.int(8),
                    llvm.c_int(64, bytes as i64),
                    c"concat.slot".as_ptr(),
                );
                self.stack_concats.insert(block, slot);
                concat_budget -= bytes;
            }
        }
        for &block in &self.function.strings.sequential {
            if let Some(Term::Try {
                operation: Fallible::StringIndex(source, _),
                ..
            }) = &self.function.blocks[block.0].end
                && self.string_repr(*source) == Representation::Utf8
            {
                let index =
                    LLVMBuildAlloca(llvm.builder, llvm.int(64), c"utf8.cursor.index".as_ptr());
                let bytes =
                    LLVMBuildAlloca(llvm.builder, llvm.int(64), c"utf8.cursor.byte".as_ptr());
                LLVMBuildStore(llvm.builder, llvm.c_int(64, -2), index);
                LLVMBuildStore(llvm.builder, llvm.c_int(64, 0), bytes);
                self.string_cursors.insert(block, (index, bytes));
            }
        }
        for ty in &self.function.locals {
            self.locals.push(LLVMBuildAlloca(
                llvm.builder,
                llvm.memory_type(ty),
                c"local".as_ptr(),
            ));
        }
        self.prepare_lists();
        self.prepare_dicts();
        for &(_, _, pop, receiver) in self.function.memory.record_appends_with_spare.values() {
            self.record_pop_lengths.entry(pop).or_insert_with(|| {
                let slot = LLVMBuildAlloca(llvm.builder, llvm.int(64), c"record.pop.length".as_ptr());
                (slot, receiver)
            });
        }
        for (index, class) in self.function.records.iter().enumerate() {
            let place = crate::mir::PlaceId(index);
            let place = if self.function.memory.out_places.contains(&place) {
                self.out_pointer()
            } else if self.function.memory.stack_string_parent != Some(place) && self
                .function
                .memory
                .owner_slots
                .contains(&OwnerSlot::Constructor(place))
            {
                null_mut()
            } else {
                LLVMBuildAlloca(llvm.builder, llvm.records[*class], c"record".as_ptr())
            };
            self.places.push(place);
        }
        for (&block, &class) in &self.function.memory.call_slots {
            self.call_slots.insert(
                block,
                LLVMBuildAlloca(llvm.builder, llvm.records[class], c"record.out".as_ptr()),
            );
        }
        for &block in &self.function.memory.list_call_slots {
            self.call_slots.insert(
                block,
                LLVMBuildAlloca(llvm.builder, llvm.list_layout(), c"list.out".as_ptr()),
            );
        }
        for &owner in &self.function.memory.owner_slots {
            let slot = LLVMBuildAlloca(llvm.builder, llvm.ptr(), c"owner.slot".as_ptr());
            LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), slot);
            self.owners.insert(owner, slot);
        }
        if self.function.key_error_payload {
            for &handler in self.function.failure_targets.values() {
                self.caught_integer_keys.entry(handler).or_insert_with(|| {
                    LLVMBuildAlloca(llvm.builder, llvm.int(64), c"caught.error.key".as_ptr())
                });
            }
        }
        if self.function.string_key_error {
            for &handler in self.function.failure_targets.values() {
                self.caught_string_keys.entry(handler).or_insert_with(|| {
                    let ty = llvm.value_type(&Ty::Str);
                    let slot = LLVMBuildAlloca(llvm.builder, ty, c"caught.string.key".as_ptr());
                    LLVMBuildStore(llvm.builder, LLVMConstNull(ty), slot);
                    slot
                });
            }
        }
        if self.function.explicit_error_message {
            let ty = llvm.error_message_type();
            for &handler in self.function.failure_targets.values() {
                self.caught_messages.entry(handler).or_insert_with(|| {
                    let storage = LLVMBuildAlloca(llvm.builder, ty, c"caught.error.message".as_ptr());
                    LLVMBuildStore(llvm.builder, LLVMConstNull(ty), storage);
                    storage
                });
            }
        }
        for (index, ty) in self.function.params.iter().enumerate() {
            let mut input = LLVMGetParam(self.target.function, index as u32);
            if *ty == Ty::Str {
                input = llvm.unpack_string_abi(
                    input,
                    self.function.strings.params[index],
                    (!(self.function.string_key_error || llvm.reference_lists))
                        .then(|| LLVMConstNull(llvm.ptr())),
                );
            }
            llvm.store(ty, self.locals[index], input);
        }

        for id in order {
            llvm.at(self.blocks[id.0]);
            let block = &self.function.blocks[id.0];
            for (value, op) in &block.ops {
                self.values[value.0] = self.operation(*value, op, &self.function.values[value.0]);
                match op {
                    Op::DictScan(dict) => {
                        self.dict_entries
                            .insert(*value, llvm.dict_entries(self.values[dict.0]));
                    }
                    Op::DictNext(_, _, scan) => {
                        self.dict_scan_rows.insert(*value, self.dict_entries[scan]);
                    }
                    Op::DictIteratorNext(dict, _) => {
                        self.dict_scan_rows.insert(*value, llvm.dict_entries(self.values[dict.0]));
                    }
                    _ => {}
                }
                let owner = OwnerSlot::Loaded(*value);
                if self.owners.contains_key(&owner)
                    && !self.function.memory.replaced_container_returns.values().any(|read| read == value)
                {
                    self.publish(owner, self.values[value.0], Some(*value));
                }
            }
            if let Some(ended) = self.function.memory.field_iteration_drops.get(&id) {
                for &owner in ended {
                    let slot = self.owners[&owner];
                    let pointer = LLVMBuildLoad2(llvm.builder, llvm.ptr(), slot, c"iteration.owner".as_ptr());
                    LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), slot);
                    self.release(owner, pointer);
                }
            }
            match block.end.as_ref().unwrap() {
                Term::Jump(edge) => {
                    self.incoming(edge, LLVMGetInsertBlock(llvm.builder));
                    let branch = LLVMBuildBr(llvm.builder, self.blocks[edge.target.0]);
                    if self.align_loops
                        && let Some(&header) = self.function.loop_latches.get(&id)
                    {
                        let loop_id = *loop_ids
                            .entry(header)
                            .or_insert_with(|| llvm.loop_alignment());
                        let kind = LLVMGetMDKindIDInContext(llvm.context, c"llvm.loop".as_ptr(), 9);
                        LLVMSetMetadata(branch, kind, loop_id);
                    }
                }
                Term::If(condition, a, b) => {
                    let original = LLVMGetInsertBlock(llvm.builder);
                    let yes = self.branch_edge(a);
                    let no = self.branch_edge(b);
                    llvm.at(original);
                    llvm.branch(self.values[condition.0], yes, no);
                }
                Term::Return(value) => {
                    let raw = self.values[value.0];
                    let value = if self.function.memory.result == ReturnAbi::CallerSlot {
                        llvm.c_int(8, 0)
                    } else if let Some(repr) = self.function.strings.result {
                        llvm.pack_string_abi(raw, repr, self.function.memory.string_result.owns())
                    } else {
                        raw
                    };
                    let transfer = if self.function.memory.string_result.owns() {
                        let field = if self.function.result == Ty::Bytes { bytes::BYTES_OWNER }
                            else { strings::STRING_OWNER };
                        Some(llvm.extract(raw, field))
                    } else if matches!(
                        self.function.memory.result,
                        ReturnAbi::OwnedHeap | ReturnAbi::SharedHeap
                    ) {
                        Some(raw)
                    } else {
                        None
                    };
                    self.drop_caught_errors();
                    self.cleanup(id, transfer, null_mut());
                    let value = if self.can_fail {
                        llvm.pack(
                            llvm.outcome(llvm.return_type(self.function)),
                            &[value, llvm.c_int(32, 0), llvm.c_int(32, 0)],
                        )
                    } else {
                        value
                    };
                    self.return_outcome(value);
                }
                Term::Throw { fault, span, message } => {
                    assert!(self.can_fail);
                    let status = if let Some(message) = message {
                        let helper = llvm.define(c"pyr_native_prepare_error_message", llvm.int(32),
                            &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64)], false, false);
                        let [data, length, kind, auxiliary] = llvm.string_fields(self.values[message.0]);
                        let prepared = llvm.call(helper,
                            &mut [self.explicit_error_pointer(id), data, length, kind, auxiliary]);
                        llvm.choose(llvm.icmp(Int::LLVMIntEQ, prepared, llvm.c_int(32, 0)), llvm.status(*fault), prepared)
                    } else {
                        llvm.status(*fault)
                    };
                    let site = if *fault == Fault::ServiceHttp { i64::from(span.0) } else { self.line(*span) };
                    self.route_error(id, status, llvm.c_int(32, site));
                }
                Term::Propagate { status, site } => {
                    let origin = *status;
                    let status = LLVMBuildTrunc(llvm.builder, self.values[origin.0], llvm.int(32), c"exception.status".as_ptr());
                    let site = LLVMBuildTrunc(llvm.builder, self.values[site.0], llvm.int(32), c"exception.site".as_ptr());
                    for (kind, ty, slots) in [
                        (Fault::Key, Ty::Int, &self.caught_integer_keys),
                        (Fault::StringKey, Ty::Str, &self.caught_string_keys),
                    ] {
                        let Some(source) = slots.iter()
                            .find_map(|(block, slot)| (self.function.blocks[block.0].params[0] == origin).then_some(*slot))
                        else { continue };
                        let transfer = llvm.block(self.target, c"reraised.key");
                        let ready = llvm.block(self.target, c"reraised.ready");
                        llvm.branch(llvm.icmp(Int::LLVMIntEQ, status, llvm.status(kind)), transfer, ready);
                        llvm.at(transfer);
                        let key = llvm.load(&ty, source);
                        let target = if kind == Fault::Key { self.error_key_pointer(id) }
                            else { self.string_error_pointer_for(id) };
                        llvm.store(&ty, target, key);
                        if kind == Fault::StringKey {
                            LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.value_type(&ty)), source);
                        }
                        llvm.go(ready);
                        llvm.at(ready);
                    }
                    if let Some(source) = self.caught_messages.iter()
                        .find_map(|(block, slot)| (self.function.blocks[block.0].params[0] == origin).then_some(*slot))
                    {
                        let transfer = llvm.block(self.target, c"reraised.message");
                        let ready = llvm.block(self.target, c"reraised.message.ready");
                        llvm.branch(llvm.icmp(Int::LLVMIntEQ, status, llvm.status(Fault::ValueMessage)), transfer, ready);
                        llvm.at(transfer);
                        let ty = llvm.error_message_type();
                        let message = LLVMBuildLoad2(llvm.builder, ty, source, c"error.message".as_ptr());
                        LLVMBuildStore(llvm.builder, message, self.explicit_error_pointer(id));
                        LLVMBuildStore(llvm.builder, LLVMConstNull(ty), source);
                        llvm.go(ready);
                        llvm.at(ready);
                    }
                    self.route_error(id, status, site);
                }
                Term::Try {
                    operation,
                    success,
                    span,
                } => {
                    let proven = self.function.facts.proven_overflow_checks.contains(&id);
                    let infallible_call = matches!(operation, Fallible::Call(target, _) if !self.fallible_targets[*target]);
                    let owner = match operation {
                        Fallible::Record(place, _) => Some(OwnerSlot::Constructor(*place)),
                        Fallible::ServiceAwait(operation, _) if operation.owns_result() => Some(OwnerSlot::Returned(id)),
                        Fallible::Call(..)
                        | Fallible::StartupEnvironment(..)
                        | Fallible::StringConcat(..)
                        | Fallible::BytesConcat(..)
                        | Fallible::BytesFromArray(..) | Fallible::BytesBase64(..)
                        | Fallible::JsonEncode(..)
                        | Fallible::NativeIo(IoKind::ReadFile | IoKind::TcpExchange | IoKind::TcpReceive | IoKind::AwaitTcpReceive, _)
                        | Fallible::JsonMaterializeString(..)
                        | Fallible::StringFieldRead(..)
                        | Fallible::OptionalValue(..) | Fallible::OptionalClone(..)
                        | Fallible::OptionalGet(..) | Fallible::OptionalFieldRead(..)
                        | Fallible::StringIndex(..)
                        | Fallible::StringSlice(..)
                        | Fallible::DictNew(..)
                        | Fallible::DictStringKey(..)
                        | Fallible::DictRead(..)
                        | Fallible::DictReadRefPresent(..)
                        | Fallible::ListNew(..)
                        | Fallible::ListRead(..)
                        | Fallible::ListPop(..)
                        | Fallible::ListPopLast(..)
                        | Fallible::ListSlice(..) => Some(OwnerSlot::Returned(id)),
                        _ => None,
                    }
                    .filter(|owner| {
                        self.owners.contains_key(owner)
                            && !self.function.strings.forwarded_windows.contains(&id)
                    });
                    let stack_record = matches!(operation, Fallible::Record(..)) && owner.is_none();
                    if let Some(&(slot, receiver)) = self.record_pop_lengths.get(&id) {
                        let before = llvm.list_len(self.values[receiver.0]);
                        let after = LLVMBuildSub(llvm.builder, before, llvm.c_int(64, 1), c"record.pop.after".as_ptr());
                        llvm.store(&Ty::Int, slot, after);
                    }
                    let (value, status, site) =
                        self.fallible(id, operation, *success, self.line(*span), proven)?;
                    let result_ty = &self.function.values[self.function.blocks[success.0].params[0].0];
                    let owner_pointer = match (owner, result_ty) {
                        (Some(_), Ty::Str) => llvm.extract(value, strings::STRING_OWNER),
                        (Some(_), Ty::Bytes) => llvm.extract(value, bytes::BYTES_OWNER),
                        (Some(_), Ty::Optional(_)) => llvm.optional_owner(result_ty, value),
                        _ => value,
                    };
                    let origin = LLVMGetInsertBlock(llvm.builder);
                    let ok = self.blocks[success.0];
                    let phi = self.values[self.function.blocks[success.0].params[0].0];
                    if self.can_fail && !proven && !infallible_call && !stack_record {
                        let fail = llvm.block(self.target, c"error");
                        let acquired = owner.map(|_| llvm.block(self.target, c"owned"));
                        let success = llvm.icmp(Int::LLVMIntEQ, status, llvm.c_int(32, 0));
                        llvm.checked_branch(success, acquired.unwrap_or(ok), fail);
                        if let (Some(acquired), Some(owner)) = (acquired, owner) {
                            llvm.at(acquired);
                            self.publish(owner, owner_pointer, None);
                            llvm.go(ok);
                        }
                        LLVMAddIncoming(
                            phi,
                            &mut [value][0],
                            &mut [acquired.unwrap_or(origin)][0],
                            1,
                        );
                        llvm.at(fail);
                        self.route_error(id, status, site);
                    } else {
                        if let Some(owner) = owner {
                            self.publish(owner, owner_pointer, None);
                        }
                        LLVMAddIncoming(phi, &mut [value][0], &mut [origin][0], 1);
                        llvm.go(ok);
                    }
                }
            }
        }
        Ok(())
    }

    unsafe fn return_outcome(&self, value: LLVMValueRef) {
        if let Some(coroutine) = &self.coroutine {
            coroutine.finish(self.llvm, value);
        } else {
            LLVMBuildRet(self.llvm.builder, value);
        }
    }

    unsafe fn route_error(&self, block: BlockId, status: LLVMValueRef, site: LLVMValueRef) {
        let llvm = self.llvm;
        if let Some(&handler) = self.function.failure_targets.get(&block) {
            let [status_parameter, site_parameter] = self.function.blocks[handler.0].params[..] else {
                unreachable!("verified error edge shape");
            };
            let from = LLVMGetInsertBlock(llvm.builder);
            for (parameter, value) in [(status_parameter, status), (site_parameter, site)] {
                let value = LLVMBuildZExt(llvm.builder, value, llvm.int(64), c"error.edge".as_ptr());
                LLVMAddIncoming(self.values[parameter.0], &mut [value][0], &mut [from][0], 1);
            }
            llvm.go(self.blocks[handler.0]);
        } else {
            self.drop_caught_errors();
            let protected = self.preserved_error_owner(status);
            self.cleanup(block, None, protected);
            let result = llvm.pack(
                llvm.outcome(llvm.return_type(self.function)),
                &[LLVMConstNull(llvm.return_type(self.function)), status, site],
            );
            self.return_outcome(result);
        }
    }

    unsafe fn drop_caught_errors(&self) {
        let handlers: BTreeSet<_> = self.caught_messages.keys().chain(self.caught_string_keys.keys()).copied().collect();
        for handler in handlers {
            self.drop_caught_error(handler);
        }
    }

    unsafe fn drop_caught_error(&self, handler: BlockId) {
        let llvm = self.llvm;
        if let Some(&slot) = self.caught_messages.get(&handler) {
            let drop = llvm.define(c"pyr_native_drop_error_message", LLVMVoidTypeInContext(llvm.context),
                &mut [llvm.ptr()], false, false);
            llvm.call(drop, &mut [slot]);
        }
        if let Some(&slot) = self.caught_string_keys.get(&handler) {
            let key = llvm.load(&Ty::Str, slot);
            let owner = llvm.extract(key, strings::STRING_OWNER);
            if llvm.reference_lists {
                let claimed = llvm.icmp(Int::LLVMIntSLT, llvm.extract(key, 2), llvm.c_int(64, 0));
                let owned = llvm.choose(claimed, owner, LLVMConstNull(llvm.ptr()));
                llvm.list_ownership(c"pyr_native_ref_owner_drop", owned);
            } else {
                llvm.list_ownership(c"free", owner);
            }
            LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.value_type(&Ty::Str)), slot);
        }
    }

    fn line(&self, span: crate::Span) -> i64 {
        self.source
            .get(..span.0 as usize)
            .unwrap_or("")
            .bytes()
            .filter(|byte| *byte == b'\n')
            .count() as i64
            + 1
    }

    unsafe fn branch_edge(&self, edge: &Edge) -> LLVMBasicBlockRef {
        if edge.args.is_empty() {
            return self.blocks[edge.target.0];
        }
        // LLVM PHI incoming values are identified by predecessor block, even
        // when two MIR edges from one terminator lead to the same block.
        let edge_block = self.llvm.block(self.target, c"edge");
        self.llvm.at(edge_block);
        self.incoming(edge, edge_block);
        self.llvm.go(self.blocks[edge.target.0]);
        edge_block
    }

    unsafe fn incoming(&self, edge: &Edge, predecessor: LLVMBasicBlockRef) {
        for (&param, arg) in self.function.blocks[edge.target.0]
            .params
            .iter()
            .zip(&edge.args)
        {
            LLVMAddIncoming(
                self.values[param.0],
                &mut [self.values[arg.0]][0],
                &mut [predecessor][0],
                1,
            );
        }
    }

    unsafe fn operation(&self, id: crate::mir::ValueId, op: &Op, ty: &Ty) -> LLVMValueRef {
        let llvm = self.llvm;
        let value = |id: ValueId| self.values[id.0];
        let type_of = |id: ValueId| &self.function.values[id.0];
        match op {
            Op::ResetError(handler) => {
                self.drop_caught_error(*handler);
                llvm.c_int(8, 0)
            }
            Op::Const(c) => llvm.constant(*c),
            Op::OptionalNone(_) => LLVMConstNull(llvm.value_type(ty)),
            Op::OptionalValue(input) => llvm.pack_optional(ty, value(*input)),
            Op::OptionalTest(input, invert) => {
                let present = llvm.optional_present(type_of(*input), value(*input));
                if *invert { LLVMBuildNot(llvm.builder, present, c"optional.absent".as_ptr()) } else { present }
            }
            Op::OptionalGet(input, _) => llvm.optional_data(type_of(*input), value(*input)),
            Op::String(literal) => llvm.string_literal(literal),
            Op::StringLength(id) => llvm.extract(value(*id), 1),
            Op::Bytes(literal) => llvm.bytes_literal(literal),
            Op::BytesLength(id) => llvm.extract(value(*id), 1),
            Op::JsonSyntaxOffset(id) => {
                let input = value(*id);
                let checker = llvm.define(c"pyr_native_json_syntax_offset", llvm.int(64),
                    &mut [llvm.ptr(), llvm.int(64)], false, false);
                llvm.call(checker, &mut [llvm.extract(input, 0), llvm.extract(input, 1)])
            }
            Op::StringFieldLength(base, field) => {
                let Ty::Record(class) = type_of(*base) else { unreachable!() };
                let addr = llvm.record_field_address(*class, value(*base), *field);
                llvm.extract(llvm.load(&Ty::Str, addr), 1)
            }
            Op::DictLength(..)
            | Op::DictContains(..)
            | Op::DictScan(..)
            | Op::DictNext(..)
            | Op::DictIteratorNext(..)
            | Op::DictHasEntry(..)
            | Op::DictKeyAt(..)
            | Op::DictReadPresent(..)
            | Op::DictWritePresent(..) => self.dict_operation(id, op, ty),
            Op::ListLength(id) => llvm.list_len(value(*id)),
            Op::ListHasIndex(list, index) => {
                llvm.icmp(Int::LLVMIntULT, value(*index), llvm.list_len(value(*list)))
            }
            Op::ListReadGuarded(list, index, _) => {
                let ty = if *type_of(*list) == Ty::List(ListElement::ByteArray) { &Ty::ByteSlot } else { ty };
                llvm.guarded_list_load(ty, value(*list), value(*index))
            }
            Op::ListAdvance(index, _) => LLVMBuildNSWAdd(
                llvm.builder,
                value(*index),
                llvm.c_int(64, 1),
                c"cursor.next".as_ptr(),
            ),
            Op::Load(local) => llvm.load(ty, self.locals[local.0]),
            Op::Store(local, source) => {
                let owner = OwnerSlot::Local(*local);
                if self.owners.contains_key(&owner) {
                    if let Some(origin) = self.function.memory.record_local_moves.get(&id) {
                        let incoming = self.owners[&OwnerSlot::Returned(*origin)];
                        let target = self.owners[&owner];
                        let old = LLVMBuildLoad2(llvm.builder, llvm.ptr(), target, c"old.record.owner".as_ptr());
                        LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), incoming);
                        LLVMBuildStore(llvm.builder, value(*source), target);
                        if self.function.memory.nonfinal_record_replacements.contains(&id) {
                            llvm.release_nonfinal_record(old);
                        } else {
                            self.release(owner, old);
                        }
                    } else {
                        self.publish(owner, value(*source), Some(*source));
                    }
                }
                llvm.store(type_of(*source), self.locals[local.0], value(*source));
                llvm.c_int(8, 0)
            }
            Op::Truth(id) => llvm.truth(type_of(*id), value(*id)),
            Op::Binary(op, left, right) => {
                if let Some(&(point, expected)) = self.function.strings.scalar_matches.get(&id) {
                    let predicate = if *op == Binary::Eq {
                        Int::LLVMIntEQ
                    } else {
                        Int::LLVMIntNE
                    };
                    llvm.icmp(predicate, value(point), llvm.c_int(32, i64::from(expected)))
                } else if *type_of(*left) == Ty::Str {
                    llvm.string_compare(
                        *op,
                        value(*left),
                        value(*right),
                        self.string_repr(*left),
                        self.string_repr(*right),
                    )
                } else if *type_of(*left) == Ty::Bytes {
                    llvm.bytes_compare(*op, value(*left), value(*right))
                } else if type_of(*left) != type_of(*right) {
                    llvm.mixed_numeric_compare(*op, type_of(*left), value(*left), value(*right))
                } else {
                    llvm.binary(*op, type_of(*left), value(*left), value(*right))
                }
            }
            Op::Identity(left, right, invert) => llvm.icmp(
                if *invert {
                    Int::LLVMIntNE
                } else {
                    Int::LLVMIntEQ
                },
                value(*left),
                value(*right),
            ),
            Op::Unary(Unary::Negate, id) => LLVMBuildFNeg(llvm.builder, value(*id), c"".as_ptr()),
            Op::Unary(Unary::Not, id) => LLVMBuildNot(
                llvm.builder,
                llvm.truth(type_of(*id), value(*id)),
                c"".as_ptr(),
            ),
            Op::Unary(Unary::IntToFloat, id) => LLVMBuildSIToFP(
                llvm.builder,
                value(*id),
                llvm.value_type(&Ty::Float),
                c"".as_ptr(),
            ),
            Op::Unary(Unary::BoolToInt, id) => {
                LLVMBuildZExt(llvm.builder, value(*id), llvm.int(64), c"".as_ptr())
            }
            Op::Record(place, args) => self.initialize_record(*place, args, self.places[place.0], None, &BTreeMap::new()),
            Op::Field(base, field) => {
                let Ty::Record(class) = type_of(*base) else {
                    unreachable!()
                };
                let addr = llvm.record_field_address(*class, value(*base), *field);
                llvm.load(ty, addr)
            }
            Op::StoreField(base, field, source) => {
                if self.function.memory.self_record_field_writes.contains(&id) {
                    return llvm.c_int(8, 0);
                }
                let Ty::Record(class) = type_of(*base) else {
                    unreachable!()
                };
                let addr = llvm.record_field_address(*class, value(*base), *field);
                let ty = type_of(*source);
                let next = value(*source);
                let container = ty.container_field_layout();
                if let Some(&read) = self.function.memory.replaced_container_returns.get(&id) {
                    let layout = container.expect("verified container field transfer");
                    let previous = llvm.load(ty, addr);
                    if let Some(&site) = self.function.memory.moved_container_replacements.get(&id) {
                        LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()),
                            self.owners[&OwnerSlot::Returned(site)]);
                    } else {
                        llvm.retain_container_field(layout, next);
                    }
                    llvm.store(ty, addr, next);
                    LLVMBuildStore(llvm.builder, previous, self.owners[&OwnerSlot::Loaded(read)]);
                    return llvm.c_int(8, 0);
                }
                if matches!(ty, Ty::Record(_)) || container.is_some() {
                    let previous = llvm.load(ty, addr);
                    let write = llvm.block(self.target, c"field.replace");
                    let done = llvm.block(self.target, c"field.replaced");
                    llvm.branch(llvm.icmp(Int::LLVMIntEQ, previous, next), done, write);
                    llvm.at(write);
                    if let Some(layout) = container {
                        llvm.retain_container_field(layout, next);
                        llvm.store(ty, addr, next);
                        llvm.release_container_field(layout, previous, self.record_field_releases);
                    } else if let Ty::Record(child) = ty {
                        let (retain, leaf_release) = self.heap.unwrap().shared.unwrap();
                        llvm.call(retain, &mut [next]);
                        llvm.store(ty, addr, next);
                        let release = self.record_field_releases.get(child).copied().unwrap_or(leaf_release);
                        llvm.call(release, &mut [previous]);
                    }
                    llvm.go(done);
                    llvm.at(done);
                } else {
                    llvm.store(ty, addr, next);
                }
                llvm.c_int(8, 0)
            }
            Op::Aggregate(parts) => llvm.pack(
                llvm.value_type(ty),
                &parts.iter().map(|id| value(*id)).collect::<Vec<_>>(),
            ),
            Op::Extract(base, index) => llvm.extract(value(*base), *index),
        }
    }

    unsafe fn initialize_record(
        &self,
        place: crate::mir::PlaceId,
        args: &[ValueId],
        ptr: LLVMValueRef,
        initialization: Option<&InfallibleFieldInitialization>,
        prepared: &BTreeMap<usize, LLVMValueRef>,
    ) -> LLVMValueRef {
        let llvm = self.llvm;
        let class = self.function.records[place.0];
        let record = &self.plan.records()[class];
        for (field, init) in &record.initializers {
            let location = llvm.record_field_address(class, ptr, *field);
            let field_ty = &record.fields[*field].1;
            let initial = match init {
                FieldInit::Constant(Constant::None) if field_ty.optional_payload().is_some() =>
                    LLVMConstNull(llvm.value_type(field_ty)),
                FieldInit::Constant(c) if field_ty.optional_payload().is_some() =>
                    llvm.pack_optional(field_ty, llvm.constant(*c)),
                FieldInit::Constant(c) => llvm.constant(*c),
                FieldInit::Param(index) => prepared.get(field).copied().unwrap_or_else(|| {
                    let arg = args[*index];
                    let input_ty = &self.function.values[arg.0];
                    let value = self.values[arg.0];
                    if field_ty.optional_payload().is_some() && *input_ty == Ty::None {
                        LLVMConstNull(llvm.value_type(field_ty))
                    } else if field_ty.optional_payload() == Some(input_ty) {
                        llvm.pack_optional(field_ty, value)
                    } else {
                        value
                    }
                }),
                FieldInit::String(text) => {
                    let value = llvm.string_literal(&crate::mir::string::StringLiteral::new(text));
                    if field_ty.optional_payload().is_some() { llvm.pack_optional(field_ty, value) } else { value }
                }
            };
            if let Some(&param) = initialization.and_then(|proof| proof.retains.get(field)) {
                let value = self.values[args[param].0];
                if let Some(payload) = field_ty.optional_payload() {
                    self.retain_nullable(payload, value);
                } else if let Some(layout) = field_ty.container_field_layout() {
                    llvm.retain_container_field(layout, value);
                } else {
                    let (retain, _) = self.heap.unwrap().shared.unwrap();
                    llvm.call(retain, &mut [value]);
                }
            }
            llvm.store(field_ty, location, initial);
            if let Some(&site) = initialization.and_then(|proof| proof.moved_strings.get(field)
                .or_else(|| proof.moved_returned_owners.get(field))) {
                let owner = self.owners[&OwnerSlot::Returned(site)];
                LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), owner);
            }
            if let Some(&child) = initialization.and_then(|proof| proof.moves.get(field)) {
                let owner = self.owners[&OwnerSlot::Constructor(child)];
                LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), owner);
            }
        }
        ptr
    }

    unsafe fn explicit_error_pointer(&self, block: BlockId) -> LLVMValueRef {
        assert!(self.function.explicit_error_message);
        if let Some(handler) = self.function.failure_targets.get(&block) {
            return self.caught_messages[handler];
        }
        let index = self.function.params.len()
            + usize::from(self.function.memory.result == ReturnAbi::CallerSlot)
            + usize::from(self.function.key_error_payload)
            + usize::from(self.function.string_key_error);
        LLVMGetParam(self.target.function, index as u32)
    }

    unsafe fn fallible(
        &mut self,
        block: BlockId,
        op: &Fallible,
        success: BlockId,
        line: i64,
        proven: bool,
    ) -> Result<(LLVMValueRef, LLVMValueRef, LLVMValueRef), String> {
        let llvm = self.llvm;
        let at = llvm.c_int(32, line);
        let zero = llvm.c_int(32, 0);
        let value = |id: ValueId| self.values[id.0];
        let payload = match op {
            Fallible::StartupEnvironment(read) => self.checked_startup_environment(read),
            Fallible::ServiceAwait(operation, arguments) => self.coroutine.as_ref()
                .ok_or("external await outside a verified service frame")?
                .await_operation(llvm, *operation, &arguments.iter()
                    .map(|id| (value(*id), &self.function.values[id.0])).collect::<Vec<_>>()),
            Fallible::ServiceCheckpoint => (llvm.c_int(8, 0),
                self.coroutine.as_ref().ok_or("unlowered service checkpoint")?.checkpoint(llvm)),
            Fallible::BytesIndex(bytes, index) => llvm.bytes_index(value(*bytes), value(*index)),
            Fallible::BytesSlice(bytes, lower, upper, step) =>
                llvm.bytes_slice(value(*bytes), value(*lower), value(*upper), *step),
            Fallible::BytesConcat(..) | Fallible::BytesFromArray(..) | Fallible::BytesBase64(..) => self.checked_bytes(op),
            Fallible::NativeIo(kind, args) => self.checked_native_io(*kind, args),
            Fallible::JsonScalarRecordArgs(input, class, window) =>
                self.checked_json_record_args(value(*input), *class, window.map(value)),
            Fallible::JsonArrayNext(input, range, cursor) =>
                self.checked_json_array_next(value(*input), value(*range), value(*cursor)),
            Fallible::JsonEncode(input, output) => match *output {
                JsonOutput::Record(class) => self.checked_json_record_encode(value(*input), class),
                JsonOutput::RecordList(class) => self.checked_json_list_encode(value(*input), class),
                JsonOutput::String => self.checked_json_string_encode(value(*input)),
            },
            Fallible::JsonMaterializeString(input, range, nullable) =>
                self.checked_json_string(value(*input), value(*range), *nullable),
            Fallible::OptionalValue(..) | Fallible::OptionalClone(..) | Fallible::OptionalGet(..)
            | Fallible::OptionalFieldRead(..) | Fallible::OptionalFieldWrite(..) => self.checked_optional(block, op),
            Fallible::DictNew(..)
            | Fallible::DictRead(..)
            | Fallible::DictReadRefPresent(..)
            | Fallible::DictSet(..)
            | Fallible::DictReplacePresent(..)
            | Fallible::DictDelete(..)
            | Fallible::DictStringKey(..) => self.checked_dict(block, op),
            Fallible::ListNew(..)
            | Fallible::ListRead(..)
            | Fallible::ListWrite(..)
            | Fallible::ListAppend(..)
            | Fallible::ListPop(..)
            | Fallible::ListPopLast(..)
            | Fallible::ListSlice(..) => self.checked_list(block, op),
            Fallible::StringConcat(..) | Fallible::StringIndex(..) | Fallible::StringSlice(..) => {
                let (data, status) = self.checked_string(block, op);
                if let Some(window) = self.function.strings.concat_windows.get(&block) {
                    let second = llvm.icmp(Int::LLVMIntUGE, status, llvm.c_int(32, 256));
                    let fault =
                        LLVMBuildAnd(llvm.builder, status, llvm.c_int(32, 255), c"".as_ptr());
                    return Ok((
                        data,
                        fault,
                        llvm.choose(second, llvm.c_int(32, self.line(window.site)), at),
                    ));
                }
                (data, status)
            }
            Fallible::StringFieldRead(base, field) => {
                let address = self.string_field_address(*base, *field);
                let view = llvm.load(&Ty::Str, address);
                if self.function.memory.moved_string_field_returns.contains(&block)
                    || self.function.memory.moved_local_string_reads.contains(&block)
                {
                    // The fresh local parent has no observer before its cleanup.
                    llvm.store(&Ty::Str, address, LLVMConstNull(llvm.value_type(&Ty::Str)));
                    return Ok((view, zero, at));
                }
                if self.function.memory.borrowed_field_keys.values().any(|&(site, ..)| site == block) {
                    if self.function.memory.static_field_keys.contains(&block) {
                        return Ok((view, zero, at));
                    }
                    let (key, status) = self.borrow_string_field_key(view);
                    return Ok((key, status, at));
                }
                let owner = llvm.extract(view, strings::STRING_OWNER);
                let static_view = llvm.icmp(Int::LLVMIntEQ, owner, LLVMConstNull(llvm.ptr()));
                let status = self.acquire_string_field(view, false, static_view);
                (llvm.load(&Ty::Str, self.string_out), status)
            }
            Fallible::StringFieldWrite(base, field, incoming) => {
                (llvm.c_int(8, 0), self.write_string_field(block, *base, *field, *incoming))
            }
            Fallible::Record(place, args) => {
                if !self.owners.contains_key(&OwnerSlot::Constructor(*place)) {
                    let class = self.function.records[place.0];
                    if !self.plan.record_field_modes()[class].is_empty()
                        && !self.function.memory.stack_field_places.contains(place)
                    {
                        return Err("record storage lacks a verified stack lifetime".into());
                    }
                    (
                        self.initialize_record(*place, args, self.places[place.0], None, &BTreeMap::new()),
                        zero,
                    )
                } else {
                    let class = self.function.records[place.0];
                    let size = LLVMABISizeOfType(llvm.data, llvm.records[class]);
                    if LLVMABIAlignmentOfType(llvm.data, llvm.records[class]) > 8 {
                        return Err(
                            "native record allocation exceeds the supported alignment".into()
                        );
                    }
                    let shared = self
                        .function
                        .memory
                        .shared_slots
                        .contains(&OwnerSlot::Constructor(*place));
                    let initialization = self.function.memory.infallible_field_initializations.get(place);
                    if !self.plan.record_field_modes()[class].is_empty()
                        && !(shared && initialization.is_some_and(|proof| proof.shared_count_ceiling < u64::MAX))
                    {
                        return Err("record allocation lacks an infallible reference field initialization proof".into());
                    }
                    let total = size
                        .checked_add(if shared { 8 } else { 0 })
                        .and_then(|size| i64::try_from(size).ok())
                        .ok_or("native record storage size exceeds the allocator ABI")?;
                    if let Some(proof) = initialization
                        && !proof.prepared_strings.is_empty()
                    {
                        let (value, status) = self.checked_string_record(*place, args, proof, total);
                        return Ok((value, status, at));
                    }
                    let base = llvm.call(self.heap.unwrap().allocate, &mut [llvm.c_int(64, total)]);
                    let failed = llvm.icmp(Int::LLVMIntEQ, base, LLVMConstNull(llvm.ptr()));
                    let initialize = llvm.block(self.target, c"record.init");
                    let done = llvm.block(self.target, c"record.status");
                    llvm.branch(failed, done, initialize);
                    llvm.at(initialize);
                    let ptr = if shared {
                        LLVMBuildStore(llvm.builder, llvm.c_int(64, 1), base);
                        llvm.byte_offset(base, 8)
                    } else {
                        base
                    };
                    self.initialize_record(*place, args, ptr, initialization, &BTreeMap::new());
                    llvm.go(done);
                    llvm.at(done);
                    // The failed address has no payload. Compute the offset without an inbounds claim.
                    let payload = if shared {
                        llvm.byte_offset(base, 8)
                    } else {
                        base
                    };
                    (
                        payload,
                        llvm.choose(failed, llvm.c_int(32, Fault::Memory as i64), zero),
                    )
                }
            }
            Fallible::Binary(Binary::Add | Binary::Sub | Binary::Mul, a, b) => {
                if proven {
                    let scalar = match op {
                        Fallible::Binary(Binary::Add, ..) => {
                            LLVMBuildAdd(llvm.builder, value(*a), value(*b), c"".as_ptr())
                        }
                        Fallible::Binary(Binary::Sub, ..) => {
                            LLVMBuildSub(llvm.builder, value(*a), value(*b), c"".as_ptr())
                        }
                        _ => LLVMBuildMul(llvm.builder, value(*a), value(*b), c"".as_ptr()),
                    };
                    return Ok((scalar, zero, at));
                }
                let name = match op {
                    Fallible::Binary(Binary::Add, ..) => "llvm.sadd.with.overflow",
                    Fallible::Binary(Binary::Sub, ..) => "llvm.ssub.with.overflow",
                    _ => "llvm.smul.with.overflow",
                };
                llvm.checked_integer(name, value(*a), value(*b))
            }
            Fallible::Negate(id) if proven => {
                (LLVMBuildNeg(llvm.builder, value(*id), c"".as_ptr()), zero)
            }
            Fallible::Negate(id) => {
                llvm.checked_integer("llvm.ssub.with.overflow", llvm.c_int(64, 0), value(*id))
            }
            Fallible::Binary(Binary::Modulo, a, b)
                if self.function.facts.unsigned_remainders.contains(&block) =>
            {
                (
                    LLVMBuildURem(llvm.builder, value(*a), value(*b), c"".as_ptr()),
                    zero,
                )
            }
            Fallible::Binary(Binary::FloorDivide | Binary::Modulo, a, b) => llvm.floor(
                self.target,
                value(*a),
                value(*b),
                matches!(op, Fallible::Binary(Binary::Modulo, ..)),
            ),
            Fallible::Binary(Binary::Divide, a, b) => {
                llvm.divide(self.target, value(*a), value(*b))
            }
            Fallible::IntDivide(a, b, _) => {
                let f64 = llvm.value_type(&Ty::Float);
                let left = LLVMBuildSIToFP(llvm.builder, value(*a), f64, c"".as_ptr());
                let right = LLVMBuildSIToFP(llvm.builder, value(*b), f64, c"".as_ptr());
                llvm.divide(self.target, left, right)
            }
            Fallible::Call(id, args) => {
                if let Some(&(list, item, pop, _)) = self.function.memory.record_appends_with_spare.get(&block) {
                    let Ty::List(element) = self.function.values[list.0] else { unreachable!() };
                    let list = value(list);
                    let index = llvm.load(&Ty::Int, self.record_pop_lengths[&pop].0);
                    self.write_appended_list_slot(block, list, index,
                        element, RefListLayout::default(), item);
                    return Ok((llvm.c_int(8, 0), zero, at));
                }
                let callee = &self.plan.functions()[*id];
                let mut arguments = args
                    .iter()
                    .zip(&callee.params)
                    .enumerate()
                    .map(|(index, (id, ty))| {
                        if *ty == Ty::Str {
                            llvm.pack_string_abi(
                                value(*id),
                                callee.strings.params[index],
                                callee.string_key_error || llvm.reference_lists,
                            )
                        } else {
                            value(*id)
                        }
                    })
                    .collect::<Vec<_>>();
                let out = if self.plan.functions()[*id].memory.result == ReturnAbi::CallerSlot {
                    let out = if self.function.memory.out_calls.contains(&block) {
                        self.out_pointer()
                    } else {
                        self.call_slots[&block]
                    };
                    let owner = OwnerSlot::Returned(block);
                    if self.function.memory.list_buffer_owners.contains(&owner)
                        && self.function.memory.recycled.contains(&owner)
                    {
                        let slot = self.owners[&owner];
                        let previous =
                            LLVMBuildLoad2(llvm.builder, llvm.ptr(), slot, c"old.out".as_ptr());
                        // Any old alias would have forced a shared return instead.
                        self.release(owner, previous);
                        LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), slot);
                    }
                    if self.function.memory.list_call_slots.contains(&block) {
                        let data = self
                            .list_call_data
                            .get(&block)
                            .copied()
                            .unwrap_or_else(|| LLVMConstNull(llvm.ptr()));
                        let capacity = self
                            .function
                            .memory
                            .list_stack_call_slots
                            .get(&block)
                            .copied()
                            .unwrap_or(0);
                        LLVMBuildStore(llvm.builder, data, llvm.list_field(out, 0));
                        llvm.store(
                            &Ty::Int,
                            llvm.list_field(out, 2),
                            llvm.c_int(64, capacity as i64),
                        );
                    }
                    arguments.push(out);
                    Some(out)
                } else {
                    None
                };
                if callee.key_error_payload {
                    arguments.push(self.error_key_pointer(block));
                }
                if callee.string_key_error {
                    arguments.push(self.string_error_pointer_for(block));
                }
                if callee.explicit_error_message {
                    arguments.push(self.explicit_error_pointer(block));
                }
                let target = self.targets[*id].expect("verified reachable call");
                let result = if self.suspending_targets.contains(id) {
                    self.coroutine.as_ref().ok_or("suspending call outside a verified service frame")?
                        .await_call(llvm, target, arguments, llvm.outcome(llvm.return_type(callee)))
                } else {
                    llvm.call(target, &mut arguments)
                };
                let (mut data, status, site) = if self.fallible_targets[*id] {
                    (
                        out.unwrap_or_else(|| llvm.extract(result, 0)),
                        llvm.extract(result, 1),
                        llvm.extract(result, 2),
                    )
                } else {
                    (out.unwrap_or(result), zero, at)
                };
                if let Some(repr) = callee.strings.result {
                    let owner = match callee.memory.string_result {
                        crate::mir::memory::StringReturn::BorrowedFromParam(index) => {
                            let present =
                                llvm.icmp(Int::LLVMIntNE, llvm.extract(data, 1), llvm.c_int(64, 0));
                            Some(llvm.choose(
                                present,
                                llvm.extract(value(args[index]), strings::STRING_OWNER),
                                LLVMConstNull(llvm.ptr()),
                            ))
                        }
                        crate::mir::memory::StringReturn::StaticView => {
                            Some(LLVMConstNull(llvm.ptr()))
                        }
                        _ => None,
                    };
                    data = llvm.unpack_string_abi(data, repr, owner);
                }
                return Ok((data, status, site));
            }
            Fallible::Input => {
                let input = llvm.call(self.input.ok_or("missing input helper")?, &mut []);
                (llvm.extract(input, 0), llvm.extract(input, 1))
            }
            Fallible::Print(id) if self.function.values[id.0] == Ty::Str => {
                self.checked_string(block, op)
            }
            Fallible::Print(id) => llvm.print(&self.function.values[id.0], value(*id))?,
            Fallible::Bridge(id, mode) => {
                let helper = match mode {
                    BridgeMode::Roundtrip => self.bridge_roundtrip,
                    _ => self.bridge_fixture,
                };
                let result = llvm.call(
                    helper.ok_or("missing bridge helper")?,
                    &mut [value(*id), llvm.c_int(1, i64::from(*mode == BridgeMode::StaleFixture))],
                );
                (llvm.extract(result, 0), llvm.extract(result, 1))
            }
            Fallible::Raise(fault) => {
                let param = self.function.blocks[success.0].params[0];
                (
                    LLVMConstNull(llvm.value_type(&self.function.values[param.0])),
                    llvm.c_int(32, *fault as i64),
                )
            }
            _ => unreachable!("verified checked instruction"),
        };
        Ok((payload.0, payload.1, at))
    }
}

pub fn emit(
    plan: &VerifiedMir,
    source: &str,
    path: &str,
    optimized: bool,
    object: &Path,
    assembly: &Path,
) -> Result<Emitted, String> {
    emit_project(plan, source, path, &[], optimized, object, assembly)
}

pub fn emit_project(
    plan: &VerifiedMir,
    source: &str,
    path: &str,
    origins: &[crate::SourceOrigin],
    optimized: bool,
    object: &Path,
    assembly: &Path,
) -> Result<Emitted, String> {
    emit_unit(plan, source, path, origins, optimized, object, assembly, None)
}

fn emit_unit(
    plan: &VerifiedMir,
    source: &str,
    path: &str,
    origins: &[crate::SourceOrigin],
    optimized: bool,
    object: &Path,
    assembly: &Path,
    service: Option<service_entry::Export<'_>>,
) -> Result<Emitted, String> {
    // LLVM handles never leave this function and all application operands have
    // been checked by the MIR verifier before this unsafe interface is entered.
    unsafe {
        let mut llvm = Module::new(path, optimized)?;
        llvm.service_json = service.is_some();
        llvm.encoded_json_layout_keys = service.as_ref().is_some_and(|export| export.encoded_layout_keys);
        let mut layouts = Vec::new();
        for record in plan.records() {
            let mut fields = record
                .fields
                .iter()
                .map(|(_, ty)| llvm.memory_type(ty))
                .collect::<Vec<_>>();
            let ty = llvm.aggregate(&mut fields);
            layouts.push(TypeLayout {
                size: LLVMABISizeOfType(llvm.data, ty),
                alignment: LLVMABIAlignmentOfType(llvm.data, ty),
                field_offsets: (0..fields.len())
                    .map(|index| LLVMOffsetOfElement(llvm.data, ty, index as u32))
                    .collect(),
            });
            llvm.records.push(ty);
        }
        let suspending = if service.is_some() {
            crate::mir::suspension::transitive(plan.functions())
        } else {
            BTreeSet::new()
        };
        let may_fail = plan
            .functions()
            .iter().enumerate()
            .map(|(id, function)| function.effects.may_fail || suspending.contains(&id))
            .collect::<Vec<_>>();
        let entry_fallible = plan.entry().effects.may_fail;
        let functions = plan
            .functions()
            .iter()
            .chain(std::iter::once(plan.entry()))
            .collect::<Vec<_>>();
        let reference_list_layouts: BTreeSet<_> = functions.iter().enumerate()
            .filter(|(index, _)| plan.is_live(*index))
            .flat_map(|(index, function)| function.values.iter()
                .zip(&plan.reference_list_layouts(index).values)
                .filter_map(|(ty, layout)| (*ty == Ty::List(ListElement::Str)).then_some(*layout)))
            .collect();
        llvm.field_string_list_layout = plan.reference_list_layouts(plan.functions().len()).field_list;
        llvm.literal_descriptors = reference_list_layouts.iter().any(|layout| {
            matches!(layout, RefListLayout::Static | RefListLayout::Whole | RefListLayout::Range)
        });
        llvm.reference_dicts = functions.iter().enumerate().any(|(index, function)| {
            plan.is_live(index) && function.values.iter().any(|ty| {
                matches!(ty, Ty::Dict(item) if item.reference_value())
            })
        });
        let string_field_support = functions.iter().enumerate().any(|(i, function)| plan.is_live(i)
                && (function.constructs_string_fields || function.values.iter()
                    .any(|ty| ty.optional_payload() == Some(&Ty::Str)) || function.blocks.iter().any(|block| {
                    matches!(block.end, Some(Term::Try {
                        operation: Fallible::StringFieldRead(..) | Fallible::StringFieldWrite(..), ..
                    }))
                })));
        let external_state_ref_lists = service.is_some() && plan.entry().memory.field_containers
            .contains(&Ty::List(ListElement::Str));
        llvm.reference_lists = llvm.reference_dicts || string_field_support || external_state_ref_lists
            || reference_list_layouts.iter().any(|layout| layout.needs_runtime());
        llvm.packed_dict_values = llvm.reference_dicts && plan.packed_dict_values();
        let targets = functions
            .iter()
            .enumerate()
            .map(|(index, function)| {
                if !plan.is_live(index) {
                    return None;
                }
                let name = CString::new(format!("pyr_fn_{index}_{}", function.name)).unwrap();
                let out = function.memory.result == ReturnAbi::CallerSlot;
                let abi_result = llvm.return_type(function);
                let result = if may_fail.get(index).copied().unwrap_or(entry_fallible) {
                    llvm.outcome(abi_result)
                } else {
                    abi_result
                };
                let mut params = function
                    .params
                    .iter()
                    .enumerate()
                    .map(|(index, ty)| {
                        if *ty == Ty::Str {
                            llvm.string_abi(
                                function.strings.params[index],
                                function.string_key_error || llvm.reference_lists,
                            )
                        } else {
                            llvm.value_type(ty)
                        }
                    })
                    .collect::<Vec<_>>();
                if out {
                    params.push(llvm.ptr());
                }
                if function.key_error_payload {
                    params.push(llvm.ptr());
                }
                if function.string_key_error {
                    params.push(llvm.ptr());
                }
                if function.explicit_error_message {
                    params.push(llvm.ptr());
                }
                let result = if suspending.contains(&index) {
                    params.extend([llvm.ptr(), llvm.ptr()]);
                    llvm.ptr()
                } else {
                    result
                };
                Some(llvm.define(&name, result, &mut params, true, false))
            })
            .collect::<Vec<_>>();
        let uses_input = functions.iter().enumerate().any(|(index, function)| {
            plan.is_live(index)
                && reachable(function).iter().any(|block| {
                    matches!(
                        function.blocks[block.0].end,
                        Some(Term::Try {
                            operation: Fallible::Input,
                            ..
                        })
                    )
                })
        });
        let input = uses_input.then(|| llvm.input());
        let heap = functions
            .iter()
            .enumerate()
            .any(|(index, function)| plan.is_live(index) && !function.memory.owner_slots.is_empty())
            .then(|| Heap {
                allocate: llvm.define(c"malloc", llvm.ptr(), &mut [llvm.int(64)], false, false),
                release: llvm.define(
                    c"free",
                    LLVMVoidTypeInContext(llvm.context),
                    &mut [llvm.ptr()],
                    false,
                    false,
                ),
                shared: None,
            });
        let heap = heap.map(|mut heap| {
            if functions.iter().enumerate().any(|(index, function)| {
                plan.is_live(index) && !function.memory.shared_slots.is_empty()
            }) {
                heap.shared = Some(llvm.shared_memory(heap.release));
            }
            heap
        });
        let record_field_releases = heap.and_then(|heap| {
            heap.shared.map(|(_, release)| llvm.record_field_releases(plan, heap.release, release))
        }).unwrap_or_default();
        let (mut bridge_roundtrip, mut bridge_fixture) = (None, None);
        if plan.runtime_services().contains(&RuntimeService::CompatBridgeV1) {
            for (function, target) in functions.iter().zip(&targets) {
                if target.is_none() {
                    continue;
                }
                for block in &function.blocks {
                    let Some(Term::Try { operation: Fallible::Bridge(_, mode), .. }) = &block.end else { continue };
                    if *mode == BridgeMode::Roundtrip {
                        bridge_roundtrip.get_or_insert_with(|| llvm.bridge(false));
                    } else {
                        bridge_fixture.get_or_insert_with(|| llvm.bridge(true));
                    }
                }
            }
        }
        let mut presence = Vec::with_capacity(functions.len());
        for function in &functions {
            presence.push(optional_presence::prove(function, &reachable(function), plan.records(), &presence));
        }
        for (id, function) in functions.iter().enumerate() {
            let Some(target) = targets[id] else {
                continue;
            };
            FunctionEmitter {
                llvm: &llvm,
                plan,
                record_field_releases: &record_field_releases,
                function,
                optional_presence: &presence[id],
                static_list_inputs: plan.static_list_inputs(id),
                reference_list_layouts: plan.reference_list_layouts(id),
                target,
                targets: &targets,
                can_fail: may_fail.get(id).copied().unwrap_or(entry_fallible),
                fallible_targets: &may_fail,
                suspending_targets: &suspending,
                suspends: suspending.contains(&id),
                coroutine: None,
                align_loops: optimized,
                blocks: vec![null_mut(); function.blocks.len()],
                values: vec![null_mut(); function.values.len()],
                caught_integer_keys: BTreeMap::new(),
                caught_string_keys: BTreeMap::new(),
                caught_messages: BTreeMap::new(),
                places: vec![],
                locals: vec![],
                call_slots: BTreeMap::new(),
                owners: BTreeMap::new(),
                heap,
                input,
                bridge_roundtrip,
                bridge_fixture,
                source,
                string_out: null_mut(),
                bytes_out: null_mut(),
                io_count_out: null_mut(),
                json_scalar_out: null_mut(),
                json_array_out: null_mut(),
                json_string_out: null_mut(),
                string_field_input: null_mut(),
                stack_concats: BTreeMap::new(),
                string_cursors: BTreeMap::new(),
                stack_lists: BTreeMap::new(),
                record_pop_lengths: BTreeMap::new(),
                static_list_read_slots: BTreeMap::new(),
                list_call_data: BTreeMap::new(),
                list_out_preallocated: null_mut(),
                list_result: null_mut(),
                ref_list_inputs: null_mut(),
                dict_result: null_mut(),
                fixed_dicts: BTreeMap::new(),
                dict_entries: BTreeMap::new(),
                dict_scan_rows: BTreeMap::new(),
                dict_read_slots: BTreeMap::new(),
                strdict_key: null_mut(),
                removed_record: null_mut(),
                strrefdict_value: null_mut(),
                dict_reinserted: BTreeMap::new(),
            }
            .generate()?;
        }
        if let Some(export) = &service {
            service_entry::emit(&llvm, export, &targets, &suspending, heap, &record_field_releases)?;
        }
        let string_support = llvm.reference_lists || [
            c"pyr_native_string_concat",
            c"pyr_native_string_direct_view",
            c"pyr_native_string_copy",
            c"pyr_native_string_copy_window",
            c"pyr_native_string_compare",
            c"pyr_native_string_codepoint",
            c"pyr_native_string_print",
            c"pyr_native_string_window",
            c"pyr_native_utf8_print",
            c"pyr_native_utf8_offset",
            c"pyr_native_string_concat_direct",
            c"pyr_native_string_concat_window",
            c"pyr_native_utf8_concat_window",
            c"pyr_native_prepare_error_message",
        ]
        .iter()
        .any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null());
        let string_errors = functions
            .iter()
            .enumerate()
            .any(|(id, f)| plan.is_live(id) && f.values.contains(&Ty::Str));
        let record_list_support = [c"pyr_native_record_list_drop", c"pyr_native_record_list_slice",
            c"pyr_native_record_list_slice_to", c"pyr_native_record_list_clear", c"pyr_native_compound_list_slice"]
            .iter().any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null());
        let list_support = llvm.reference_lists || record_list_support || [
            c"pyr_native_list_new",
            c"pyr_native_list_init",
            c"pyr_native_list_drop",
            c"pyr_native_list_drop_buffer",
            c"pyr_native_list_release",
            c"pyr_native_list_retain",
            c"pyr_native_list_reserve_one",
            c"pyr_native_list_slice",
            c"pyr_native_service_list_copy",
        ]
        .iter()
        .any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null());
        let list_errors = functions
            .iter()
            .enumerate()
            .any(|(id, f)| plan.is_live(id) && f.values.iter().any(|ty| matches!(ty, Ty::List(_))));
        let list_layout = list_errors.then(|| {
            let layout = llvm.list_layout();
            TypeLayout {
                size: LLVMABISizeOfType(llvm.data, layout),
                alignment: LLVMABIAlignmentOfType(llvm.data, layout),
                field_offsets: (0..3)
                    .map(|index| LLVMOffsetOfElement(llvm.data, layout, index))
                    .collect(),
            }
        });
        let dict_support = [
            c"pyr_native_dict_new",
            c"pyr_native_dict_fill",
            c"pyr_native_dict_find",
            c"pyr_native_dict_next",
            c"pyr_native_dict_set",
            c"pyr_native_dict_delete",
            c"pyr_native_dict_drop",
            c"pyr_native_dict_retain",
            c"pyr_native_dict_release",
        ]
        .iter()
        .any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null());
        let strdict_support = [c"pyr_native_strdict_new", c"pyr_native_strdict_retain",
            c"pyr_native_strdict_release", c"pyr_native_strdict_next", c"pyr_native_strdict_key"]
            .iter().any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null());
        let record_dict_support = functions.iter().enumerate().any(|(id, f)| plan.is_live(id)
            && f.values.iter().any(|ty| matches!(ty, Ty::Dict(crate::DictValue::IntRecord(_)))));
        let compound_record_dict_support = [c"pyr_native_record_dict_set_take",
            c"pyr_native_record_dict_replace_take", c"pyr_native_record_dict_delete_take"]
            .iter().any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null());
        let strrecord_dict_support = functions.iter().enumerate().any(|(id, f)| plan.is_live(id)
            && f.values.iter().any(|ty| matches!(ty, Ty::Dict(kind) if kind.string_key() && kind.pointer_value())));
        let dict_errors = functions
            .iter()
            .enumerate()
            .any(|(id, f)| plan.is_live(id) && f.values.iter().any(|ty| matches!(ty, Ty::Dict(_))));
        let binding_errors = functions.iter().enumerate().any(|(id, function)| {
            plan.is_live(id) && reachable(function).into_iter().any(|block| {
                matches!(function.blocks[block.0].end,
                    Some(Term::Try { operation: Fallible::Raise(Fault::CallBinding), .. }))
            })
        });
        let json_scalar_output_support = [c"pyr_native_json_write_record", c"pyr_native_json_write_layout",
            c"pyr_native_json_write_record_list", c"pyr_native_json_write_string",
            c"pyr_native_service_json_write_record", c"pyr_native_service_json_write_layout"]
            .iter().any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null());
        let mut explicit_faults: Vec<_> = functions.iter().enumerate().filter(|(id, _)| plan.is_live(*id))
            .flat_map(|(_, function)| reachable(function).into_iter().filter_map(|block| {
                match function.blocks[block.0].end {
                    Some(Term::Throw { fault, .. }) => Some(fault),
                    Some(Term::Try { operation: Fallible::BytesSlice(_, _, _, 0), .. }) =>
                        Some(Fault::Value),
                    Some(Term::Try { operation: Fallible::JsonScalarRecordArgs(..), .. }) =>
                        Some(Fault::Value),
                    Some(Term::Try { operation: Fallible::NativeIo(..), .. }) =>
                        Some(Fault::Value),
                    Some(Term::Try { operation: Fallible::BytesConcat(..) | Fallible::BytesFromArray(..) | Fallible::BytesBase64(..), .. }) =>
                        Some(Fault::Overflow),
                    _ => None,
                }
            })).collect();
        if json_scalar_output_support {
            explicit_faults.extend([Fault::Value, Fault::Overflow]);
        }
        let dict_layout = dict_errors.then(|| {
            let layout = llvm.dict_layout();
            TypeLayout {
                size: LLVMABISizeOfType(llvm.data, layout),
                alignment: LLVMABIAlignmentOfType(llvm.data, layout),
                field_offsets: (0..8)
                    .map(|index| LLVMOffsetOfElement(llvm.data, layout, index))
                    .collect(),
            }
        });
        if service.is_none() {
            llvm.main_function(
            targets.last().copied().flatten().unwrap(),
            entry_fallible,
            path,
            origins,
            string_errors,
            list_errors,
            dict_errors,
            binding_errors,
            &explicit_faults,
            plan.entry().key_error_payload,
            plan.entry().string_key_error,
            plan.entry().explicit_error_message,
            strdict_support,
            strrecord_dict_support,
            )?;
        }
        llvm.verify()
            .map_err(|error| format!("LLVM verification before optimization: {error}"))?;
        let original = message(LLVMPrintModuleToString(llvm.module));
        if !suspending.is_empty() {
            llvm.passes(c"coro-early,cgscc(coro-split),coro-cleanup")?;
        }
        if optimized {
            llvm.optimize()?;
            if plan.functions().iter().chain(std::iter::once(plan.entry()))
                .any(|function| !function.memory.record_list_modes.is_empty())
            {
                llvm.narrow_unsigned_remainders();
            }
        }
        if service.as_ref().is_some_and(|export| export.sanitize_address) {
            let name = c"sanitize_address";
            let kind = LLVMGetEnumAttributeKindForName(name.as_ptr(), name.to_bytes().len());
            if kind == 0 {
                return Err("LLVM AddressSanitizer attribute is unavailable".into());
            }
            let attribute = LLVMCreateEnumAttribute(llvm.context, kind, 0);
            let mut function = LLVMGetFirstFunction(llvm.module);
            while !function.is_null() {
                if LLVMIsDeclaration(function) == 0 {
                    LLVMAddAttributeAtIndex(function, u32::MAX, attribute);
                }
                function = LLVMGetNextFunction(function);
            }
            llvm.passes(c"asan")?;
        }
        llvm.verify()
            .map_err(|error| format!("LLVM verification after optimization: {error}"))?;
        let optimized_llvm = message(LLVMPrintModuleToString(llvm.module));
        llvm.emit_file(assembly, LLVMCodeGenFileType::LLVMAssemblyFile)?;
        llvm.emit_file(object, LLVMCodeGenFileType::LLVMObjectFile)?;
        Ok(Emitted {
            llvm: original,
            optimized_llvm,
            layouts,
            string_support,
            json_syntax_support: !LLVMGetNamedFunction(
                llvm.module, c"pyr_native_json_syntax_offset".as_ptr()).is_null()
                || !LLVMGetNamedFunction(llvm.module, c"pyr_native_json_bind_record".as_ptr()).is_null(),
            json_scalar_output_support,
            bytes_support: [c"pyr_native_bytes_concat", c"pyr_native_bytes_base64"]
                .iter().any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null()),
            startup_environment: [c"pyr_service_environment_text", c"pyr_service_environment_scalar"]
                .iter().any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null()),
            io_support: [c"pyr_native_io_read_file", c"pyr_native_io_write_new_file",
                         c"pyr_native_io_tcp_exchange", c"pyr_native_tcp_read_into", c"pyr_native_tcp_receive"]
                .iter().any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null()),
            io_reactor: [c"pyr_native_tcp_read_into", c"pyr_native_tcp_receive"]
                .iter().any(|name| !LLVMGetNamedFunction(llvm.module, name.as_ptr()).is_null()),
            io_task: !LLVMGetNamedFunction(llvm.module, c"pyr_native_tcp_receive".as_ptr()).is_null(),
            explicit_error_message: plan.entry().explicit_error_message,
            list_support,
            record_list_support,
            list_layout,
            dict_support,
            dict_layout,
            strdict_support,
            strrefdict_support: llvm.reference_dicts,
            record_dict_support,
            compound_record_dict_support,
            strrecord_dict_support,
            strrecord_dict_hash_memo: llvm.strrecord_dict_hash_memo.get(),
            packed_dict_values: llvm.packed_dict_values,
            ref_list_support: llvm.reference_lists,
            string_field_support,
            ref_list_element_stride: {
                let strides: BTreeSet<_> = reference_list_layouts.iter().map(|layout| layout.stride()).collect();
                (strides.len() == 1).then(|| *strides.first().unwrap() as u64)
            },
            ref_list_layouts: reference_list_layouts.iter().map(|layout| layout.name()).collect(),
        })
    }
}
pub mod external_receive;
pub mod service_entry;
