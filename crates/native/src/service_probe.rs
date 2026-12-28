//! Linux AOT execution and allocator probe for the development service CLI.

use pyrustc_native::SemanticType as Ty;
use pyrustc_native::backend::{self, service_entry};
use pyrustc_native::hir::service::Service;
use pyrustc_native::mir::service::{
    binding::{Request, RequestView, ResponseBytes},
    handoff::{self, NativeEntryPoint, OutputSlot},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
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

fn native_module(entry: &handoff::NativeEntry, work: &Path) -> Result<Library, String> {
    let object = work.join("service.o");
    let stats = service_entry::emit_object(entry, &object, &work.join("service.s"), true)?;
    link_module(work, &[object], &[stats])
}

fn link_module(
    work: &Path,
    objects: &[PathBuf],
    units: &[backend::Emitted],
) -> Result<Library, String> {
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
    .args(objects)
    .arg(allocator);
    let supported = |feature: fn(&backend::Emitted) -> bool| units.iter().any(feature);
    let refs = supported(|unit| unit.ref_list_support);
    let memo = supported(|unit| unit.strrecord_dict_hash_memo);
    let compound = supported(|unit| unit.compound_record_dict_support);
    for (needed, label, contents) in [
        (
            supported(|unit| unit.string_support),
            "strings",
            if supported(|unit| unit.explicit_error_message) {
                backend::error_string_support_object(refs)
            } else if refs {
                backend::ref_string_support_object()
            } else {
                backend::string_support_object()
            },
        ),
        (
            supported(|unit| unit.list_support),
            "lists",
            backend::list_support_object(),
        ),
        (
            refs,
            "reference-lists",
            backend::ref_elements_support_object(),
        ),
        (
            supported(|unit| unit.record_list_support),
            "record-lists",
            backend::record_list_support_object(),
        ),
        (
            supported(|unit| unit.dict_support),
            "dicts",
            backend::dict_support_object(),
        ),
        (
            supported(|unit| unit.strdict_support),
            "string-dicts",
            backend::strdict_support_object(),
        ),
        (
            supported(|unit| unit.record_dict_support),
            "record-dicts",
            backend::record_dict_support_object(false, memo, compound),
        ),
        (
            supported(|unit| unit.strrecord_dict_support),
            "string-record-dicts",
            backend::record_dict_support_object(true, memo, compound),
        ),
        (
            supported(|unit| unit.bytes_support),
            "bytes",
            backend::bytes_support_object(),
        ),
        (
            supported(|unit| unit.json_scalar_output_support),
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

#[derive(Deserialize)]
struct RoutedRequest {
    route: usize,
    request: Request,
}

struct LinkedRoutes {
    app: State,
    module: State,
    library: Library,
    _work: Scratch,
    entries: BTreeMap<usize, handoff::NativeEntry>,
    symbols: BTreeMap<usize, service_entry::RouteSymbols>,
    gate: handoff::SequentialGate,
}

// The TCP probe places the whole instance behind one mutex. Native calls,
// allocation counters and destruction are exclusive to that instance,
// including when the transport moves its handler between threads.
#[cfg(feature = "service-tcp-proof")]
unsafe impl Send for LinkedRoutes {}

#[cfg(feature = "service-tcp-proof")]
#[path = "service_tcp_probe.rs"]
mod tcp;
#[cfg(feature = "service-tcp-proof")]
pub(super) fn run_tcp(args: impl Iterator<Item = OsString>) -> Result<(), String> {
    tcp::run_tcp_impl(args)
}

impl LinkedRoutes {
    fn new(service: &Service, routes: impl IntoIterator<Item = usize>) -> Result<Self, String> {
        let mut entries = BTreeMap::new();
        for route in routes {
            if let std::collections::btree_map::Entry::Vacant(slot) = entries.entry(route) {
                slot.insert(handoff::lower(service, route)?);
            }
        }
        let mut sharing = entries
            .iter()
            .filter(|(_, entry)| entry.state_scopes() != (false, false));
        let stateful = sharing.clone().next();
        if let Some((_, state)) = stateful
            && sharing.any(|(_, entry)| !state.shares_state_layout(entry))
        {
            return Err("generated routes disagree on their shared state ABI".into());
        }
        let work = Scratch::new()?;
        let mut objects = Vec::new();
        let mut units = Vec::new();
        let mut symbols = BTreeMap::new();
        for (&index, entry) in &entries {
            let names = service_entry::RouteSymbols::new(Some(index));
            let object = work.0.join(format!("route-{index}.o"));
            units.push(service_entry::emit_route(
                entry,
                &names,
                &object,
                &work.0.join(format!("route-{index}.s")),
                true,
                true,
            )?);
            objects.push(object);
            symbols.insert(index, names);
        }
        let library = link_module(&work.0, &objects, &units)?;
        let state_names = stateful.map(|(index, entry)| (&symbols[index], entry.state_scopes()));
        let module_names = state_names
            .filter(|(_, (module, _))| *module)
            .map(|(names, _)| (names.module_new.as_c_str(), names.module_drop.as_c_str()));
        let app_names = state_names.filter(|(_, (_, app))| *app).map(|(names, _)| {
            (
                names.application_new.as_c_str(),
                names.application_drop.as_c_str(),
            )
        });
        let (module, _) = State::new(&library, module_names, std::ptr::null_mut(), None)?;
        let (app, _) = State::new(&library, app_names, module.0, None)?;
        Ok(Self {
            app,
            module,
            library,
            _work: work,
            entries,
            symbols,
            gate: handoff::SequentialGate::default(),
        })
    }

    fn invoke(
        &mut self,
        route: usize,
        request: RequestView<'_>,
    ) -> Result<(u64, Option<ResponseBytes>), String> {
        let names = &self.symbols[&route];
        let entry = &self.entries[&route];
        let call: NativeEntryPoint =
            unsafe { std::mem::transmute(self.library.symbol(&names.entry)?) };
        let (has_module, has_app) = entry.state_scopes();
        let module = if has_module {
            self.module.0
        } else {
            std::ptr::null_mut()
        };
        let app = if has_app {
            self.app.0
        } else {
            std::ptr::null_mut()
        };
        let outcome =
            unsafe { entry.invoke_with_state(call, request, module, app, Some(&self.gate)) };
        match outcome {
            Ok((status, mut output)) => {
                let response = entry.project_response(status, &output, unsafe { output.body() });
                if *entry.result() == Ty::Bytes {
                    let release: unsafe extern "C" fn(*mut OutputSlot) =
                        unsafe { std::mem::transmute(self.library.symbol(&names.drop_body)?) };
                    unsafe { release(&mut output) };
                }
                Ok((output.entered, Some(response?)))
            }
            Err(error) => Ok((0, error.response()?)),
        }
    }

    fn shutdown(self) -> Result<(), String> {
        let Self {
            app,
            module,
            library,
            ..
        } = self;
        let live: Count = unsafe { std::mem::transmute(library.symbol(c"pyr_probe_live")?) };
        let faults: Count = unsafe { std::mem::transmute(library.symbol(c"pyr_probe_faults")?) };
        drop(app);
        drop(module);
        if unsafe { live() != 0 || faults() != 0 } {
            return Err("multi-route service shutdown left an invalid Native owner".into());
        }
        Ok(())
    }
}

pub(super) fn run_routes(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    if args.next().is_some() {
        return Err("usage: pyrustc-native service-multi-probe".into());
    }
    let mut input = serde_json::Deserializer::from_reader(std::io::stdin().lock());
    let service = Service::deserialize(&mut input).map_err(|error| error.to_string())?;
    service.check_references()?;
    let requests =
        Vec::<RoutedRequest>::deserialize(&mut input).map_err(|error| error.to_string())?;
    input.end().map_err(|error| error.to_string())?;
    let mut linked = LinkedRoutes::new(&service, requests.iter().map(|request| request.route))?;
    let reports = requests
        .iter()
        .map(|request| {
            let (calls, response) = linked.invoke(request.route, request.request.view())?;
            Ok(json!({"calls": calls, "response": response}))
        })
        .collect::<Result<Vec<_>, String>>()?;
    linked.shutdown()?;
    serde_json::to_writer(std::io::stdout().lock(), &reports).map_err(|error| error.to_string())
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
