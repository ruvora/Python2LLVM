use pyrustc_native::{CompileOptions, Language, ProjectSources, analyze_project, mir};
use std::path::PathBuf;

#[cfg(all(feature = "service-proof", target_os = "linux"))]
mod service_probe;

const HELP: &str = "pyrustc-native <check|inspect|build> <source.py> [options]\n\
  --language=native          Default. Python syntax with checked signed i64 integers.\n\
  --language=python-subset  Preserve supported Python 3.14 semantics and prove integer ranges.\n\
  --emit=hir|mir|suspension Select inspect output. Build saves HIR, MIR, LLVM IR, assembly, and object.\n\
  -o PATH                   Output executable (default: source path without .py).\n\
  -O0 | -O2                LLVM optimization level (default: -O2).\n\
  --export-receive NAME    With build, emit an external TCP receive frame for a verified direct await.\n\
  --test-runtime-bridge PATH Enable the explicit test fixture and supply a prebuilt V159 C archive.\n\
  --version                 Print compiler and platform contract version.\n";

struct Args {
    command: String,
    path: PathBuf,
    language: Language,
    output: Option<PathBuf>,
    bridge: Option<PathBuf>,
    emit: Option<String>,
    receive_export: Option<String>,
    optimize: bool,
}

fn parse() -> Result<Option<Args>, String> {
    let mut args = std::env::args_os().skip(1);
    let Some(command) = args.next() else {
        print!("{HELP}");
        return Ok(None);
    };
    let command = command.into_string().map_err(|_| "invalid command")?;
    match command.as_str() {
        "-h" | "--help" => {
            print!("{HELP}");
            return Ok(None);
        }
        "--version" => {
            println!(
                "pyrustc-native {} (default Native checked-i64; Python 3.14 subset; LLVM 19.1.7 Linux x86-64)",
                env!("CARGO_PKG_VERSION")
            );
            return Ok(None);
        }
        "check" | "inspect" | "build" => {}
        _ => return Err(format!("unknown command {command}; see --help")),
    }
    let path = PathBuf::from(args.next().ok_or("source file is required")?);
    let mut settings = Args {
        command,
        path,
        language: Language::Native,
        output: None,
        bridge: None,
        emit: None,
        receive_export: None,
        optimize: true,
    };
    while let Some(arg) = args.next() {
        let option = arg.to_str().ok_or("invalid option")?;
        match option {
            "--language=native" => settings.language = Language::Native,
            "--language=python-subset" => settings.language = Language::PythonSubset,
            "--emit=hir" | "--emit=mir" | "--emit=suspension" | "--emit=http" | "--emit=http-timer" => settings.emit = Some(option[7..].into()),
            "--export-receive" => settings.receive_export = Some(
                args.next().and_then(|arg| arg.into_string().ok())
                    .ok_or("--export-receive requires a function name")?,
            ),
            "-o" => settings.output = Some(PathBuf::from(args.next().ok_or("-o requires a path")?)),
            "--test-runtime-bridge" => {
                settings.bridge = Some(PathBuf::from(
                    args.next()
                        .ok_or("--test-runtime-bridge requires an archive path")?,
                ))
            }
            "-O0" => settings.optimize = false,
            "-O2" => settings.optimize = true,
            _ => return Err(format!("unknown option {option}; see --help")),
        }
    }
    if settings.emit.is_some() && settings.command != "inspect" {
        return Err("--emit selects inspect output".into());
    }
    if settings.output.is_some() && settings.command != "build" {
        return Err("-o is a build option".into());
    }
    if settings.receive_export.is_some() && settings.command != "build" {
        return Err("--export-receive is a build option".into());
    }
    Ok(Some(settings))
}

fn main() -> std::process::ExitCode {
    match execute() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn execute() -> Result<(), String> {
    use std::time::Instant;

    let mut command = std::env::args_os().skip(1);
    if let Some(operation) = command.next() {
        if operation == "inspect-service" {
            return inspect_service(command);
        }
        if operation == "bind-service" {
            return bind_service(command);
        }
        #[cfg(feature = "llvm")]
        if operation == "emit-service" {
            let path = command.next().map(std::path::PathBuf::from)
                .ok_or("usage: pyrustc-native emit-service DIRECTORY [-O0]")?;
            let optimized = match command.next().as_deref().and_then(std::ffi::OsStr::to_str) {
                Some("-O0") => false,
                Some("-O2") | None => true,
                _ => return Err("usage: pyrustc-native emit-service DIRECTORY [-O0]".into()),
            };
            let sanitize_address = match command.next().as_deref().and_then(std::ffi::OsStr::to_str) {
                Some("--asan") => true,
                None => false,
                _ => return Err("usage: pyrustc-native emit-service DIRECTORY [-O0] [--asan]".into()),
            };
            if command.next().is_some() || !path.is_dir() {
                return Err("emit-service requires an existing output directory".into());
            }
            let service = pyrustc_native::hir::service::Service::read(std::io::stdin().lock())?;
            return pyrustc_native::backend::service_entry::emit_service(&service, &path, optimized, sanitize_address);
        }
        if operation == "inspect-service-state" {
            if command.next().is_some() {
                return Err("usage: pyrustc-native inspect-service-state".into());
            }
            let service = pyrustc_native::hir::service::Service::read(std::io::stdin().lock())?;
            let state = mir::service::state::lower(&service)?;
            let report = serde_json::json!({
                "module_class": state.module_class,
                "application_class": state.application_class,
                "verified": format!("{:#?}", state.verified),
            });
            return serde_json::to_writer(std::io::stdout().lock(), &report).map_err(|error| error.to_string());
        }
        #[cfg(all(feature = "service-proof", target_os = "linux"))]
        if operation == "service-probe" {
            return service_probe::run(command);
        }
        #[cfg(all(feature = "service-proof", target_os = "linux"))]
        if operation == "service-multi-probe" {
            return service_probe::run_routes(command);
        }
    }
    let Some(args) = parse()? else {
        return Ok(());
    };
    let source = std::fs::read_to_string(&args.path)
        .map_err(|error| format!("{}: {error}", args.path.display()))?;
    let path = args.path.to_string_lossy();
    let start = Instant::now();
    let (hir, sources) = analyze_project(
        &args.path,
        source,
        CompileOptions {
            language: args.language,
            bridge_probe: args.bridge.is_some(),
        },
    )?;
    let hir_us = start.elapsed().as_micros();
    let hir_dump = if args.emit.as_deref() == Some("hir") || args.command == "build" {
        Some(format!("{hir:#?}\n"))
    } else {
        None
    };
    let start = Instant::now();
    let verified = mir::lower(hir).map_err(|error| sources.locate(error))?;
    if args.command == "build" && verified.has_http_host_await() {
        return Err("E1772 HTTP host awaits require inspect --emit=http and an HTTP transport host".into());
    }
    #[cfg(feature = "llvm")]
    let receive_ir = args.receive_export.as_deref()
        .map(|name| pyrustc_native::backend::external_receive::emit(&verified, name))
        .transpose()?;
    #[cfg(feature = "llvm")]
    let receive_file = args.output.clone().unwrap_or_else(|| args.path.with_extension(""))
        .with_extension("receive.ll");
    let mir_us = start.elapsed().as_micros();
    match args.command.as_str() {
        "check" => println!(
            "verified {path} [{}; Python 3.14 reference]",
            verified.language().name()
        ),
        "inspect" => {
            if args.emit.as_deref() == Some("http") {
                print!("{}", verified.emit_http_host()?);
            } else if args.emit.as_deref() == Some("http-timer") {
                print!("{}", verified.emit_http_timer()?);
            } else if args.emit.as_deref() == Some("suspension") {
                print!("{}", verified.suspension_layouts());
            } else if let Some(dump) = hir_dump {
                print!("{dump}");
            } else {
                println!("{verified:#?}");
            }
        }
        "build" => build(
            args,
            &sources,
            &verified,
            hir_dump.as_deref().unwrap(),
            (hir_us, mir_us),
        )?,
        _ => unreachable!(),
    }
    #[cfg(feature = "llvm")]
    if let Some(ir) = receive_ir {
        std::fs::write(&receive_file, ir).map_err(|error| format!("{}: {error}", receive_file.display()))?;
    }
    Ok(())
}

fn inspect_service(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<(), String> {
    let proof = match args.next() {
        None => None,
        Some(option) if option == "--leaf" || option == "--records" => Some((option, args.next()
            .and_then(|index| index.to_str()?.parse::<usize>().ok())
            .ok_or("expected a zero-based route index")?)),
        Some(_) => return Err("usage: pyrustc-native inspect-service [--leaf INDEX | --records INDEX]".into()),
    };
    if args.next().is_some() {
        return Err("usage: pyrustc-native inspect-service [--leaf INDEX | --records INDEX]".into());
    }
    let service = pyrustc_native::hir::service::Service::read(std::io::stdin().lock())?;
    let control_flow = mir::service::lower(&service)?;
    let (verified_leaf, verified_records) = match proof {
        Some((option, index)) if option == "--leaf" => (
            Some(format!("{:#?}", mir::service::lower_scalar_leaf(&service, index)?)), None,
        ),
        Some((_, index)) => (
            None, Some(format!("{:#?}", mir::service::lower_body_materializers(&service, index)?)),
        ),
        None => (None, None),
    };
    let result = serde_json::json!({
        "hir": service,
        "control_flow": control_flow,
        "verified_leaf": verified_leaf,
        "verified_records": verified_records,
    });
    serde_json::to_writer(std::io::stdout().lock(), &result).map_err(|error| error.to_string())
}

fn bind_service(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<(), String> {
    use pyrustc_native::hir::service::Service;
    use pyrustc_native::mir::service::binding::Request;
    use serde::Deserialize;
    use serde_json::json;

    let route = args.next().and_then(|value| value.to_str()?.parse::<usize>().ok())
        .ok_or("usage: pyrustc-native bind-service INDEX")?;
    if args.next().is_some() {
        return Err("usage: pyrustc-native bind-service INDEX".into());
    }
    let mut input = serde_json::Deserializer::from_reader(std::io::stdin().lock());
    let service = Service::deserialize(&mut input).map_err(|error| error.to_string())?;
    service.check_references()?;
    let control_flow = mir::service::lower(&service)?;
    let requests = Vec::<Request>::deserialize(&mut input).map_err(|error| error.to_string())?;
    input.end().map_err(|error| error.to_string())?;
    let results = requests.iter().map(|request| match control_flow.bind_request(route, request.view()) {
        Ok(bound) => Ok(json!({"arguments": bound.slots().collect::<Vec<_>>()})),
        Err(error) => Ok(json!({"response": error.response()?, "rejection": error})),
    }).collect::<Result<Vec<_>, String>>()?;
    serde_json::to_writer(std::io::stdout().lock(), &results).map_err(|error| error.to_string())
}

#[cfg(not(feature = "llvm"))]
fn build(_: Args, _: &ProjectSources, _: &mir::VerifiedMir, _: &str, _: (u128, u128)) -> Result<(), String> {
    Err("this compiler was built without the LLVM backend".into())
}

#[cfg(feature = "llvm")]
fn build(
    args: Args,
    sources: &ProjectSources,
    verified: &mir::VerifiedMir,
    hir: &str,
    (hir_us, mir_us): (u128, u128),
) -> Result<(), String> {
    use std::{ffi::OsString, fs, path::Path, process::Command, time::Instant};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let output = args.output.unwrap_or_else(|| args.path.with_extension(""));
    let overwrite_dependency = fs::canonicalize(&output).ok().is_some_and(|path| {
        sources.origins.iter().skip(1).any(|origin| Path::new(&origin.path) == path)
    });
    if output == args.path
        || output.exists() && fs::canonicalize(&output).ok() == fs::canonicalize(&args.path).ok()
        || overwrite_dependency
    {
        return Err("output cannot replace the Python source".into());
    }
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let tmp = Scratch(
        (0..100)
            .find_map(|index| {
                let path = parent.join(format!(".pyrustc-native-{}-{index}", std::process::id()));
                fs::create_dir(&path).ok().map(|_| path)
            })
            .ok_or("cannot create build directory")?,
    );
    let object = tmp.0.join("app.o");
    let assembly = tmp.0.join("app.s");
    let executable = tmp.0.join("app");
    let map = tmp.0.join("app.map");
    let needed = verified
        .runtime_services()
        .contains(&mir::RuntimeService::CompatBridgeV1);
    let runtime = if needed {
        Some(
            args.bridge
                .as_ref()
                .ok_or("bridge fixture requires a prebuilt V159 archive")?,
        )
    } else {
        None
    };
    let start = Instant::now();
    let emit = pyrustc_native::backend::emit_project(
        verified,
        &sources.combined,
        &args.path.to_string_lossy(),
        sources.origins.get(1..).unwrap_or_default(),
        args.optimize,
        &object,
        &assembly,
    )?;
    let llvm_us = start.elapsed().as_micros();
    let mut command = Command::new("cc");
    let mut map_option = OsString::from("-Wl,-Map,");
    map_option.push(&map);
    command
        .args(["-pie", "-Wl,--fatal-warnings", "-Wl,--gc-sections"])
        .arg(map_option)
        .arg("-o")
        .arg(&executable)
        .arg(&object);
    if let Some(archive) = runtime {
        command
            .arg(archive)
            .args(["-ldl", "-lpthread", "-lm", "-lrt", "-lutil"]);
    }
    let string_object = tmp.0.join("native-string.o");
    if emit.string_support {
        let support = if emit.explicit_error_message {
            pyrustc_native::backend::error_string_support_object(emit.ref_list_support)
        } else if emit.ref_list_support {
            pyrustc_native::backend::ref_string_support_object()
        } else {
            pyrustc_native::backend::string_support_object()
        };
        fs::write(&string_object, support).map_err(|e| e.to_string())?;
        command.arg(&string_object);
    }
    let list_object = tmp.0.join("native-list.o");
    if emit.list_support {
        fs::write(&list_object, pyrustc_native::backend::list_support_object())
            .map_err(|error| error.to_string())?;
        command.arg(&list_object);
    }
    let json_syntax_object = tmp.0.join("native-json_syntax.o");
    if emit.json_syntax_support {
        fs::write(&json_syntax_object, pyrustc_native::backend::json_syntax_support_object())
            .map_err(|error| error.to_string())?;
        command.arg(&json_syntax_object);
    }
    let bytes_object = tmp.0.join("native-bytes.o");
    if emit.bytes_support {
        fs::write(&bytes_object, pyrustc_native::backend::bytes_support_object())
            .map_err(|error| error.to_string())?;
        command.arg(&bytes_object);
    }
    let io_object = tmp.0.join("native-io.o");
    if emit.io_support {
        fs::write(&io_object, pyrustc_native::backend::io_support_object())
            .map_err(|error| error.to_string())?;
        command.arg(&io_object);
    }
    let reactor_object = tmp.0.join("native-io_reactor.o");
    if emit.io_reactor {
        fs::write(&reactor_object, pyrustc_native::backend::io_reactor_object())
            .map_err(|error| error.to_string())?;
        command.arg(&reactor_object);
    }
    let task_object = tmp.0.join("native-io_task.o");
    if emit.io_task {
        fs::write(&task_object, pyrustc_native::backend::io_task_object())
            .map_err(|error| error.to_string())?;
        command.arg(&task_object);
    }
    let json_output_object = tmp.0.join("native-json_scalar_output.o");
    if emit.json_scalar_output_support {
        fs::write(&json_output_object, pyrustc_native::backend::json_scalar_output_support_object())
            .map_err(|error| error.to_string())?;
        command.arg(&json_output_object);
    }
    if emit.record_list_support {
        let object = tmp.0.join("native-record_list.o");
        fs::write(&object, pyrustc_native::backend::record_list_support_object())
            .map_err(|error| error.to_string())?;
        command.arg(object);
    }
    let dict_object = tmp.0.join("native-dict.o");
    let ref_list_object = tmp.0.join("native-ref_list.o");
    if emit.ref_list_support {
        let support = if emit.strrefdict_support || emit.string_field_support {
            pyrustc_native::backend::ref_elements_support_object()
        } else {
            pyrustc_native::backend::ref_list_support_object()
        };
        fs::write(&ref_list_object, support)
            .map_err(|error| error.to_string())?;
        command.arg(&ref_list_object);
    }
    if emit.dict_support {
        fs::write(&dict_object, pyrustc_native::backend::dict_support_object())
            .map_err(|error| error.to_string())?;
        command.arg(&dict_object);
    }
    let strdict_object = tmp.0.join("native-strdict.o");
    if emit.strdict_support {
        fs::write(&strdict_object, pyrustc_native::backend::strdict_support_object())
            .map_err(|error| error.to_string())?;
        command.arg(&strdict_object);
    }
    let strrefdict_object = tmp.0.join("native-strrefdict.o");
    if emit.strrefdict_support {
        fs::write(&strrefdict_object, pyrustc_native::backend::strrefdict_support_object(emit.packed_dict_values))
            .map_err(|error| error.to_string())?;
        command.arg(&strrefdict_object);
    }
    let record_dict_objects = [
        (emit.record_dict_support, false, ".record_dict.o"),
        (emit.strrecord_dict_support, true, ".strrecord_dict.o"),
    ];
    for (needed, string, extension) in record_dict_objects {
        if needed {
            let object = tmp.0.join(format!("native{extension}"));
            fs::write(&object, pyrustc_native::backend::record_dict_support_object(string,
                emit.strrecord_dict_hash_memo, emit.compound_record_dict_support))
                .map_err(|error| error.to_string())?;
            command.arg(object);
        }
    }
    let start = Instant::now();
    let result = command
        .output()
        .map_err(|error| format!("cannot start C linker: {error}"))?;
    let link_us = start.elapsed().as_micros();
    if !result.status.success() {
        return Err(format!(
            "C link failed: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }

    let companion = |extension: &str| {
        let mut name = output.as_os_str().to_os_string();
        name.push(extension);
        PathBuf::from(name)
    };
    let mut metadata = serde_json::json!({
        "compiler": env!("CARGO_PKG_VERSION"), "source": args.path,
        "language": args.language.name(), "python_reference": "3.14.8",
        "target": "x86_64-unknown-linux-gnu", "llvm": "19.1.7", "llvm_sys": "191.1.2",
        "optimization": if args.optimize { "O2" } else { "O0" },
        "stage_wall_us": {"parse_hir": hir_us, "lower_verify_mir": mir_us, "llvm_codegen": llvm_us, "link": link_us},
        "analysis": {
            "function_visits": verified.analysis().function_visits,
            "block_visits": verified.analysis().block_visits,
            "widenings": verified.analysis().widenings,
            "budget_exhausted": verified.analysis().budget_exhausted,
            "range_obligations": verified.analysis().range_obligations,
            "proved_obligations": verified.analysis().proved_obligations,
            "eliminated_overflow_checks": verified.analysis().eliminated_overflow_checks,
            "eliminated_call_checks": verified.analysis().eliminated_call_checks,
        },
        "runtime_services": if needed { vec!["CompatBridge@1 (test fixture)"] } else { vec![] },
        "record_layouts": emit.layouts.iter().map(|layout| serde_json::json!({
            "size": layout.size, "alignment": layout.alignment, "field_offsets": layout.field_offsets
        })).collect::<Vec<_>>(),
        "bridge_archive": runtime,
        "native_string_support": emit.string_support,
        "native_list_support": emit.list_support,
        "native_reference_list_support": emit.ref_list_support,
        "native_reference_list_element_stride": emit.ref_list_element_stride,
        "native_reference_list_layouts": emit.ref_list_layouts,
        "list_layout": emit.list_layout.as_ref().map(|layout| serde_json::json!({
            "size": layout.size, "alignment": layout.alignment, "field_offsets": layout.field_offsets
        })),
        "native_dict_support": emit.dict_support,
        "native_string_dict_support": emit.strdict_support,
        "native_reference_dict_support": emit.strrefdict_support,
        "native_reference_dict_entry_stride": emit.strrefdict_support.then_some(if emit.packed_dict_values { 48 } else { 64 }),
        "dict_layout": emit.dict_layout.as_ref().map(|layout| serde_json::json!({
            "size": layout.size, "alignment": layout.alignment, "field_offsets": layout.field_offsets
        })),
    });
    if sources.origins.len() > 1 {
        metadata["project_sources"] = serde_json::json!(sources.origins.iter()
            .map(|origin| serde_json::json!({"path": &origin.path, "sha256": &origin.sha256}))
            .collect::<Vec<_>>());
    }
    if emit.record_dict_support {
        metadata["native_record_dict_entry_stride"] = serde_json::json!(16);
    }
    if emit.strrecord_dict_support {
        metadata["native_string_record_dict_entry_stride"] = serde_json::json!(32);
        metadata["native_string_record_dict_hash_memo"] = serde_json::json!(emit.strrecord_dict_hash_memo);
    }
    metadata.sort_all_objects();
    for (extension, content) in [
        (".hir", hir.to_owned()),
        (".mir", format!("{verified:#?}\n")),
        (".ll", emit.llvm),
        (".opt.ll", emit.optimized_llvm),
        (".json", format!("{metadata:#}\n")),
    ] {
        fs::write(companion(extension), content).map_err(|error| error.to_string())?;
    }
    for (extension, file) in [(".o", object), (".s", assembly), (".map", map)] {
        fs::rename(file, companion(extension)).map_err(|error| error.to_string())?;
    }
    if emit.string_support {
        fs::rename(string_object, companion(".string.o")).map_err(|error| error.to_string())?;
    }
    if emit.list_support {
        fs::rename(list_object, companion(".list.o")).map_err(|error| error.to_string())?;
    }
    if emit.json_syntax_support {
        fs::rename(json_syntax_object, companion(".json_syntax.o")).map_err(|error| error.to_string())?;
    }
    if emit.bytes_support {
        fs::rename(bytes_object, companion(".bytes.o")).map_err(|error| error.to_string())?;
    }
    if emit.io_support {
        fs::rename(io_object, companion(".io.o")).map_err(|error| error.to_string())?;
    }
    if emit.io_reactor {
        fs::rename(reactor_object, companion(".io_reactor.o")).map_err(|error| error.to_string())?;
    }
    if emit.io_task {
        fs::rename(task_object, companion(".io_task.o")).map_err(|error| error.to_string())?;
    }
    if emit.json_scalar_output_support {
        fs::rename(json_output_object, companion(".json_scalar_output.o")).map_err(|error| error.to_string())?;
    }
    if emit.ref_list_support {
        fs::rename(ref_list_object, companion(".ref_list.o")).map_err(|error| error.to_string())?;
    }
    if emit.dict_support {
        fs::rename(dict_object, companion(".dict.o")).map_err(|error| error.to_string())?;
    }
    if emit.strdict_support {
        fs::rename(strdict_object, companion(".strdict.o")).map_err(|error| error.to_string())?;
    }
    if emit.strrefdict_support {
        fs::rename(strrefdict_object, companion(".strrefdict.o")).map_err(|error| error.to_string())?;
    }
    for (needed, _, extension) in record_dict_objects {
        if needed {
            fs::rename(tmp.0.join(format!("native{extension}")), companion(extension))
                .map_err(|error| error.to_string())?;
        }
    }
    fs::rename(executable, &output).map_err(|error| error.to_string())?;
    println!(
        "{} [{}; LLVM 19.1.7]",
        output.display(),
        args.language.name()
    );
    Ok(())
}
