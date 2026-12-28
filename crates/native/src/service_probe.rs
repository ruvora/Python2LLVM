//! Linux AOT execution and allocator probe for the development service CLI.

use pyrustc_native::SemanticType as Ty;
use pyrustc_native::backend::{self, service_entry};
use pyrustc_native::hir::service::Service;
use pyrustc_native::mir::service::{
    binding::Request,
    handoff::{self, NativeEntryPoint},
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
    let mut link = Command::new("cc");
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
        (
            stats.bytes_support,
            "bytes",
            backend::bytes_support_object(),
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
    let sweep = match args.next() {
        None => false,
        Some(flag) if flag == "--sweep-allocations" && args.next().is_none() => true,
        _ => return Err("usage: pyrustc-native service-probe INDEX [--sweep-allocations]".into()),
    };
    let mut input = serde_json::Deserializer::from_reader(std::io::stdin().lock());
    let service = Service::deserialize(&mut input).map_err(|error| error.to_string())?;
    service.check_references()?;
    let requests = Vec::<Request>::deserialize(&mut input).map_err(|error| error.to_string())?;
    input.end().map_err(|error| error.to_string())?;
    let entry = handoff::lower(&service, route)?;
    let work = Scratch::new()?;
    let library = native_module(&entry, &work.0)?;
    type Reset = unsafe extern "C" fn(u64);
    type Count = unsafe extern "C" fn() -> u64;
    // This module was emitted and linked above for this exact checked entry.
    let call: NativeEntryPoint =
        unsafe { std::mem::transmute(library.symbol(c"pyr_service_entry")?) };
    let reset: Reset = unsafe { std::mem::transmute(library.symbol(c"pyr_probe_reset")?) };
    let attempts: Count = unsafe { std::mem::transmute(library.symbol(c"pyr_probe_attempts")?) };
    let live: Count = unsafe { std::mem::transmute(library.symbol(c"pyr_probe_live")?) };
    let faults: Count = unsafe { std::mem::transmute(library.symbol(c"pyr_probe_faults")?) };
    let calls: Count = unsafe { std::mem::transmute(library.symbol(c"pyr_service_probe_calls")?) };

    let mut reports = Vec::with_capacity(requests.len());
    for request in &requests {
        unsafe { reset(0) };
        let before = unsafe { calls() };
        let outcome = unsafe { entry.invoke(call, request.view()) };
        let entered = unsafe { calls() }.wrapping_sub(before);
        let allocation_sites = unsafe { attempts() };
        if unsafe { live() != 0 || faults() != 0 } {
            return Err(
                "generated service left live allocations or released an unknown owner".into(),
            );
        }
        match outcome {
            Err(rejection) => {
                if allocation_sites != 0 || entered != 0 {
                    return Err("request rejection entered the generated Native call path".into());
                }
                reports.push(json!({"rejection": rejection, "calls": entered}));
            }
            Ok((status, output)) => {
                if output.entered != entered {
                    return Err("generated endpoint call accounting disagrees".into());
                }
                let mut injected = Vec::new();
                if sweep && status == 0 {
                    for point in 1..=allocation_sites {
                        unsafe { reset(point) };
                        let (status, failed) = unsafe { entry.invoke(call, request.view()) }
                            .map_err(|_| "allocation sweep changed the validated request")?;
                        if status != 8 || unsafe { live() != 0 || faults() != 0 } {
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
                    "value": (status == 0).then(|| result_value(entry.result(), output.bits)),
                    "injected": injected,
                }));
            }
        }
    }
    serde_json::to_writer(std::io::stdout().lock(), &reports).map_err(|error| error.to_string())
}
