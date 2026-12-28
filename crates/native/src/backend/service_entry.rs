//! Emit the synchronous request ABI around a verified Native direct call.

use super::*;
use crate::mir::service::handoff::{ADAPTER, NativeEntry};

pub fn emit_object(
    entry: &NativeEntry<'_>,
    object: &Path,
    assembly: &Path,
    count_calls: bool,
) -> Result<Emitted, String> {
    emit_unit(
        entry.verified(),
        "",
        "service",
        &[],
        true,
        object,
        assembly,
        Some((entry, count_calls)),
    )
}

pub(super) unsafe fn emit(
    llvm: &Module,
    entry: &NativeEntry<'_>,
    targets: &[Option<Callee>],
    count_calls: bool,
) -> Result<(), String> {
    let functions = entry.verified().functions();
    let (id, adapter) = functions
        .iter()
        .enumerate()
        .find(|(_, function)| function.name == ADAPTER)
        .ok_or("verified service adapter is missing")?;
    let target = targets[id].ok_or("service adapter is not reachable")?;
    if adapter.key_error_payload
        || adapter.string_key_error
        || adapter.explicit_error_message
        || adapter.memory.result == ReturnAbi::CallerSlot
    {
        return Err("unsupported Native handoff error or return ABI".into());
    }
    let counter = if count_calls {
        let (id, _) = functions
            .iter()
            .enumerate()
            .find(|(_, function)| function.name == entry.endpoint)
            .ok_or("verified service endpoint is missing")?;
        let endpoint = targets[id].ok_or("service endpoint is not reachable")?;
        let counter = LLVMAddGlobal(llvm.module, llvm.int(64), c"service.calls".as_ptr());
        LLVMSetLinkage(counter, LLVMLinkage::LLVMInternalLinkage);
        LLVMSetThreadLocal(counter, 1);
        LLVMSetInitializer(counter, llvm.c_int(64, 0));
        let read = llvm.define(
            c"pyr_service_probe_calls",
            llvm.int(64),
            &mut [],
            false,
            false,
        );
        llvm.at(llvm.block(read, c"entry"));
        let calls = LLVMBuildLoad2(llvm.builder, llvm.int(64), counter, c"calls".as_ptr());
        LLVMBuildRet(llvm.builder, calls);
        let first = LLVMGetFirstInstruction(LLVMGetEntryBasicBlock(endpoint.function));
        LLVMPositionBuilderBefore(llvm.builder, first);
        let calls = LLVMBuildLoad2(llvm.builder, llvm.int(64), counter, c"calls".as_ptr());
        let next = LLVMBuildAdd(llvm.builder, calls, llvm.c_int(64, 1), c"called".as_ptr());
        LLVMBuildStore(llvm.builder, next, counter);
        Some(counter)
    } else {
        None
    };

    let wrapper = llvm.define(
        c"pyr_service_entry",
        llvm.int(32),
        &mut [llvm.ptr(), llvm.ptr()],
        false,
        false,
    );
    let start = llvm.block(wrapper, c"entry");
    let cleanup = llvm.block(wrapper, c"cleanup");
    llvm.at(cleanup);
    let status = LLVMBuildPhi(llvm.builder, llvm.int(32), c"status".as_ptr());
    llvm.at(start);
    let out = LLVMGetParam(wrapper.function, 0);
    let slots = LLVMGetParam(wrapper.function, 1);
    let out_type = llvm.aggregate(&mut [llvm.int(64), llvm.int(64)]);
    LLVMBuildStore(llvm.builder, LLVMConstNull(out_type), out);
    let before = counter.map(|counter| {
        LLVMBuildLoad2(
            llvm.builder,
            llvm.int(64),
            counter,
            c"calls.before".as_ptr(),
        )
    });

    let list_homes = adapter
        .params
        .iter()
        .map(|ty| {
            if matches!(ty, Ty::List(_)) {
                let home = LLVMBuildAlloca(llvm.builder, llvm.ptr(), c"list.owner".as_ptr());
                LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), home);
                Some(home)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();

    let slot_type = llvm.aggregate(&mut [llvm.int(64), llvm.int(64), llvm.ptr(), llvm.int(64)]);
    let mut params = Vec::with_capacity(adapter.params.len());
    for (index, ty) in adapter.params.iter().enumerate() {
        let mut position = llvm.c_int(64, index as i64);
        let pointer = LLVMBuildGEP2(
            llvm.builder,
            slot_type,
            slots,
            &mut position,
            1,
            c"arg.slot".as_ptr(),
        );
        let slot = LLVMBuildLoad2(llvm.builder, slot_type, pointer, c"arg".as_ptr());
        let number = llvm.extract(slot, 0);
        let length = llvm.extract(slot, 1);
        let data = llvm.extract(slot, 2);
        let base = ty.optional_payload().unwrap_or(ty);
        let value = match base {
            Ty::Int => number,
            Ty::Bool => llvm.icmp(Int::LLVMIntNE, number, llvm.c_int(64, 0)),
            Ty::Float => LLVMBuildBitCast(
                llvm.builder,
                number,
                llvm.value_type(base),
                c"arg.f64".as_ptr(),
            ),
            Ty::Str => llvm.pack(
                llvm.value_type(base),
                &[
                    data,
                    number,
                    llvm.c_int(64, Representation::Utf8.kind().unwrap()),
                    length,
                    LLVMConstNull(llvm.ptr()),
                ],
            ),
            Ty::List(element) if ty == base => {
                let home = list_homes[index].unwrap();
                let copy = llvm.define(
                    c"pyr_native_service_list_copy",
                    llvm.int(32),
                    &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64)],
                    false,
                    false,
                );
                let copied = llvm.call(
                    copy,
                    &mut [home, data, number, llvm.c_int(64, element.bytes())],
                );
                let mut block = LLVMGetInsertBlock(llvm.builder);
                let mut failure = copied;
                LLVMAddIncoming(status, &mut failure, &mut block, 1);
                let ready = llvm.block(wrapper, c"list.ready");
                let okay = llvm.icmp(Int::LLVMIntEQ, copied, llvm.c_int(32, 0));
                LLVMBuildCondBr(llvm.builder, okay, ready, cleanup);
                llvm.at(ready);
                LLVMBuildLoad2(llvm.builder, llvm.ptr(), home, c"list.value".as_ptr())
            }
            _ => return Err("unsupported input at verified Native handoff".into()),
        };
        let value = if ty.optional_payload().is_some() {
            let present = llvm.icmp(Int::LLVMIntNE, llvm.extract(slot, 3), llvm.c_int(64, 0));
            llvm.choose(
                present,
                llvm.pack_optional(ty, value),
                LLVMConstNull(llvm.value_type(ty)),
            )
        } else if *ty == Ty::Str {
            let repr = adapter.strings.params[index];
            if !matches!(repr, Representation::Carrier | Representation::Utf8) {
                return Err(
                    "verified string parameter requires a different input representation".into(),
                );
            }
            llvm.pack_string_abi(value, repr, llvm.reference_lists)
        } else {
            value
        };
        params.push(value);
    }

    let call = llvm.call(target, &mut params);
    let (exit, value) = if adapter.effects.may_fail {
        (llvm.extract(call, 1), llvm.extract(call, 0))
    } else {
        (llvm.c_int(32, 0), call)
    };
    let bits = match adapter.result {
        Ty::Int => value,
        Ty::Float => LLVMBuildBitCast(llvm.builder, value, llvm.int(64), c"return.bits".as_ptr()),
        Ty::Bool => LLVMBuildZExt(llvm.builder, value, llvm.int(64), c"return.bool".as_ptr()),
        Ty::None => llvm.c_int(64, 0),
        _ => return Err("unsupported scalar return at Native handoff".into()),
    };
    let success = llvm.icmp(Int::LLVMIntEQ, exit, llvm.c_int(32, 0));
    let value = llvm.choose(success, bits, llvm.c_int(64, 0));
    let output = LLVMBuildStructGEP2(llvm.builder, out_type, out, 0, c"return.slot".as_ptr());
    LLVMBuildStore(llvm.builder, value, output);
    let mut block = LLVMGetInsertBlock(llvm.builder);
    let mut exit = exit;
    LLVMAddIncoming(status, &mut exit, &mut block, 1);
    llvm.go(cleanup);

    llvm.at(cleanup);
    if list_homes.iter().any(Option::is_some) {
        let release = llvm.define(
            c"pyr_native_list_release",
            LLVMVoidTypeInContext(llvm.context),
            &mut [llvm.ptr()],
            false,
            false,
        );
        for home in list_homes.into_iter().flatten().rev() {
            let owner = LLVMBuildLoad2(llvm.builder, llvm.ptr(), home, c"list.cleanup".as_ptr());
            llvm.call(release, &mut [owner]);
        }
    }
    if let Some((counter, before)) = counter.zip(before) {
        let calls = LLVMBuildLoad2(llvm.builder, llvm.int(64), counter, c"calls".as_ptr());
        let entered = LLVMBuildSub(llvm.builder, calls, before, c"entered".as_ptr());
        let output = LLVMBuildStructGEP2(llvm.builder, out_type, out, 1, c"entered.slot".as_ptr());
        LLVMBuildStore(llvm.builder, entered, output);
    }
    LLVMBuildRet(llvm.builder, status);
    Ok(())
}
