//! Linux AOT execution and allocator probe for the development service CLI.

use pyrustc_native::SemanticType as Ty;
use pyrustc_native::backend::{self, service_entry};
use pyrustc_native::hir::service::Service;
use pyrustc_native::mir::service::{
    binding::Request,
    handoff::{self, NativeEntryPoint, OutputSlot},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::ffi::{CStr, CString, OsString, c_char, c_void};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, String> {
        let tmp = std::env::temp_dir();
        for n in 0..128 {
            let path = tmp.join(format!("pyrustc-service-{}-{n}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        Err("cannot create private service proof directory".into())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> i32;
    fn dlerror() -> *const c_char;
}

struct Library(*mut c_void);

struct State(*mut c_void, Option<unsafe extern "C" fn(*mut c_void)>);

type Factory = unsafe extern "C" fn(*mut *mut c_void, *mut c_void) -> i32;
type Reset = unsafe extern "C" fn(u64);
type Count = unsafe extern "C" fn() -> u64;

struct AllocationTrace {
    reset: Reset,
    attempts: Count,
    live: Count,
    faults: Count,
}

impl State {
    fn new(
        library: &Library,
        names: Option<(&CStr, &CStr)>,
        module: *mut c_void,
        sweep: Option<&AllocationTrace>,
    ) -> Result<(Self, u64), String> {
        let Some((make, drop)) = names else {
            return Ok((Self(std::ptr::null_mut(), None), 0));
        };
        let make: Factory = unsafe { std::mem::transmute(library.symbol(make)?) };
        let drop = unsafe { std::mem::transmute(library.symbol(drop)?) };
        let mut state = std::ptr::null_mut();
        let checked = if let Some(trace) = sweep {
            let baseline = unsafe { (trace.live)() };
            unsafe { (trace.reset)(0) };
            if unsafe { make(&mut state, module) } != 0 || state.is_null() {
                return Err("could not measure successful Native state initialization".into());
            }
            let points = unsafe { (trace.attempts)() };
            std::mem::drop(Self(state, Some(drop)));
            if unsafe { (trace.live)() != baseline || (trace.faults)() != 0 } {
                return Err("state initialization or shutdown changed live owners".into());
            }
            for point in 1..=points {
                unsafe { (trace.reset)(point) };
                state = std::ptr::null_mut();
                if unsafe { make(&mut state, module) } != 8
                    || !state.is_null()
                    || unsafe { (trace.live)() != baseline || (trace.faults)() != 0 }
                {
                    return Err(format!(
                        "Native startup allocation {point} failed to roll back"
                    ));
                }
            }
            unsafe { (trace.reset)(0) };
            points
        } else {
            0
        };
        let status = unsafe { make(&mut state, module) };
        if status != 0 || state.is_null() {
            return Err(format!("Native state initialization failed: {status}"));
        }
        Ok((Self(state, Some(drop)), checked))
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(drop) = self.1 {
            unsafe { drop(self.0) };
        }
    }
}

impl Library {
    fn open(path: &Path) -> Result<Self, String> {
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
        let handle = unsafe { dlopen(path.as_ptr(), 2) }; // RTLD_NOW
        if handle.is_null() {
            let error = unsafe { dlerror() };
            if !error.is_null() {
                return Err(unsafe { CStr::from_ptr(error) }
                    .to_string_lossy()
                    .into_owned());
            }
            return Err("cannot load the generated service ELF".into());
        }
        Ok(Self(handle))
    }

    fn symbol(&self, name: &CStr) -> Result<*mut c_void, String> {
        let symbol = unsafe { dlsym(self.0, name.as_ptr()) };
        if symbol.is_null() {
            return Err(format!("missing ELF symbol {}", name.to_string_lossy()));
        }
        Ok(symbol)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { dlclose(self.0) };
    }
}

fn native_module(entry: &handoff::NativeEntry<'_>, work: &Path) -> Result<Library, String> {
    let object = work.join("service.o");
    let stats = service_entry::emit_object(entry, &object, &work.join("service.s"), true)?;
    let allocator = work.join("allocator.c");
    fs::write(&allocator, include_bytes!("../tests/service_allocator.c"))
        .map_err(|error| error.to_string())?;
    let library = work.join("service.so");
    let mut link = Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()));
    link.args([
        "-shared",
        "-fPIC",
        "-Wl,-z,defs,--wrap=malloc,--wrap=calloc,--wrap=realloc,--wrap=free",
    ])
    .arg(&object)
    .arg(allocator);
    for (needed, label, contents) in [
        (
            stats.string_support,
            "strings",
            if stats.explicit_error_message {
                backend::error_string_support_object(stats.ref_list_support)
            } else if stats.ref_list_support {
                backend::ref_string_support_object()
            } else {
                backend::string_support_object()
            },
        ),
        (stats.list_support, "lists", backend::list_support_object()),
        (
            stats.ref_list_support,
            "reference-lists",
            backend::ref_elements_support_object(),
        ),
        (
            stats.record_list_support,
            "record-lists",
            backend::record_list_support_object(),
        ),
        (stats.dict_support, "dicts", backend::dict_support_object()),
        (
            stats.strdict_support,
            "string-dicts",
            backend::strdict_support_object(),
        ),
        (
            stats.record_dict_support,
            "record-dicts",
            backend::record_dict_support_object(
                false,
                stats.strrecord_dict_hash_memo,
                stats.compound_record_dict_support,
            ),
        ),
        (
            stats.strrecord_dict_support,
            "string-record-dicts",
            backend::record_dict_support_object(
                true,
                stats.strrecord_dict_hash_memo,
                stats.compound_record_dict_support,
            ),
        ),
        (
            stats.bytes_support,
            "bytes",
            backend::bytes_support_object(),
        ),
        (
            stats.json_scalar_output_support,
            "json-output",
            backend::json_scalar_output_support_object(),
        ),
    ] {
        if needed {
            let path = work.join(format!("{label}.o"));
            fs::write(&path, contents).map_err(|error| error.to_string())?;
            link.arg(path);
        }
    }
    let linked = link
        .args(["-lm", "-o"])
        .arg(&library)
        .output()
        .map_err(|error| error.to_string())?;
    if !linked.status.success() {
        return Err(format!(
            "service ELF linker: {}",
            String::from_utf8_lossy(&linked.stderr)
        ));
    }
    Library::open(&library)
}

fn result_value(result: &Ty, bits: u64) -> Value {
    match result {
        Ty::Int => json!(bits as i64),
        Ty::Bool => json!(bits != 0),
        Ty::Float => json!(f64::from_bits(bits)),
        Ty::None => Value::Null,
        _ => unreachable!("verified scalar service result"),
    }
}

pub(super) fn run(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let route = args
        .next()
        .and_then(|value| value.to_str()?.parse::<usize>().ok())
        .ok_or("usage: pyrustc-native service-probe INDEX [--sweep-allocations]")?;
    let mut sweep = false;
    let mut sweep_state = false;
    let mut two_apps = false;
    for flag in args {
        match flag.to_str() {
            Some("--sweep-allocations") if !sweep => sweep = true,
            Some("--sweep-state") if !sweep_state => sweep_state = true,
            Some("--two-apps") if !two_apps => two_apps = true,
            _ => {
                return Err(
                    "usage: pyrustc-native service-probe INDEX [--sweep-allocations] [--two-apps]"
                        .into(),
                );
            }
        }
    }
    let mut input = serde_json::Deserializer::from_reader(std::io::stdin().lock());
    let service = Service::deserialize(&mut input).map_err(|error| error.to_string())?;
    service.check_references()?;
    let requests = Vec::<Request>::deserialize(&mut input).map_err(|error| error.to_string())?;
    input.end().map_err(|error| error.to_string())?;
    let entry = handoff::lower(&service, route)?;
    let work = Scratch::new()?;
    let library = native_module(&entry, &work.0)?;
    // This module was emitted and linked above for this exact checked entry.
    let call: NativeEntryPoint =
        unsafe { std::mem::transmute(library.symbol(c"pyr_service_entry")?) };
    let drop_body: Option<unsafe extern "C" fn(*mut OutputSlot)> = (*entry.result() == Ty::Bytes)
        .then(|| {
            library
                .symbol(c"pyr_service_body_drop")
                .map(|symbol| unsafe { std::mem::transmute(symbol) })
        })
        .transpose()?;
    let reset: Reset = unsafe { std::mem::transmute(library.symbol(c"pyr_probe_reset")?) };
    let attempts: Count = unsafe { std::mem::transmute(library.symbol(c"pyr_probe_attempts")?) };
    let live: Count = unsafe { std::mem::transmute(library.symbol(c"pyr_probe_live")?) };
    let faults: Count = unsafe { std::mem::transmute(library.symbol(c"pyr_probe_faults")?) };
    let calls: Count = unsafe { std::mem::transmute(library.symbol(c"pyr_service_probe_calls")?) };

    let (has_module, has_app) = entry.state_scopes();
    if sweep && (has_module || has_app) {
        return Err("request allocation sweeps require a stateless fixture".into());
    }
    let trace = AllocationTrace {
        reset,
        attempts,
        live,
        faults,
    };
    let (module, module_points) = State::new(
        &library,
        has_module.then_some((c"pyr_service_module_new", c"pyr_service_module_drop")),
        std::ptr::null_mut(),
        sweep_state.then_some(&trace),
    )?;
    let app_names = has_app.then_some((
        c"pyr_service_application_new",
        c"pyr_service_application_drop",
    ));
    let applications = (0..(if two_apps { 2 } else { 1 }))
        .map(|index| {
            State::new(
                &library,
                app_names,
                module.0,
                (sweep_state && index == 0).then_some(&trace),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut reports = Vec::with_capacity(requests.len());
    let gate = handoff::SequentialGate::default();
    for (index, request) in requests.iter().enumerate() {
        let application = &applications[index % applications.len()].0;
        unsafe { reset(0) };
        let before = unsafe { calls() };
        let outcome = unsafe {
            entry.invoke_with_state(call, request.view(), module.0, application.0, Some(&gate))
        };
        let entered = unsafe { calls() }.wrapping_sub(before);
        let allocation_sites = unsafe { attempts() };
        let outcome = outcome.map(|(status, mut output)| {
            let response = entry.project_response(status, &output, unsafe { output.body() });
            if let Some(release) = drop_body {
                unsafe { release(&mut output) };
            }
            (status, output, response)
        });
        if unsafe { (!has_module && !has_app && live() != 0) || faults() != 0 } {
            return Err(
                "generated service left live allocations or released an unknown owner".into(),
            );
        }
        match outcome {
            Err(rejection) => {
                if allocation_sites != 0 || entered != 0 {
                    return Err("request rejection entered the generated Native call path".into());
                }
                reports.push(json!({
                    "response": rejection.response()?, "rejection": rejection, "calls": entered,
                }));
            }
            Ok((status, output, response)) => {
                let response = response?;
                if output.entered != entered {
                    return Err("generated endpoint call accounting disagrees".into());
                }
                let mut injected = Vec::new();
                if sweep && status == 0 {
                    for point in 1..=allocation_sites {
                        unsafe { reset(point) };
                        let (status, failed) = unsafe {
                            entry.invoke_with_state(
                                call,
                                request.view(),
                                module.0,
                                application.0,
                                Some(&gate),
                            )
                        }
                        .map_err(|_| "allocation sweep changed the validated request")?;
                        if status != 8
                            || unsafe { !failed.body().is_empty() || live() != 0 || faults() != 0 }
                        {
                            return Err(format!(
                                "generated allocation failure {point} violated cleanup or status"
                            ));
                        }
                        injected.push(
                            json!({"allocation": point, "calls": failed.entered, "status": status}),
                        );
                    }
                }
                reports.push(json!({
                    "status": status, "calls": output.entered, "allocations": allocation_sites,
                    "value": if status != 0 { Value::Null }
                        else if *entry.result() == Ty::Bytes {
                            serde_json::from_slice::<Value>(&response.body).map_err(|error| error.to_string())?
                        } else { result_value(entry.result(), output.bits) },
                    "response": response,
                    "injected": injected,
                }));
            }
        }
    }
    let startup_failures =
        module_points + applications.iter().map(|(_, points)| points).sum::<u64>();
    if let Some(first) = reports.first_mut()
        && sweep_state
    {
        first["startup_failures"] = json!(startup_failures);
    }
    drop(applications);
    drop(module);
    if unsafe { live() != 0 || faults() != 0 } {
        return Err(
            "Native service shutdown left live allocations or released an unknown owner".into(),
        );
    }
    serde_json::to_writer(std::io::stdout().lock(), &reports).map_err(|error| error.to_string())
}
