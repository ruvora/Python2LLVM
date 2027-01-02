//! Emit the Native request ABI around verified direct and resumable calls.

use super::*;
use crate::hir::service::Service;
use crate::mir::service::handoff::{ADAPTER, DEPENDENCIES_ADAPTER, NativeEntry, REQUEST_CLEANUP, REQUEST_FACTORY};
use crate::mir::service::state::{APP_FACTORY, MODULE_FACTORY};

/// External symbol names for one emitted route object. The installation
/// linker can combine many objects without changing the verified plan.
pub struct RouteSymbols {
    pub entry: CString,
    pub dependencies: CString,
    pub drop_body: CString,
    pub count_calls: CString,
    pub module_new: CString,
    pub module_drop: CString,
    pub application_new: CString,
    pub application_drop: CString,
    pub request_new: CString,
    pub request_drop: CString,
    pub request_cleanup: CString,
}

impl RouteSymbols {
    pub fn new(route: Option<usize>) -> Self {
        let suffix = route.map_or(String::new(), |index| format!("_{index}"));
        let symbol = |name| CString::new(format!("pyr_service_{name}{suffix}")).unwrap();
        Self {
            entry: symbol("entry"),
            dependencies: symbol("dependencies"),
            drop_body: symbol("body_drop"),
            count_calls: symbol("probe_calls"),
            module_new: symbol("module_new"),
            module_drop: symbol("module_drop"),
            application_new: symbol("application_new"),
            application_drop: symbol("application_drop"),
            request_new: symbol("request_new"),
            request_drop: symbol("request_drop"),
            request_cleanup: symbol("request_cleanup"),
        }
    }
}

pub(super) struct Export<'a> {
    entry: &'a NativeEntry,
    symbols: &'a RouteSymbols,
    count_calls: bool,
    pub(super) sanitize_address: bool,
    pub(super) encoded_layout_keys: bool,
}

pub fn emit_object(
    entry: &NativeEntry,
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
    entry: &NativeEntry,
    symbols: &RouteSymbols,
    object: &Path,
    assembly: &Path,
    optimized: bool,
    count_calls: bool,
) -> Result<Emitted, String> {
    emit_route_object(
        Export {
            entry,
            symbols,
            count_calls,
            sanitize_address: false,
            encoded_layout_keys: false,
        },
        object,
        assembly,
        optimized,
    )
}

fn emit_route_object(
    export: Export<'_>,
    object: &Path,
    assembly: &Path,
    optimized: bool,
) -> Result<Emitted, String> {
    emit_unit(
        export.entry.verified(),
        "",
        "service",
        &[],
        optimized,
        object,
        assembly,
        Some(export),
    )
}

pub fn emit_service(
    service: &Service,
    directory: &Path,
    optimized: bool,
    sanitize_address: bool,
) -> Result<(), String> {
    if service.routes.is_empty() {
        return Err("Native service has no routes".into());
    }
    let middleware = crate::mir::service::verified_middleware(service)?;
    let entries = (0..service.routes.len())
        .map(|index| crate::mir::service::handoff::lower(service, index))
        .collect::<Result<Vec<_>, _>>()?;
    let mut sharing = entries
        .iter()
        .filter(|entry| entry.state_scopes() != (false, false));
    if let Some(first) = sharing.next()
        && sharing.any(|entry| !first.shares_state_layout(entry))
    {
        return Err("Native service routes disagree on the shared storage layout".into());
    }
    let mut units = Vec::new();
    let symbols: Vec<_> = (0..entries.len())
        .map(|index| RouteSymbols::new(Some(index)))
        .collect();
    for (index, (entry, symbols)) in entries.iter().zip(&symbols).enumerate() {
        let filename = directory.join(format!("route-{index}.o"));
        let assembly = directory.join(format!("route-{index}.s"));
        units.push(emit_route_object(
            Export {
                entry,
                symbols,
                count_calls: false,
                sanitize_address,
                encoded_layout_keys: true,
            },
            &filename,
            &assembly,
            optimized,
        )?);
    }
    let mut routes = service.routes.iter().zip(&entries).map(|(route, entry)| serde_json::json!({
            "path": route.path, "method": route.method, "entry": entry.runtime(),
    })).collect::<Vec<_>>();
    let lifespan = service.lifespan.as_ref().map(|_| routes.split_off(routes.len() - 2));
    let http_client = entries.iter().any(|entry| entry.runtime().http_client);
    let postgresql = entries.iter().any(|entry| entry.runtime().postgresql);
    if http_client && postgresql {
        return Err("combined external HTTP and PostgreSQL host is unavailable".into());
    }
    let abi = if http_client {
        crate::mir::service::handoff::HTTP_CLIENT_SERVICE_TABLE_ABI
    } else if entries.iter().any(|entry| entry.runtime().postgres_rows) {
        crate::mir::service::handoff::POSTGRES_ROWS_SERVICE_TABLE_ABI
    } else if postgresql {
        crate::mir::service::handoff::POSTGRES_SERVICE_TABLE_ABI
    } else if entries.iter().any(|entry| entry.runtime().external_io) {
        crate::mir::service::handoff::EXTERNAL_IO_SERVICE_TABLE_ABI
    } else if entries.iter().any(|entry| entry.runtime().coroutine) {
        crate::mir::service::handoff::COROUTINE_SERVICE_TABLE_ABI
    } else if lifespan.is_some() {
        crate::mir::service::handoff::LIFESPAN_SERVICE_TABLE_ABI
    } else {
        crate::mir::service::handoff::SERVICE_TABLE_ABI
    };
    let mut table = serde_json::json!({
        "abi": abi, "root_path": service.root_path, "redirect_slashes": service.redirect_slashes,
        "framework_routes": service.framework_routes, "routes": routes,
    });
    if let Some(lifespan) = lifespan {
        table["lifespan"] = serde_json::Value::Array(lifespan);
    }
    if let Some(middleware) = middleware {
        table["middleware"] = serde_json::to_value(middleware).map_err(|error| error.to_string())?;
    }
    if service.requires_disabled_dotenv {
        table["requires_disabled_dotenv"] = serde_json::Value::Bool(true);
    }
    let metadata = serde_json::to_vec(&table).map_err(|error| error.to_string())?;
    for (label, object) in support_objects(&units).into_iter().map(|(label, object)| {
        if label == "json-output" {
            (label, service_json_scalar_output_support_object())
        } else {
            (label, object)
        }
    }) {
        std::fs::write(directory.join(format!("support-{label}.o")), object)
            .map_err(|error| error.to_string())?;
    }
    emit_main(directory, &entries, &symbols, &metadata, middleware.is_some())?;
    let profile = match abi {
        crate::mir::service::handoff::POSTGRES_SERVICE_TABLE_ABI
        | crate::mir::service::handoff::POSTGRES_ROWS_SERVICE_TABLE_ABI => "postgresql",
        crate::mir::service::handoff::EXTERNAL_IO_SERVICE_TABLE_ABI => "io",
        crate::mir::service::handoff::HTTP_CLIENT_SERVICE_TABLE_ABI => "http-client",
        _ => "http",
    };
    std::fs::write(directory.join("host-profile"), profile).map_err(|error| error.to_string())
}

fn emit_main(
    directory: &Path,
    entries: &[NativeEntry],
    symbols: &[RouteSymbols],
    metadata: &[u8],
    middleware: bool,
) -> Result<(), String> {
    unsafe {
        let llvm = Module::new("service-host-main", false)?;
        let byte_data = llvm.immutable_bytes_global(c"service.table.data", metadata, 1);
        let callback_type = llvm.aggregate(&mut [llvm.ptr(); 10]);
        let mut rows = Vec::with_capacity(entries.len());
        let reference = |name: &CStr, required: bool| {
            if required {
                llvm.define(
                    name,
                    LLVMVoidTypeInContext(llvm.context),
                    &mut [],
                    false,
                    false,
                )
                .function
            } else {
                LLVMConstNull(llvm.ptr())
            }
        };
        for (entry, symbols) in entries.iter().zip(symbols) {
            let (module, application) = entry.state_scopes();
            let mut values = [
                reference(&symbols.entry, true),
                reference(&symbols.dependencies, entry.runtime().dependencies_on_invalid),
                reference(&symbols.drop_body, *entry.result() == Ty::Bytes),
                reference(&symbols.module_new, module),
                reference(&symbols.module_drop, module),
                reference(&symbols.application_new, application),
                reference(&symbols.application_drop, application),
                reference(&symbols.request_new, entry.request.is_some()),
                reference(&symbols.request_drop, entry.request.is_some()),
                reference(&symbols.request_cleanup, entry.request.is_some()),
            ];
            rows.push(LLVMConstNamedStruct(
                callback_type,
                values.as_mut_ptr(),
                values.len() as u32,
            ));
        }
        let callback_table = LLVMAddGlobal(
            llvm.module,
            LLVMArrayType2(callback_type, rows.len() as u64),
            c"service.table.callbacks".as_ptr(),
        );
        LLVMSetInitializer(
            callback_table,
            LLVMConstArray2(callback_type, rows.as_mut_ptr(), rows.len() as u64),
        );
        LLVMSetGlobalConstant(callback_table, 1);
        LLVMSetLinkage(callback_table, LLVMLinkage::LLVMPrivateLinkage);

        let host = llvm.define(
            if middleware { c"pyr_service_run_middleware" } else { c"pyr_service_run" },
            llvm.int(32),
            &mut [
                llvm.int(32),
                llvm.ptr(),
                llvm.ptr(),
                llvm.int(64),
                llvm.ptr(),
                llvm.int(64),
            ],
            false,
            false,
        );
        let main = llvm.define(
            c"main",
            llvm.int(32),
            &mut [llvm.int(32), llvm.ptr()],
            false,
            false,
        );
        llvm.at(llvm.block(main, c"entry"));
        let result = llvm.call(
            host,
            &mut [
                LLVMGetParam(main.function, 0),
                LLVMGetParam(main.function, 1),
                callback_table,
                llvm.c_int(64, entries.len() as i64),
                byte_data,
                llvm.c_int(64, metadata.len() as i64),
            ],
        );
        LLVMBuildRet(llvm.builder, result);
        llvm.verify()?;
        llvm.emit_file(
            &directory.join("main.o"),
            LLVMCodeGenFileType::LLVMObjectFile,
        )
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn startup_environment_support_object() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/native-startup_environment.o"))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
fn startup_environment_support_object() -> &'static [u8] {
    &[]
}

pub fn support_objects(units: &[Emitted]) -> Vec<(&'static str, &'static [u8])> {
    let supported = |feature: fn(&Emitted) -> bool| units.iter().any(feature);
    let refs = supported(|unit| unit.ref_list_support);
    let memo = supported(|unit| unit.strrecord_dict_hash_memo);
    let compound = supported(|unit| unit.compound_record_dict_support);
    [
        (
            supported(|unit| unit.startup_environment),
            "startup-environment",
            startup_environment_support_object(),
        ),
        (
            supported(|unit| unit.string_support),
            "strings",
            if supported(|unit| unit.explicit_error_message) {
                error_string_support_object(refs)
            } else if refs {
                ref_string_support_object()
            } else {
                string_support_object()
            },
        ),
        (
            supported(|unit| unit.list_support),
            "lists",
            list_support_object(),
        ),
        (refs, "reference-lists", ref_elements_support_object()),
        (
            supported(|unit| unit.record_list_support),
            "record-lists",
            record_list_support_object(),
        ),
        (
            supported(|unit| unit.dict_support),
            "dicts",
            dict_support_object(),
        ),
        (
            supported(|unit| unit.strdict_support),
            "string-dicts",
            strdict_support_object(),
        ),
        (
            supported(|unit| unit.record_dict_support),
            "record-dicts",
            record_dict_support_object(false, memo, compound),
        ),
        (
            supported(|unit| unit.strrecord_dict_support),
            "string-record-dicts",
            record_dict_support_object(true, memo, compound),
        ),
        (
            supported(|unit| unit.bytes_support),
            "bytes",
            bytes_support_object(),
        ),
        (
            supported(|unit| unit.json_scalar_output_support),
            "json-output",
            json_scalar_output_support_object(),
        ),
    ]
    .into_iter()
    .filter_map(|(needed, label, object)| needed.then_some((label, object)))
    .collect()
}

pub(super) unsafe fn emit(
    llvm: &Module,
    export: &Export<'_>,
    targets: &[Option<Callee>],
    suspending: &BTreeSet<usize>,
    heap: Option<Heap>,
    releases: &BTreeMap<usize, Callee>,
) -> Result<(), String> {
    let Export {
        entry,
        symbols,
        count_calls,
        encoded_layout_keys: _,
        ..
    } = export;
    let functions = entry.verified().functions();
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
    if let Some(class) = entry.request {
        factory(
            llvm, entry, targets, heap, releases, class, REQUEST_FACTORY,
            &symbols.request_new, &symbols.request_drop,
        )?;
        emit_adapter(
            llvm, entry, targets, suspending, REQUEST_CLEANUP, &symbols.request_cleanup, &symbols.drop_body, None,
        )?;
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

    emit_adapter(
        llvm, entry, targets, suspending, ADAPTER, &symbols.entry, &symbols.drop_body, counter,
    )?;
    if entry.runtime().dependencies_on_invalid {
        emit_adapter(
            llvm, entry, targets, suspending, DEPENDENCIES_ADAPTER, &symbols.dependencies, &symbols.drop_body, None,
        )?;
    }
    Ok(())
}

unsafe fn emit_adapter(
    llvm: &Module,
    entry: &NativeEntry,
    targets: &[Option<Callee>],
    suspending: &BTreeSet<usize>,
    name: &str,
    export: &CStr,
    body_drop: &CStr,
    counter: Option<LLVMValueRef>,
) -> Result<(), String> {
    let (id, adapter) = entry.verified().functions().iter().enumerate()
        .find(|(_, function)| function.name == name)
        .ok_or("verified service adapter is missing")?;
    let target = targets[id].ok_or("service adapter is not reachable")?;
    if adapter.explicit_error_message || adapter.memory.result == ReturnAbi::CallerSlot {
        return Err("unsupported Native handoff error or return ABI".into());
    }
    let suspends = suspending.contains(&id);
    if suspends != (name == ADAPTER && entry.runtime().coroutine) {
        return Err("service suspension disagrees with the verified entry plan".into());
    }
    let wrapper = if suspends {
        let frame = CString::new(format!("{}.frame", export.to_string_lossy())).expect("static symbol");
        llvm.define(&frame, llvm.ptr(), &mut [llvm.ptr(); 7], true, false)
    } else {
        llvm.define(export, llvm.int(32), &mut [llvm.ptr(); 5], false, false)
    };
    let start = llvm.block(wrapper, c"entry");
    let cleanup = llvm.block(wrapper, c"cleanup");
    llvm.at(cleanup);
    let status = LLVMBuildPhi(llvm.builder, llvm.int(32), c"status".as_ptr());
    llvm.at(start);
    let coroutine = suspends.then(|| coroutine::Coroutine::begin(
        llvm, wrapper, LLVMGetParam(wrapper.function, 5), LLVMGetParam(wrapper.function, 6),
        llvm.status(Fault::Memory),
    ));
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

    let state_classes = [entry.state.module, entry.state.application, entry.request];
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
    let call = if let Some(coroutine) = &coroutine {
        coroutine.await_call(llvm, target, params, llvm.outcome(llvm.return_type(adapter)))
    } else {
        llvm.call(target, &mut params)
    };
    let (exit, value) = if suspends || adapter.effects.may_fail {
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
    if let Some(coroutine) = coroutine {
        coroutine.finish(llvm, status);
        coroutine::emit_service_driver(llvm, wrapper, export, out_type);
    } else {
        LLVMBuildRet(llvm.builder, status);
    }
    if adapter.result == Ty::Bytes {
        let drop_body = llvm.define(
            body_drop,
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
    entry: &NativeEntry,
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
    let (release, status, state) = if factory.memory.result == ReturnAbi::CallerSlot {
        if entry.verified().records()[class].fields.iter()
            .any(|(_, ty)| !matches!(ty, Ty::Bool | Ty::Int | Ty::Float))
        {
            return Err("caller storage requires a verified scalar state frame".into());
        }
        let layout = llvm.records[class];
        let size = i64::try_from(LLVMABISizeOfType(llvm.data, layout))
            .map_err(|_| "state frame exceeds allocator size")?;
        if LLVMABIAlignmentOfType(llvm.data, layout) > 8 {
            return Err("state frame exceeds allocator alignment".into());
        }
        let allocate = llvm.define(c"malloc", llvm.ptr(), &mut [llvm.int(64)], false, false);
        let release = llvm.define(c"free", LLVMVoidTypeInContext(llvm.context), &mut [llvm.ptr()], false, false);
        let state = llvm.call(allocate, &mut [llvm.c_int(64, size)]);
        let initialize = llvm.block(new, c"initialize");
        let failed = llvm.block(new, c"allocate.failed");
        let missing = llvm.icmp(Int::LLVMIntEQ, state, LLVMConstNull(llvm.ptr()));
        LLVMBuildCondBr(llvm.builder, missing, failed, initialize);
        llvm.at(failed);
        LLVMBuildStore(llvm.builder, LLVMConstNull(llvm.ptr()), out);
        LLVMBuildRet(llvm.builder, llvm.status(Fault::Memory));
        llvm.at(initialize);
        inputs.push(state);
        let result = llvm.call(callee, &mut inputs);
        let status = if factory.effects.may_fail {
            let status = llvm.extract(result, 1);
            let failed = llvm.icmp(Int::LLVMIntNE, status, llvm.c_int(32, 0));
            let discarded = llvm.choose(failed, state, LLVMConstNull(llvm.ptr()));
            llvm.call(release, &mut [discarded]);
            status
        } else {
            llvm.c_int(32, 0)
        };
        (release, status, state)
    } else {
        let heap = heap.ok_or("state factory heap is missing")?;
        let release = match factory.memory.result {
            ReturnAbi::SharedHeap => releases.get(&class).copied()
                .or_else(|| heap.shared.map(|(_, release)| release))
                .ok_or("missing shared state release")?,
            ReturnAbi::OwnedHeap => heap.release,
            _ => return Err("state factory must return an independently owned record".into()),
        };
        let result = llvm.call(callee, &mut inputs);
        let (status, state) = if factory.effects.may_fail {
            (llvm.extract(result, 1), llvm.extract(result, 0))
        } else {
            (llvm.c_int(32, 0), result)
        };
        (release, status, state)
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
