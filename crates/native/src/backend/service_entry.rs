//! Emit the synchronous request ABI around a verified Native direct call.

use super::*;
use crate::mir::service::handoff::{ADAPTER, NativeEntry};
use crate::mir::service::state::{APP_FACTORY, MODULE_FACTORY};

/// External symbol names for one emitted route object. The installation
/// linker can combine many objects without changing the verified plan.
pub struct RouteSymbols {
    pub entry: CString,
    pub drop_body: CString,
    pub count_calls: CString,
    pub module_new: CString,
    pub module_drop: CString,
    pub application_new: CString,
    pub application_drop: CString,
}

impl RouteSymbols {
    pub fn new(route: Option<usize>) -> Self {
        let suffix = route.map_or(String::new(), |index| format!("_{index}"));
        let symbol = |name| CString::new(format!("pyr_service_{name}{suffix}")).unwrap();
        Self {
            entry: symbol("entry"),
            drop_body: symbol("body_drop"),
            count_calls: symbol("probe_calls"),
            module_new: symbol("module_new"),
            module_drop: symbol("module_drop"),
            application_new: symbol("application_new"),
            application_drop: symbol("application_drop"),
        }
    }
}

pub(super) struct Export<'a, 'plan> {
    entry: &'a NativeEntry<'plan>,
    symbols: &'a RouteSymbols,
    count_calls: bool,
}

pub fn emit_object(
    entry: &NativeEntry<'_>,
    object: &Path,
    assembly: &Path,
    count_calls: bool,
) -> Result<Emitted, String> {
    emit_route(
        entry,
        &RouteSymbols::new(None),
        object,
        assembly,
        true,
        count_calls,
    )
}

pub fn emit_route(
    entry: &NativeEntry<'_>,
    symbols: &RouteSymbols,
    object: &Path,
    assembly: &Path,
    optimized: bool,
    count_calls: bool,
) -> Result<Emitted, String> {
    emit_unit(
        entry.verified(),
        "",
        "service",
        &[],
        optimized,
        object,
        assembly,
        Some(Export {
            entry,
            symbols,
            count_calls,
        }),
    )
}

pub(super) unsafe fn emit(
    llvm: &Module,
    export: &Export<'_, '_>,
    targets: &[Option<Callee>],
    heap: Option<Heap>,
    releases: &BTreeMap<usize, Callee>,
) -> Result<(), String> {
    let Export {
        entry,
        symbols,
        count_calls,
    } = export;
    let functions = entry.verified().functions();
    let (id, adapter) = functions
        .iter()
        .enumerate()
        .find(|(_, function)| function.name == ADAPTER)
        .ok_or("verified service adapter is missing")?;
    let target = targets[id].ok_or("service adapter is not reachable")?;
    if let Some(class) = entry.state.module {
        factory(
            llvm,
            entry,
            targets,
            heap,
            releases,
            class,
            MODULE_FACTORY,
            &symbols.module_new,
            &symbols.module_drop,
        )?;
    }
    if let Some(class) = entry.state.application {
        factory(
            llvm,
            entry,
            targets,
            heap,
            releases,
            class,
            APP_FACTORY,
            &symbols.application_new,
            &symbols.application_drop,
        )?;
    }
    if adapter.explicit_error_message || adapter.memory.result == ReturnAbi::CallerSlot {
        return Err("unsupported Native handoff error or return ABI".into());
    }
    let counter = if *count_calls {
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
        let read = llvm.define(&symbols.count_calls, llvm.int(64), &mut [], false, false);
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
        &symbols.entry,
        llvm.int(32),
        &mut [llvm.ptr(), llvm.ptr(), llvm.ptr(), llvm.ptr()],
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
    let body_type = llvm.value_type(&Ty::Bytes);
    let out_type = llvm.aggregate(&mut [llvm.int(64), llvm.int(64), llvm.int(64), body_type]);
    LLVMBuildStore(llvm.builder, LLVMConstNull(out_type), out);
    let before = counter.map(|counter| {
        LLVMBuildLoad2(
            llvm.builder,
            llvm.int(64),
            counter,
            c"calls.before".as_ptr(),
        )
    });

    let state_classes = [entry.state.module, entry.state.application];
    let state_count = state_classes.iter().flatten().count();
    let scalar_count = adapter
        .params
        .len()
        .checked_sub(state_count)
        .ok_or("missing state parameters")?;
    let params_without_state = &adapter.params[..scalar_count];
    let list_homes = params_without_state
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
    for (index, ty) in params_without_state.iter().enumerate() {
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
                let (name, layout) = if *element == ListElement::Str {
                    let selected = entry.verified().reference_list_layouts(id).locals[index];
                    if selected != RefListLayout::Wide || !llvm.reference_lists {
                        return Err(
                            "verified external string list does not have the Wide ABI".into()
                        );
                    }
                    (c"pyr_native_ref_list_new", 1)
                } else {
                    (c"pyr_native_service_list_copy", element.bytes())
                };
                let copy = llvm.define(
                    name,
                    llvm.int(32),
                    &mut [llvm.ptr(), llvm.ptr(), llvm.int(64), llvm.int(64)],
                    false,
                    false,
                );
                let copied = llvm.call(copy, &mut [home, data, number, llvm.c_int(64, layout)]);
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
            llvm.pack_string_abi(
                value,
                repr,
                adapter.string_key_error || llvm.reference_lists,
            )
        } else {
            value
        };
        params.push(value);
    }

    let expected = state_classes.into_iter().flatten().map(Ty::Record);
    if !expected.eq(adapter.params[scalar_count..].iter().cloned()) {
        return Err("incompatible verified state parameters".into());
    }
    for (index, class) in state_classes.into_iter().enumerate() {
        if class.is_some() {
            params.push(LLVMGetParam(wrapper.function, (2 + index) as u32));
        }
    }
    if adapter.key_error_payload {
        let key = LLVMBuildAlloca(llvm.builder, llvm.int(64), c"error.key".as_ptr());
        params.push(key);
    }
    let string_key = adapter.string_key_error.then(|| {
        let ty = llvm.value_type(&Ty::Str);
        let key = LLVMBuildAlloca(llvm.builder, ty, c"error.string_key".as_ptr());
        LLVMBuildStore(llvm.builder, LLVMConstNull(ty), key);
        params.push(key);
        key
    });
    let call = llvm.call(target, &mut params);
    let (exit, value) = if adapter.effects.may_fail {
        let site = LLVMBuildZExt(
            llvm.builder,
            llvm.extract(call, 2),
            llvm.int(64),
            c"exception.site".as_ptr(),
        );
        let output =
            LLVMBuildStructGEP2(llvm.builder, out_type, out, 2, c"exception.slot".as_ptr());
        LLVMBuildStore(llvm.builder, site, output);
        (llvm.extract(call, 1), llvm.extract(call, 0))
    } else {
        (llvm.c_int(32, 0), call)
    };
    if let Some(slot) = string_key {
        let key = llvm.load(&Ty::Str, slot);
        let owner = llvm.extract(key, strings::STRING_OWNER);
        let failed = llvm.icmp(Int::LLVMIntEQ, exit, llvm.status(Fault::StringKey));
        let owner = llvm.choose(failed, owner, LLVMConstNull(llvm.ptr()));
        if llvm.reference_lists {
            let claimed = llvm.icmp(Int::LLVMIntSLT, llvm.extract(key, 2), llvm.c_int(64, 0));
            let owner = llvm.choose(claimed, owner, LLVMConstNull(llvm.ptr()));
            llvm.list_ownership(c"pyr_native_ref_owner_drop", owner);
        } else {
            llvm.list_ownership(c"free", owner);
        }
    }
    let success = llvm.icmp(Int::LLVMIntEQ, exit, llvm.c_int(32, 0));
    if adapter.result == Ty::Bytes {
        if !adapter.memory.string_result.owns() {
            return Err("Native response bytes must have an independent owner".into());
        }
        let output = LLVMBuildStructGEP2(llvm.builder, out_type, out, 3, c"body.slot".as_ptr());
        let body = llvm.choose(success, value, LLVMConstNull(body_type));
        LLVMBuildStore(llvm.builder, body, output);
    } else {
        let bits = match adapter.result {
            Ty::Int => value,
            Ty::Float => {
                LLVMBuildBitCast(llvm.builder, value, llvm.int(64), c"return.bits".as_ptr())
            }
            Ty::Bool => LLVMBuildZExt(llvm.builder, value, llvm.int(64), c"return.bool".as_ptr()),
            Ty::None => llvm.c_int(64, 0),
            _ => return Err("unsupported response layout at Native handoff".into()),
        };
        let value = llvm.choose(success, bits, llvm.c_int(64, 0));
        let output = LLVMBuildStructGEP2(llvm.builder, out_type, out, 0, c"return.slot".as_ptr());
        LLVMBuildStore(llvm.builder, value, output);
    }
    let mut block = LLVMGetInsertBlock(llvm.builder);
    let mut exit = exit;
    LLVMAddIncoming(status, &mut exit, &mut block, 1);
    llvm.go(cleanup);

    llvm.at(cleanup);
    for (home, ty) in list_homes.into_iter().zip(params_without_state).rev() {
        let Some(home) = home else { continue };
        let release = llvm.define(
            if *ty == Ty::List(ListElement::Str) {
                c"pyr_native_ref_list_release"
            } else {
                c"pyr_native_list_release"
            },
            LLVMVoidTypeInContext(llvm.context),
            &mut [llvm.ptr()],
            false,
            false,
        );
        let owner = LLVMBuildLoad2(llvm.builder, llvm.ptr(), home, c"list.cleanup".as_ptr());
        llvm.call(release, &mut [owner]);
    }
    if let Some((counter, before)) = counter.zip(before) {
        let calls = LLVMBuildLoad2(llvm.builder, llvm.int(64), counter, c"calls".as_ptr());
        let entered = LLVMBuildSub(llvm.builder, calls, before, c"entered".as_ptr());
        let output = LLVMBuildStructGEP2(llvm.builder, out_type, out, 1, c"entered.slot".as_ptr());
        LLVMBuildStore(llvm.builder, entered, output);
    }
    LLVMBuildRet(llvm.builder, status);
    if adapter.result == Ty::Bytes {
        let drop_body = llvm.define(
            &symbols.drop_body,
            LLVMVoidTypeInContext(llvm.context),
            &mut [llvm.ptr()],
            false,
            false,
        );
        llvm.at(llvm.block(drop_body, c"entry"));
        let out = LLVMGetParam(drop_body.function, 0);
        let slot = LLVMBuildStructGEP2(llvm.builder, out_type, out, 3, c"body.slot".as_ptr());
        let owner = llvm.extract(
            LLVMBuildLoad2(llvm.builder, body_type, slot, c"body".as_ptr()),
            bytes::BYTES_OWNER,
        );
        LLVMBuildStore(llvm.builder, LLVMConstNull(body_type), slot);
        llvm.list_ownership(c"free", owner);
        LLVMBuildRetVoid(llvm.builder);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
unsafe fn factory(
    llvm: &Module,
    entry: &NativeEntry<'_>,
    targets: &[Option<Callee>],
    heap: Option<Heap>,
    releases: &BTreeMap<usize, Callee>,
    class: usize,
    name: &str,
    exported_new: &CStr,
    exported_drop: &CStr,
) -> Result<(), String> {
    let (id, factory) = entry
        .verified()
        .functions()
        .iter()
        .enumerate()
        .find(|(_, function)| function.name == name)
        .ok_or("verified state factory is missing")?;
    let callee = targets[id].ok_or("state factory is not reachable")?;
    if factory.result != Ty::Record(class)
        || factory.params.len() > 1
        || factory.string_key_error
        || factory.key_error_payload
        || factory.explicit_error_message
    {
        return Err("unsupported verified state factory ABI".into());
    }
    let heap = heap.ok_or("state factory heap is missing")?;
    let release = match factory.memory.result {
        ReturnAbi::SharedHeap => releases
            .get(&class)
            .copied()
            .or_else(|| heap.shared.map(|(_, release)| release))
            .ok_or("missing shared state release")?,
        ReturnAbi::OwnedHeap => heap.release,
        _ => return Err("state factory must return an independently owned record".into()),
    };
    let new = llvm.define(
        exported_new,
        llvm.int(32),
        &mut [llvm.ptr(), llvm.ptr()],
        false,
        false,
    );
    llvm.at(llvm.block(new, c"entry"));
    let out = LLVMGetParam(new.function, 0);
    let mut inputs = Vec::new();
    if !factory.params.is_empty() {
        inputs.push(LLVMGetParam(new.function, 1));
    }
    let result = llvm.call(callee, &mut inputs);
    let (status, state) = if factory.effects.may_fail {
        (llvm.extract(result, 1), llvm.extract(result, 0))
    } else {
        (llvm.c_int(32, 0), result)
    };
    let okay = llvm.icmp(Int::LLVMIntEQ, status, llvm.c_int(32, 0));
    LLVMBuildStore(
        llvm.builder,
        llvm.choose(okay, state, LLVMConstNull(llvm.ptr())),
        out,
    );
    LLVMBuildRet(llvm.builder, status);
    let drop = llvm.define(
        exported_drop,
        LLVMVoidTypeInContext(llvm.context),
        &mut [llvm.ptr()],
        false,
        false,
    );
    llvm.at(llvm.block(drop, c"entry"));
    llvm.call(release, &mut [LLVMGetParam(drop.function, 0)]);
    LLVMBuildRetVoid(llvm.builder);
    Ok(())
}
