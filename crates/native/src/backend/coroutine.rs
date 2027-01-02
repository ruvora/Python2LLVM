//! Emit LLVM's switched-resume frames for verified Native service checkpoints.

use super::*;
use crate::hir::{PostgresOperation, ServiceOperation};
use crate::mir::service::handoff::{COROUTINE_CANCEL_OFFSET, COROUTINE_OPERATION_OFFSET, SqlArgumentKind};

pub(super) struct Coroutine {
    function: Callee,
    handle: LLVMValueRef,
    start: LLVMBasicBlockRef,
    result: LLVMValueRef,
    control: LLVMValueRef,
    cancel: LLVMValueRef,
    parked: LLVMBasicBlockRef,
    final_suspend: LLVMBasicBlockRef,
    unexpected_destroy: LLVMBasicBlockRef,
}

impl Module {
    unsafe fn coroutine_intrinsic(&self, name: &CStr, overload: &mut [LLVMTypeRef], arguments: &mut [LLVMValueRef]) -> LLVMValueRef {
        let id = LLVMLookupIntrinsicID(name.as_ptr().cast(), name.to_bytes().len());
        assert_ne!(id, 0, "LLVM coroutine intrinsic");
        let function = LLVMGetIntrinsicDeclaration(self.module, id, overload.as_mut_ptr(), overload.len());
        self.call(Callee { function, signature: LLVMGlobalGetValueType(function) }, arguments)
    }

    pub(super) unsafe fn coroutine_done(&self, handle: LLVMValueRef) -> LLVMValueRef {
        self.coroutine_intrinsic(c"llvm.coro.done", &mut [], &mut [handle])
    }

    pub(super) unsafe fn coroutine_resume(&self, handle: LLVMValueRef) {
        self.coroutine_intrinsic(c"llvm.coro.resume", &mut [], &mut [handle]);
    }

    pub(super) unsafe fn coroutine_destroy(&self, handle: LLVMValueRef) {
        self.coroutine_intrinsic(c"llvm.coro.destroy", &mut [], &mut [handle]);
    }

    unsafe fn token_none(&self) -> LLVMValueRef {
        LLVMConstNull(LLVMTokenTypeInContext(self.context))
    }
}

impl Coroutine {
    pub(super) unsafe fn begin(
        llvm: &Module, function: Callee, result: LLVMValueRef, control: LLVMValueRef,
        allocation_error: LLVMValueRef,
    ) -> Self {
        let name = c"presplitcoroutine";
        let attribute = LLVMGetEnumAttributeKindForName(name.as_ptr(), name.to_bytes().len());
        assert_ne!(attribute, 0);
        LLVMAddAttributeAtIndex(function.function, u32::MAX,
            LLVMCreateEnumAttribute(llvm.context, attribute, 0));
        let null = LLVMConstNull(llvm.ptr());
        let id = llvm.coroutine_intrinsic(c"llvm.coro.id", &mut [], &mut [llvm.c_int(32, 0), null, null, null]);
        let size = llvm.coroutine_intrinsic(c"llvm.coro.size", &mut [llvm.int(64)], &mut []);
        let malloc = llvm.define(c"malloc", llvm.ptr(), &mut [llvm.int(64)], false, false);
        let memory = llvm.call(malloc, &mut [size]);
        let out_of_memory = llvm.block(function, c"coro.oom");
        let ready = llvm.block(function, c"coro.start");
        let parked = llvm.block(function, c"coro.park");
        let final_suspend = llvm.block(function, c"coro.final");
        let release = llvm.block(function, c"coro.release");
        let unexpected_destroy = llvm.block(function, c"coro.invalid");
        llvm.branch(llvm.icmp(Int::LLVMIntEQ, memory, null), out_of_memory, ready);
        llvm.at(out_of_memory);
        LLVMBuildStore(llvm.builder, allocation_error, result);
        LLVMBuildRet(llvm.builder, null);

        llvm.at(ready);
        let handle = llvm.coroutine_intrinsic(c"llvm.coro.begin", &mut [], &mut [id, memory]);
        llvm.at(parked);
        llvm.coroutine_intrinsic(c"llvm.coro.end", &mut [], &mut [handle, llvm.c_int(1, 0), llvm.token_none()]);
        LLVMBuildRet(llvm.builder, handle);
        llvm.at(release);
        let raw = llvm.coroutine_intrinsic(c"llvm.coro.free", &mut [], &mut [id, handle]);
        let free = llvm.define(c"free", LLVMVoidTypeInContext(llvm.context), &mut [llvm.ptr()], false, false);
        llvm.call(free, &mut [raw]);
        llvm.go(parked);
        llvm.at(unexpected_destroy);
        llvm.coroutine_intrinsic(c"llvm.trap", &mut [], &mut []);
        LLVMBuildUnreachable(llvm.builder);
        llvm.at(final_suspend);
        let token = llvm.coroutine_intrinsic(c"llvm.coro.save", &mut [], &mut [handle]);
        let state = llvm.coroutine_intrinsic(c"llvm.coro.suspend", &mut [], &mut [token, llvm.c_int(1, 1)]);
        let switch = LLVMBuildSwitch(llvm.builder, state, parked, 2);
        LLVMAddCase(switch, llvm.c_int(8, 0), unexpected_destroy);
        LLVMAddCase(switch, llvm.c_int(8, 1), release);
        llvm.at(ready);
        let cancel = llvm.byte_offset(control, COROUTINE_CANCEL_OFFSET);
        Self { function, handle, start: ready, result, control, cancel, parked, final_suspend, unexpected_destroy }
    }

    pub(super) unsafe fn finish(&self, llvm: &Module, value: LLVMValueRef) {
        LLVMBuildStore(llvm.builder, value, self.result);
        llvm.go(self.final_suspend);
    }

    unsafe fn suspend(&self, llvm: &Module, resumed: LLVMBasicBlockRef) {
        let token = llvm.coroutine_intrinsic(c"llvm.coro.save", &mut [], &mut [self.handle]);
        let state = llvm.coroutine_intrinsic(c"llvm.coro.suspend", &mut [], &mut [token, llvm.c_int(1, 0)]);
        let switch = LLVMBuildSwitch(llvm.builder, state, self.parked, 2);
        LLVMAddCase(switch, llvm.c_int(8, 0), resumed);
        LLVMAddCase(switch, llvm.c_int(8, 1), self.unexpected_destroy);
    }

    pub(super) unsafe fn checkpoint(&self, llvm: &Module) -> LLVMValueRef {
        let park = llvm.block(self.function, c"checkpoint");
        let resumed = llvm.block(self.function, c"checkpoint.resume");
        let cancelled = LLVMBuildLoad2(llvm.builder, llvm.int(8), self.cancel, c"cancel".as_ptr());
        llvm.branch(llvm.icmp(Int::LLVMIntNE, cancelled, llvm.c_int(8, 0)), resumed, park);
        llvm.at(park);
        self.suspend(llvm, resumed);
        llvm.at(resumed);
        let cancelled = LLVMBuildLoad2(llvm.builder, llvm.int(8), self.cancel, c"cancel".as_ptr());
        llvm.choose(llvm.icmp(Int::LLVMIntNE, cancelled, llvm.c_int(8, 0)),
            llvm.status(Fault::ServiceCancelled), llvm.c_int(32, 0))
    }

    pub(super) unsafe fn await_operation(
        &self, llvm: &Module, operation: ServiceOperation, args: &[(LLVMValueRef, &Ty)],
    ) -> (LLVMValueRef, LLVMValueRef) {
        let result_ty = operation.result();
        let result_type = llvm.value_type(&result_ty);
        let cancelled = llvm.block(self.function, c"io.cancelled");
        let park = llvm.block(self.function, c"io.start");
        let resume = llvm.block(self.function, c"io.resume");
        let done = llvm.block(self.function, c"io.done");
        let cancel = LLVMBuildLoad2(llvm.builder, llvm.int(8), self.cancel, c"cancel".as_ptr());
        llvm.branch(llvm.icmp(Int::LLVMIntNE, cancel, llvm.c_int(8, 0)), cancelled, park);

        let bytes = llvm.value_type(&Ty::Bytes);
        let sql_argument = llvm.aggregate(&mut [
            llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64), llvm.ptr(), llvm.int(64), llvm.int(64),
        ]);
        let mailbox_type = llvm.aggregate(&mut [
            llvm.int(32), llvm.int(32), LLVMArrayType2(llvm.int(64), 3),
            LLVMArrayType2(llvm.aggregate(&mut [llvm.ptr(), llvm.int(64)]), 2), bytes,
            LLVMArrayType2(sql_argument, PostgresOperation::MAX_ARGUMENTS as u64),
        ]);
        llvm.at(park);
        let mailbox = llvm.byte_offset(self.control, COROUTINE_OPERATION_OFFSET);
        let field = |index| LLVMBuildStructGEP2(llvm.builder, mailbox_type, mailbox, index, c"io.field".as_ptr());
        let scalar = |base, index: usize| llvm.byte_offset(base, (index * 8) as i64);
        let bits = |value: LLVMValueRef| LLVMBuildBitCast(llvm.builder, value, llvm.int(64), c"io.seconds".as_ptr());
        let scalars = field(2);
        let inputs = field(3);
        match operation {
            ServiceOperation::Timer => {
                LLVMBuildStore(llvm.builder, bits(args[0].0), scalar(scalars, 0));
                LLVMBuildStore(llvm.builder, bits(args[1].0), scalar(scalars, 1));
            }
            ServiceOperation::TcpExchange => {
                LLVMBuildStore(llvm.builder, args[1].0, scalar(scalars, 0));
                LLVMBuildStore(llvm.builder, args[3].0, scalar(scalars, 1));
                LLVMBuildStore(llvm.builder, bits(args[4].0), scalar(scalars, 2));
                for (index, value) in [args[0].0, args[2].0].into_iter().enumerate() {
                    LLVMBuildStore(llvm.builder, llvm.extract(value, 0), scalar(inputs, 2 * index));
                    LLVMBuildStore(llvm.builder, llvm.extract(value, 1), scalar(inputs, 2 * index + 1));
                }
            }
            ServiceOperation::Postgres(_) | ServiceOperation::Http(_) => {
                let arguments = field(5);
                for (index, &(value, ty)) in args.iter().enumerate() {
                    let mut offset = llvm.c_int(64, index as i64);
                    let argument = LLVMBuildGEP2(llvm.builder, sql_argument, arguments, &mut offset, 1, c"sql.argument".as_ptr());
                    Self::write_sql_argument(llvm, sql_argument, argument, value, ty);
                }
                LLVMBuildStore(llvm.builder, llvm.c_int(64, args.len() as i64), scalar(scalars, 0));
            }
        }
        LLVMBuildStore(llvm.builder, llvm.c_int(32, i64::from(operation.tag())), field(0));
        self.suspend(llvm, resume);

        llvm.at(resume);
        let status = LLVMBuildLoad2(llvm.builder, llvm.int(32), field(1), c"io.status".as_ptr());
        let cancelled_on_resume = LLVMBuildLoad2(llvm.builder, llvm.int(8), self.cancel, c"cancel".as_ptr());
        let status = llvm.choose(llvm.icmp(Int::LLVMIntNE, cancelled_on_resume, llvm.c_int(8, 0)),
            llvm.status(Fault::ServiceCancelled), status);
        let zero = LLVMConstNull(result_type);
        let output_bits = || LLVMBuildLoad2(llvm.builder, llvm.int(64), scalar(field(2), 0), c"io.bits".as_ptr());
        let payload = result_ty.optional_payload().unwrap_or(&result_ty);
        let result = match *payload {
            Ty::Int => output_bits(),
            Ty::Bool => llvm.icmp(Int::LLVMIntNE, output_bits(), llvm.c_int(64, 0)),
            Ty::Str | Ty::Bytes => {
                let value = LLVMBuildLoad2(llvm.builder, bytes, field(4), c"io.result".as_ptr());
                LLVMBuildStore(llvm.builder, LLVMConstNull(bytes), field(4));
                if *payload == Ty::Str {
                    let [data, length, owner] = [llvm.extract(value, 0), llvm.extract(value, 1), llvm.extract(value, 2)];
                    llvm.pack(llvm.value_type(payload), &[data, output_bits(), llvm.c_int(64, 16), length, owner])
                } else {
                    value
                }
            }
            _ => zero,
        };
        let result = if result_ty.optional_payload().is_some() {
            let presence = LLVMBuildLoad2(llvm.builder, llvm.int(64), scalar(field(2), 1), c"io.present".as_ptr());
            llvm.choose(llvm.icmp(Int::LLVMIntNE, presence, llvm.c_int(64, 0)),
                llvm.pack_optional(&result_ty, result), zero)
        } else {
            result
        };
        llvm.go(done);
        llvm.at(cancelled);
        llvm.go(done);
        llvm.at(done);
        (
            llvm.phi(result_type, vec![result, zero], vec![resume, cancelled]),
            llvm.phi(llvm.int(32), vec![status, llvm.status(Fault::ServiceCancelled)], vec![resume, cancelled]),
        )
    }

    unsafe fn write_sql_argument(
        llvm: &Module, layout: LLVMTypeRef, slot: LLVMValueRef, value: LLVMValueRef, ty: &Ty,
    ) {
        let field = |index| LLVMBuildStructGEP2(llvm.builder, layout, slot, index, c"sql.field".as_ptr());
        let original = value;
        let (value, base) = if let Some(payload) = ty.optional_payload() {
            (llvm.optional_data(ty, value), payload)
        } else {
            (value, ty)
        };
        let kind = match *base {
            Ty::Int => {
                LLVMBuildStore(llvm.builder, value, field(6));
                SqlArgumentKind::Int
            }
            Ty::Bool => {
                LLVMBuildStore(llvm.builder, LLVMBuildZExt(llvm.builder, value, llvm.int(64), c"sql.bool".as_ptr()), field(6));
                SqlArgumentKind::Bool
            }
            Ty::Float => {
                LLVMBuildStore(llvm.builder, LLVMBuildBitCast(llvm.builder, value, llvm.int(64), c"sql.timeout".as_ptr()), field(6));
                SqlArgumentKind::Float
            }
            Ty::Str => {
                let [data, length, kind, auxiliary] = llvm.string_fields(value);
                let direct = llvm.define(c"pyr_native_string_direct_view", LLVMVoidTypeInContext(llvm.context),
                    &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64), llvm.int(64)], false, false);
                llvm.call(direct, &mut [slot, data, length, kind, auxiliary]);
                SqlArgumentKind::Text
            }
            Ty::Bytes => {
                LLVMBuildStore(llvm.builder, llvm.extract(value, 0), field(0));
                LLVMBuildStore(llvm.builder, llvm.extract(value, 1), field(1));
                SqlArgumentKind::Bytes
            }
            Ty::None => SqlArgumentKind::Null,
            _ => unreachable!("verified PostgreSQL argument"),
        };
        let tag = llvm.c_int(64, kind as i64);
        let tag = if ty.optional_payload().is_some() {
            llvm.choose(llvm.optional_present(ty, original), tag, llvm.c_int(64, SqlArgumentKind::Null as i64))
        } else {
            tag
        };
        LLVMBuildStore(llvm.builder, tag, field(5));
    }

    pub(super) unsafe fn await_call(
        &self, llvm: &Module, callee: Callee, mut args: Vec<LLVMValueRef>, result_type: LLVMTypeRef,
    ) -> LLVMValueRef {
        // One durable result slot for each static call site, reused by loop iterations.
        let callsite = LLVMGetInsertBlock(llvm.builder);
        LLVMPositionBuilderBefore(llvm.builder, LLVMGetFirstInstruction(self.start));
        let result = LLVMBuildAlloca(llvm.builder, result_type, c"child.result".as_ptr());
        llvm.at(callsite);
        args.extend([result, self.control]);
        let child = llvm.call(callee, &mut args);
        let check = llvm.block(self.function, c"child.check");
        let park = llvm.block(self.function, c"child.wait");
        let resume = llvm.block(self.function, c"child.resume");
        let release = llvm.block(self.function, c"child.release");
        let ready = llvm.block(self.function, c"child.ready");
        llvm.branch(llvm.icmp(Int::LLVMIntEQ, child, LLVMConstNull(llvm.ptr())), ready, check);
        llvm.at(check);
        llvm.branch(llvm.coroutine_done(child), release, park);
        llvm.at(park);
        self.suspend(llvm, resume);
        llvm.at(resume);
        llvm.coroutine_resume(child);
        llvm.go(check);
        llvm.at(release);
        llvm.coroutine_destroy(child);
        llvm.go(ready);
        llvm.at(ready);
        LLVMBuildLoad2(llvm.builder, result_type, result, c"child.outcome".as_ptr())
    }
}

/// The public route callback multiplexes start and resume through an extended
/// output slot. The host passes a pointer to the whole CoroutineSlot allocation
/// at the same address on every call. A pending result holds that pointer until
/// the continuation finishes or unwinds on cancellation.
pub(super) unsafe fn emit_service_driver(llvm: &Module, frame: Callee, export: &CStr, output: LLVMTypeRef) {
    let wrapper = llvm.define(export, llvm.int(32), &mut [llvm.ptr(); 5], false, false);
    let entry = llvm.block(wrapper, c"entry");
    let begin = llvm.block(wrapper, c"begin");
    let start = llvm.block(wrapper, c"start");
    let resume = llvm.block(wrapper, c"resume");
    let check = llvm.block(wrapper, c"check");
    let release = llvm.block(wrapper, c"release");
    let pending = llvm.block(wrapper, c"pending");
    let complete = llvm.block(wrapper, c"complete");
    let invalid = llvm.block(wrapper, c"invalid");
    llvm.at(entry);
    let control = LLVMGetParam(wrapper.function, 0);
    let slots = LLVMGetParam(wrapper.function, 1);
    let layout = llvm.aggregate(&mut [output, llvm.ptr(), llvm.int(32), llvm.int(8)]);
    let field = |index| LLVMBuildStructGEP2(llvm.builder, layout, control, index, c"control".as_ptr());
    let home = field(1);
    let status = field(2);
    let current = LLVMBuildLoad2(llvm.builder, llvm.ptr(), home, c"current".as_ptr());
    let null = LLVMConstNull(llvm.ptr());
    let is_null = |value| llvm.icmp(Int::LLVMIntEQ, value, null);
    llvm.branch(is_null(current), begin, resume);

    llvm.at(begin);
    llvm.branch(is_null(slots), invalid, start);
    llvm.at(invalid);
    LLVMBuildRet(llvm.builder, llvm.c_int(32, -2));

    llvm.at(start);
    let mut args = (0..5).map(|index| LLVMGetParam(wrapper.function, index)).collect::<Vec<_>>();
    args.extend([status, control]);
    let handle = llvm.call(frame, &mut args);
    LLVMBuildStore(llvm.builder, handle, home);
    llvm.branch(is_null(handle), complete, check);

    llvm.at(resume);
    llvm.coroutine_resume(current);
    llvm.go(check);

    llvm.at(check);
    let active = llvm.phi(llvm.ptr(), vec![handle, current], vec![start, resume]);
    llvm.branch(llvm.coroutine_done(active), release, pending);

    llvm.at(pending);
    LLVMBuildRet(llvm.builder, llvm.c_int(32, -1));

    llvm.at(release);
    llvm.coroutine_destroy(active);
    LLVMBuildStore(llvm.builder, null, home);
    llvm.go(complete);

    llvm.at(complete);
    let result = LLVMBuildLoad2(llvm.builder, llvm.int(32), status, c"status".as_ptr());
    LLVMBuildRet(llvm.builder, result);
}
