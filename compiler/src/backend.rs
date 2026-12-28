use crate::ast_builder as b;
use crate::frontend::Program;
use crate::types::Type;
use rustc_ast::ast as r;
use rustc_driver::{Callbacks, Compilation};
use rustc_interface::interface;
use rustc_session::config::Input;
use rustc_span::{BytePos, DUMMY_SP, FileName, Span};
use rustpython_parser::ast::{self as p, Ranged};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod arithmetic;
mod ast_metrics;
mod asyncs;
mod calls;
mod classes;
mod compat_batches;
mod containers;
mod except;
mod exception_objects;
mod exception_reflection;
mod functions;
mod generators;
mod imports;
mod join_reads;
mod modules_init;
mod owned_maps;
mod ownership_calls;
mod sdk;
mod semantic;
mod source;
mod strings;
mod threads;

pub struct BuildOptions {
    pub output: PathBuf,
    pub optimize: bool,
    pub emit: Option<String>,
    pub target: Option<String>,
}

pub fn compile(program: Program, options: BuildOptions) -> Result<(), String> {
    compile_impl(program, None, options)
}

pub fn compile_compat(
    program: crate::compat_codegen::CompatProgram,
    options: BuildOptions,
) -> Result<(), String> {
    // Reuse the driver/link configuration without analyzing untyped source as
    // strict Python or changing strict's type contract.
    let skeleton = crate::frontend::analyze("pass\n", &program.filename).map_err(|errors| {
        errors
            .into_iter()
            .map(|error| error.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    compile_impl(skeleton, Some(program), options)
}

fn compile_impl(
    program: Program,
    compat: Option<crate::compat_codegen::CompatProgram>,
    options: BuildOptions,
) -> Result<(), String> {
    let trace_phases = std::env::var_os("PYRUSTC_TRACE_PHASES").is_some();
    let started = std::time::Instant::now();
    let compiler_path = std::env::current_exe().map_err(|error| error.to_string())?;
    let profile_directory = compiler_path
        .parent()
        .ok_or("compiler directory is unavailable")?;
    let target = crate::platform::resolve_target(options.target.as_deref())?;
    let runtime_directory = if target == crate::platform::host_target() {
        profile_directory.to_path_buf()
    } else {
        profile_directory
            .parent()
            .ok_or("target directory is unavailable")?
            .join(target)
            .join(
                profile_directory
                    .file_name()
                    .ok_or("profile name is unavailable")?,
            )
    };
    if std::env::var_os("PYRUSTC_PREBUILT_ONLY").is_some() && !program.sdk.crates.is_empty() {
        return Err("E1801 Unsupported SDK crate: packaged builds require prebuilt runtimes".into());
    }
    let sdk_artifacts = build_sdk_crates(
        &program.sdk,
        target,
        profile_directory
            .file_name()
            .is_some_and(|name| name == "release"),
    )?;
    let artifact_lookup_started = std::time::Instant::now();
    let (default_runtime, dependency_directories) = find_runtime(&runtime_directory, target)?;
    let runtime = sdk_artifacts.runtime.clone().unwrap_or(default_runtime);
    if !runtime_matches(&runtime, target) {
        return Err(format!(
            "SDK runtime is incompatible with this compiler; rebuild the compiler and SDK together ({})",
            runtime.display()
        ));
    }
    let sysroot = find_sysroot()?;
    if let Some(parent) = options.output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
    }
    let mut arguments = vec![
        "pyrustc".to_owned(),
        "pyrustc-input.py".to_owned(),
        "--crate-name=pyrustc_app".to_owned(),
        "--edition=2024".to_owned(),
        "--sysroot".to_owned(),
        sysroot.display().to_string(),
        "--extern".to_owned(),
        format!("pyrustc_runtime={}", runtime.display()),
        "-Zunstable-options".to_owned(),
        "-Coverflow-checks=yes".to_owned(),
        "-Aunused_mut".to_owned(),
        "-Aunused_variables".to_owned(),
        "-Aunused_assignments".to_owned(),
        "-Aunused_must_use".to_owned(),
        "-Aunused_features".to_owned(),
        "-Aunreachable_code".to_owned(),
        "-Anon_snake_case".to_owned(),
        "-Anon_camel_case_types".to_owned(),
        "-Adead_code".to_owned(),
        "-o".to_owned(),
        options.output.display().to_string(),
    ];
    if !program.generator_functions.is_empty() {
        arguments.push(
            "-Zcrate-attr=feature(coroutines,coroutine_trait,stmt_expr_attributes)".to_owned(),
        );
    }
    arguments.push(format!("--target={target}"));
    if let Some(linker) = crate::platform::linker(&sysroot, target) {
        arguments.push(format!("-Clinker={}", linker.display()));
    }
    if target == "x86_64-pc-windows-msvc" {
        arguments.extend([
            "-Clinker-flavor=msvc-lld".to_owned(),
            "-Ctarget-feature=+crt-static".to_owned(),
            "-Clink-arg=/ignore:4099".to_owned(),
        ]);
        for directory in msvc_library_directories(profile_directory)? {
            arguments.push("-L".to_owned());
            arguments.push(format!("native={}", directory.display()));
        }
    } else if target == "x86_64-pc-windows-gnu" {
        arguments.extend([
            "-Clinker-flavor=gnu-lld".to_owned(),
            "-Clink-self-contained=yes".to_owned(),
        ]);
    } else if target == crate::platform::LINUX_GNU {
        // rustc's native GNU target uses the host cc driver to find glibc and
        // startup objects. Do not apply Windows self-contained linker options.
    } else {
        return Err(format!("unsupported target {target}"));
    }
    let runtime_metadata = runtime.with_extension("rmeta");
    if runtime_metadata.is_file() {
        arguments.push("--extern".to_owned());
        arguments.push(format!("pyrustc_runtime={}", runtime_metadata.display()));
    }
    for directory in dependency_directories {
        arguments.push("-L".to_owned());
        arguments.push(format!("dependency={}", directory.display()));
    }
    if let Some(compat_program) = &compat {
        // Source-level calls also use native Rust frames. On Windows, reserve
        // the same 8 MiB commonly available on a Linux process's main thread.
        // The loader commits stack pages only as they are used.
        match target {
            "x86_64-pc-windows-gnu" => arguments.push("-Clink-arg=--stack=8388608".into()),
            "x86_64-pc-windows-msvc" => arguments.push("-Clink-arg=/STACK:8388608".into()),
            _ => {}
        }
        let (library, directories) = find_compat_runtime(&runtime_directory, target)?;
        arguments.extend([
            "--extern".to_owned(),
            format!("pyrustc_web_compat_runtime={}", library.display()),
        ]);
        let metadata = library.with_extension("rmeta");
        if metadata.is_file() {
            arguments.extend([
                "--extern".to_owned(),
                format!("pyrustc_web_compat_runtime={}", metadata.display()),
            ]);
        }
        for directory in directories {
            arguments.extend([
                "-L".to_owned(),
                format!("dependency={}", directory.display()),
            ]);
        }
        if compat_program.graph.as_ref().is_some_and(|graph| {
            graph.modules.iter().any(|module| {
                module.native_provider == Some(crate::compat_imports::NativeProvider::CompatWeb)
            })
        }) {
            let (library, directories) = find_compat_library(
                &runtime_directory,
                target,
                "libpyrustc_web_compat_server-",
                &format!(
                    "pyrustc-compat-server-abi/{}/target/{target}/end",
                    pyrustc_web_compat_server::ABI_FINGERPRINT
                ),
                "compat-native HTTP server",
            )?;
            arguments.extend([
                "--extern".to_owned(),
                format!("pyrustc_web_compat_server={}", library.display()),
            ]);
            let metadata = library.with_extension("rmeta");
            if metadata.is_file() {
                arguments.extend([
                    "--extern".to_owned(),
                    format!("pyrustc_web_compat_server={}", metadata.display()),
                ]);
            }
            for directory in directories {
                arguments.extend([
                    "-L".to_owned(),
                    format!("dependency={}", directory.display()),
                ]);
            }
        }
    }
    if trace_phases {
        eprintln!(
            "pyrustc-phase artifact-lookup {:.3}s",
            artifact_lookup_started.elapsed().as_secs_f64()
        );
    }
    for (name, library, directories) in sdk_artifacts.libraries {
        arguments.extend([
            "--extern".to_owned(),
            format!("{name}={}", library.display()),
        ]);
        let metadata = library.with_extension("rmeta");
        if metadata.is_file() {
            arguments.extend([
                "--extern".to_owned(),
                format!("{name}={}", metadata.display()),
            ]);
        }
        for directory in directories {
            arguments.extend([
                "-L".to_owned(),
                format!("dependency={}", directory.display()),
            ]);
        }
    }
    if options.optimize {
        arguments.push("-O".to_owned());
    }
    let metadata_only = options.emit.as_deref() == Some("metadata");
    if let Some(emit) = options.emit {
        arguments.push(format!("--emit={emit}"));
    }
    let mut batch_receipt = None;
    let emission = if let Some(project) = &compat {
        if let Some(batch_size) = compat_batches::batch_size(project)? {
            let prepared = compat_batches::prepare(project, batch_size, &arguments, target, options.optimize, metadata_only, trace_phases)?;
            arguments.extend(prepared.arguments);
            batch_receipt = Some(prepared.receipt);
            prepared.emission
        } else { crate::compat_codegen::ProjectEmission::Entire }
    } else { crate::compat_codegen::ProjectEmission::Entire };
    if trace_phases {
        arguments.push("-Ztime-passes".to_owned());
        eprintln!("pyrustc-phase driver-start {:.3}s", started.elapsed().as_secs_f64());
    }
    let callbacks = PythonCompiler {
        program,
        compat,
        lowering_error: None,
        trace_phases,
        started,
        emission,
    };
    let result=run_compiler(&arguments, callbacks);
    if let Some(receipt)=batch_receipt {
        compat_batches::finish(&receipt,&options.output,&result,trace_phases)?;
    }
    result
}

fn run_compiler(arguments: &[String], mut callbacks: PythonCompiler) -> Result<(),String> {
    let result = rustc_driver::catch_fatal_errors(|| {
        rustc_driver::compiler_entrypoint(arguments, &mut callbacks);
    });
    if let Some(error) = callbacks.lowering_error {
        return Err(error);
    }
    result.map_err(|_| "native compilation failed".to_owned())
}

fn msvc_library_directories(profile_directory: &Path) -> Result<Vec<PathBuf>, String> {
    let root = std::env::var_os("PYRUSTC_MSVC_SDK")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            profile_directory
                .parent()
                .unwrap_or(profile_directory)
                .join("toolchain/msvc-winsysroot")
        });
    let compiler = latest_version_directory(&root.join("VC/Tools/MSVC"))?;
    let sdk = latest_version_directory(&root.join("Windows Kits/10/Lib"))?;
    let libraries = vec![
        compiler.join("lib/x64"),
        sdk.join("ucrt/x64"),
        sdk.join("um/x64"),
    ];
    for directory in &libraries {
        if !directory.is_dir() {
            return Err(format!(
                "MSVC libraries are missing at {}",
                directory.display()
            ));
        }
    }
    Ok(libraries)
}

struct SdkArtifacts {
    libraries: Vec<(String, PathBuf, Vec<PathBuf>)>,
    runtime: Option<PathBuf>,
}

fn build_sdk_crates(
    registry: &crate::sdk::Registry,
    target: &str,
    release: bool,
) -> Result<SdkArtifacts, String> {
    let mut libraries = Vec::new();
    let mut sdk_runtime = None;
    let cargo = crate::platform::rustup_proxy("cargo");
    let toolchain = format!("+{}", crate::platform::host_toolchain());
    for info in registry.crates.values() {
        let mut command = std::process::Command::new(&cargo);
        command
            .args([toolchain.as_str(), "build", "--locked", "--manifest-path"])
            .arg(&info.manifest)
            .args([
                "--package",
                &info.package,
                "--message-format=json-render-diagnostics",
            ]);
        if release {
            command.arg("--release");
        }
        if target != crate::platform::host_target() {
            command.args(["--target", target]);
        }
        let output = command
            .output()
            .map_err(|error| format!("cannot build SDK crate {}: {error}", info.name))?;
        let mut library = None;
        let mut directories = BTreeSet::new();
        let mut diagnostics = String::new();
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let Ok(message) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if message["reason"] == "compiler-message" {
                if let Some(rendered) = message["message"]["rendered"].as_str() {
                    diagnostics.push_str(rendered);
                }
            }
            if message["reason"] != "compiler-artifact" {
                continue;
            }
            if let Some(files) = message["filenames"].as_array() {
                for filename in files.iter().filter_map(|file| file.as_str()) {
                    let path = PathBuf::from(filename);
                    // Proc-macro dependencies have host shared-library
                    // artifacts. Their directories are needed when rustc
                    // loads transitive metadata from a native SDK rlib.
                    if path.extension().is_some_and(|extension| {
                        matches!(extension.to_str(), Some("dll" | "so" | "dylib"))
                    }) {
                        if let Some(parent) = path.parent() {
                            directories.insert(parent.to_path_buf());
                        }
                    }
                    if path
                        .extension()
                        .is_some_and(|extension| extension == "rlib" || extension == "rmeta")
                    {
                        if let Some(parent) = path.parent() {
                            directories.insert(parent.to_path_buf());
                        }
                        if message["target"]["name"] == "pyrustc_runtime"
                            && path
                                .extension()
                                .is_some_and(|extension| extension == "rlib")
                        {
                            let exact =
                                std::fs::canonicalize(&path).map_err(|error| error.to_string())?;
                            if sdk_runtime
                                .as_ref()
                                .is_some_and(|previous| previous != &exact)
                            {
                                return Err("SDK crates were built against different runtime artifacts; use one pinned runtime dependency and build configuration".into());
                            }
                            sdk_runtime = Some(exact);
                        }
                        if message["target"]["name"].as_str() == Some(&info.name)
                            && path
                                .extension()
                                .is_some_and(|extension| extension == "rlib")
                        {
                            library = Some(path);
                        }
                    }
                }
            }
        }
        if !output.status.success() {
            return Err(format!(
                "SDK crate {} failed to build:\n{}{}",
                info.name,
                diagnostics,
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        let library = library.ok_or_else(|| {
            format!(
                "SDK crate {} did not produce an rlib; declare a Rust library target",
                info.name
            )
        })?;
        libraries.push((
            info.name.clone(),
            library,
            directories.into_iter().collect(),
        ));
    }
    Ok(SdkArtifacts {
        libraries,
        runtime: sdk_runtime,
    })
}

fn latest_version_directory(root: &Path) -> Result<PathBuf, String> {
    let mut versions = std::fs::read_dir(root)
        .map_err(|error| {
            format!(
                "{}: {error}; set PYRUSTC_MSVC_SDK to a prepared Windows SDK",
                root.display()
            )
        })?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect::<Vec<_>>();
    versions.sort_by_key(|path| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .split('.')
            .map(|part| part.parse::<u32>().unwrap_or(0))
            .collect::<Vec<_>>()
    });
    versions
        .pop()
        .ok_or_else(|| format!("no SDK version found at {}", root.display()))
}

const ARTIFACT_SCAN_BYTES: usize = 64 * 1024;

fn artifact_has_marker(path: &Path, marker: &str) -> bool {
    use std::io::{ErrorKind, Read};

    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let finder = memchr::memmem::Finder::new(marker.as_bytes());
    let overlap = marker.len().saturating_sub(1);
    let mut buffer = vec![0; ARTIFACT_SCAN_BYTES + overlap];
    let mut kept = 0;
    loop {
        let read = match file.read(&mut buffer[kept..]) {
            Ok(0) => return false,
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return false,
        };
        let filled = kept + read;
        if finder.find(&buffer[..filled]).is_some() {
            return true;
        }
        // A runtime ABI marker can straddle two reads.
        kept = filled.min(overlap);
        buffer.copy_within(filled - kept..filled, 0);
    }
}

fn runtime_matches(path: &Path, target: &str) -> bool {
    let marker = format!(
        "pyrustc-runtime-abi/{}/target/{target}/end",
        pyrustc_runtime::ABI_FINGERPRINT
    );
    artifact_has_marker(path, &marker)
}

fn newest_matching_artifact(
    mut candidates: Vec<PathBuf>,
    matches: impl FnMut(&PathBuf) -> bool,
) -> Option<PathBuf> {
    // Archive reads are more expensive than fetching file metadata. Examine
    // the newest candidates first and stop after validating the selected ABI.
    candidates.sort_by_cached_key(|path| {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
    });
    candidates.into_iter().rev().find(matches)
}

fn artifact_search_subdirectory(entry: &std::fs::DirEntry, path: &Path) -> bool {
    match entry.file_type() {
        Ok(kind) if !kind.is_symlink() => kind.is_dir(),
        _ => path.is_dir(),
    }
}

fn find_runtime(profile_directory: &Path, target: &str) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let mut pending = vec![
        profile_directory.join("deps"),
        profile_directory.join("build"),
        profile_directory.join("lib"),
    ];
    if let Some(directory) = std::env::var_os("PYRUSTC_LIB_DIR") {
        pending.insert(0, PathBuf::from(directory));
    }
    let mut candidates = Vec::new();
    let mut directories = std::collections::BTreeSet::new();
    while let Some(directory) = pending.pop() {
        if !directory.is_dir() {
            continue;
        }
        for entry in std::fs::read_dir(&directory).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            if artifact_search_subdirectory(&entry, &path) {
                pending.push(path);
                continue;
            }
            if path
                .extension()
                .is_some_and(|extension| extension == "rlib")
            {
                directories.insert(directory.clone());
                if path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("libpyrustc_runtime-"))
                {
                    candidates.push(path);
                }
            }
        }
    }
    newest_matching_artifact(candidates, |path| runtime_matches(path, target))
        .map(|runtime| (runtime, directories.into_iter().collect()))
        .ok_or_else(|| format!("matching runtime library for {target} is missing; rebuild the compiler workspace and target runtime together"))
}

fn find_sysroot() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("PYRUSTC_SYSROOT") {
        return Ok(PathBuf::from(path));
    }
    let built = PathBuf::from(env!("PYRUSTC_BUILD_SYSROOT"));
    if built.is_dir() {
        return Ok(built);
    }
    let rustc = crate::platform::rustup_proxy("rustc");
    let toolchain = format!("+{}", crate::platform::host_toolchain());
    let output = std::process::Command::new(rustc)
        .args([toolchain.as_str(), "--print", "sysroot"])
        .output()
        .map_err(|error| format!("cannot locate pinned toolchain: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&output.stdout).trim(),
    ))
}

fn find_compat_runtime(
    profile_directory: &Path,
    target: &str,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let marker = format!(
        "pyrustc-compat-abi/{}/target/{target}/end",
        pyrustc_web_compat_runtime::ABI_FINGERPRINT
    );
    find_compat_library(
        profile_directory,
        target,
        "libpyrustc_web_compat_runtime-",
        &marker,
        "compat-native runtime",
    )
}

fn find_compat_library(
    profile_directory: &Path,
    target: &str,
    prefix: &str,
    marker: &str,
    label: &str,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let mut pending = vec![
        profile_directory.join("deps"),
        profile_directory.join("build"),
        profile_directory.join("lib"),
    ];
    if let Some(directory) = std::env::var_os("PYRUSTC_LIB_DIR") {
        pending.push(PathBuf::from(directory));
    }
    let mut libraries = Vec::new();
    let mut directories = BTreeSet::new();
    while let Some(directory) = pending.pop() {
        if !directory.is_dir() {
            continue;
        }
        for entry in std::fs::read_dir(&directory).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let file = entry.path();
            if artifact_search_subdirectory(&entry, &file) {
                pending.push(file);
                continue;
            }
            if file.extension().is_some_and(|extension| {
                matches!(
                    extension.to_str(),
                    Some("rlib" | "rmeta" | "dll" | "so" | "dylib")
                )
            }) {
                directories.insert(directory.clone());
            }
            if file
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(prefix))
                && file
                    .extension()
                    .is_some_and(|extension| extension == "rlib")
            {
                libraries.push(file);
            }
        }
    }
    newest_matching_artifact(libraries, |file| artifact_has_marker(file, marker))
        .map(|library| (library, directories.into_iter().collect()))
        .ok_or_else(|| format!("matching {label} for {target} is missing; rebuild the compiler and native runtime crates together"))
}

#[cfg(test)]
mod compat_artifact_tests {
    use super::*;
    #[test]
    fn native_server_artifacts_require_matching_prefix_target_and_source_abi() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-artifact-selection-{}-{nonce}",
            std::process::id()
        ));
        let deps = directory.join("deps");
        std::fs::create_dir_all(&deps).unwrap();
        let prefix = "libpyrustc_test_compat_artifact-";
        let marker = "pyrustc-test/current/target/test-target/end";
        std::fs::write(
            deps.join(format!("{prefix}old.rlib")),
            "pyrustc-test/old/target/test-target/end",
        )
        .unwrap();
        std::fs::write(
            deps.join(format!("{prefix}other.rlib")),
            "pyrustc-test/current/target/other-target/end",
        )
        .unwrap();
        std::fs::write(deps.join("libdifferent-current.rlib"), marker).unwrap();
        assert!(
            find_compat_library(&directory, "test-target", prefix, marker, "test server").is_err()
        );
        let current = deps.join(format!("{prefix}current.rlib"));
        let mut split_marker = vec![0; ARTIFACT_SCAN_BYTES - 3];
        split_marker.extend_from_slice(marker.as_bytes());
        std::fs::write(&current, split_marker).unwrap();
        let newest = deps.join(format!("{prefix}wrong-abi.rlib"));
        std::fs::write(&newest, "pyrustc-test/incompatible/target/test-target/end").unwrap();
        for (file, seconds) in [(&current, 100), (&newest, 200)] {
            std::fs::File::options().write(true).open(file).unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
                .unwrap();
        }
        let (selected, search) =
            find_compat_library(&directory, "test-target", prefix, marker, "test server").unwrap();
        assert_eq!(selected, current);
        assert!(search.contains(&deps));
        assert_eq!(directory.parent(), Some(std::env::temp_dir().as_path()));
        std::fs::remove_dir_all(directory).unwrap();
    }
}

struct PythonCompiler {
    program: Program,
    compat: Option<crate::compat_codegen::CompatProgram>,
    lowering_error: Option<String>,
    trace_phases: bool,
    started: std::time::Instant,
    emission: crate::compat_codegen::ProjectEmission,
}

impl Callbacks for PythonCompiler {
    fn config(&mut self, configuration: &mut interface::Config) {
        configuration.input = Input::Str {
            name: FileName::Custom("pyrustc entry".into()),
            input: String::new(),
        };
    }

    fn after_crate_root_parsing(
        &mut self,
        compiler: &interface::Compiler,
        krate: &mut r::Crate,
    ) -> Compilation {
        if self.trace_phases {eprintln!("pyrustc-phase rust-ast-start {:.3}s",self.started.elapsed().as_secs_f64());}
        // Rust nodes own their generated data and all original files have
        // independent SourceMap storage. Release the Python graph when this
        // injection callback returns, before rustc keeps HIR/typeck/MIR too.
        if let Some(program) = self.compat.take() {
            if let Some(graph) = &program.graph {
                let mut bases = BTreeMap::new();
                for module in &graph.modules {
                    if let crate::compat_codegen::ProjectEmission::Modules(ids) = &self.emission {
                        if !ids.contains(&module.id) { continue; }
                    }
                    let file = compiler.sess.source_map().new_source_file(
                        FileName::Real(rustc_span::RealFileName::from_virtual_path(&module.path))
                            .into(),
                        module.source.clone(),
                    );
                    bases.insert(module.id, file.start_pos);
                }
                return match crate::compat_codegen::items_with_sources_emission(&program, &bases, &self.emission) {
                    Ok(items) => {
                        if self.trace_phases {eprintln!("pyrustc-phase rust-ast-done {:.3}s items={}",self.started.elapsed().as_secs_f64(),items.len());}
                        ast_metrics::install(krate, items);
                        Compilation::Continue
                    }
                    Err(error) => {
                        self.lowering_error = Some(error);
                        Compilation::Stop
                    }
                };
            }
            let file = compiler.sess.source_map().new_source_file(
                FileName::Real(rustc_span::RealFileName::from_virtual_path(Path::new(
                    &program.filename,
                )))
                .into(),
                program.source.clone(),
            );
            return match crate::compat_codegen::items(&program, file.start_pos) {
                Ok(items) => {
                    if self.trace_phases {eprintln!("pyrustc-phase rust-ast-done {:.3}s items={}",self.started.elapsed().as_secs_f64(),items.len());}
                    ast_metrics::install(krate, items);
                    Compilation::Continue
                }
                Err(error) => {
                    self.lowering_error = Some(error);
                    Compilation::Stop
                }
            };
        }
        let file = compiler.sess.source_map().new_source_file(
            FileName::Custom("pyrustc combined project".to_owned()).into(),
            self.program.source.clone(),
        );
        let mut original_files = BTreeMap::new();
        if let Some(mapping) = &self.program.source_map {
            for original in mapping.files() {
                let source_file = compiler.sess.source_map().new_source_file(
                    FileName::Real(rustc_span::RealFileName::from_virtual_path(Path::new(
                        &original.filename,
                    )))
                    .into(),
                    original.source.clone(),
                );
                original_files.insert(
                    original.filename.clone(),
                    (source_file.start_pos, original.source.len() as u32),
                );
            }
        }
        let mut defaults = BTreeMap::new();
        for function in module_function_definitions(&self.program.body) {
            let signature = &self.program.functions[function.name.as_str()];
            for argument in function
                .args
                .posonlyargs
                .iter()
                .chain(&function.args.args)
                .chain(&function.args.kwonlyargs)
            {
                if let Some(value) = &argument.default {
                    if let Some((_, ty)) = signature
                        .parameters
                        .iter()
                        .find(|(name, _)| name == argument.def.arg.as_str())
                    {
                        let index = self.program.globals.len() + defaults.len();
                        defaults.insert(
                            (function.name.to_string(), argument.def.arg.to_string()),
                            DefaultArgument {
                                index,
                                ty: ty.clone(),
                                value: *value.clone(),
                            },
                        );
                    }
                }
            }
        }
        let slot_start = self.program.globals.len() + defaults.len();
        let function_slots = self
            .program
            .functions
            .keys()
            .enumerate()
            .map(|(offset, name)| (name.clone(), slot_start + offset))
            .collect::<BTreeMap<_, _>>();
        let flag_start = slot_start + function_slots.len();
        let function_flags = self
            .program
            .functions
            .keys()
            .enumerate()
            .map(|(offset, name)| (name.clone(), flag_start + offset))
            .collect();
        let mut lowering = Lowering {
            program: &self.program,
            base: file.start_pos,
            variables: BTreeMap::new(),
            next_temporary: 0,
            loops: Vec::new(),
            entry_scope: false,
            return_type: Type::None,
            defaults,
            original_files,
            protected_loop_depths: Vec::new(),
            protected_locals: BTreeSet::new(),
            cells: BTreeSet::new(),
            function_slots,
            function_flags,
            attr_id_generator: &compiler.sess.psess.attr_id_generator,
            generator_types: None,
            closure_frame: None,
            owned_lists: BTreeSet::new(),
            owned_list_transfers: BTreeSet::new(),
            owned_maps: BTreeSet::new(),
            nonnegative_subscripts: BTreeSet::new(),
            captured_cells: BTreeSet::new(),
            capture_graph: None,
            capture_parameters: BTreeSet::new(),
            float_identity: crate::ownership::needs_nan_identity(&self.program),
            source_functions: source::function_locations(&self.program),
            stable_functions: crate::stable_functions::report(&self.program),
        };
        match lowering.items() {
            Ok(items) => {
                ast_metrics::install(krate, items);
                Compilation::Continue
            }
            Err(error) => {
                self.lowering_error = Some(error);
                Compilation::Stop
            }
        }
    }
}

#[derive(Clone)]
struct Lowering<'a> {
    program: &'a Program,
    base: BytePos,
    variables: BTreeMap<String, Type>,
    next_temporary: usize,
    loops: Vec<Option<String>>,
    entry_scope: bool,
    return_type: Type,
    defaults: BTreeMap<(String, String), DefaultArgument>,
    original_files: BTreeMap<String, (BytePos, u32)>,
    protected_loop_depths: Vec<usize>,
    protected_locals: BTreeSet<String>,
    cells: BTreeSet<String>,
    function_slots: BTreeMap<String, usize>,
    function_flags: BTreeMap<String, usize>,
    attr_id_generator: &'a rustc_ast::attr::AttrIdGenerator,
    generator_types: Option<(Type, Type, Type)>,
    closure_frame: Option<String>,
    owned_lists: BTreeSet<String>,
    owned_list_transfers: BTreeSet<String>,
    owned_maps: BTreeSet<String>,
    nonnegative_subscripts: BTreeSet<u32>,
    captured_cells: BTreeSet<String>,
    capture_graph: Option<String>,
    capture_parameters: BTreeSet<String>,
    float_identity: bool,
    source_functions: Vec<source::FunctionLocation>,
    stable_functions: BTreeSet<String>,
}

#[derive(Clone)]
struct DefaultArgument {
    index: usize,
    ty: Type,
    value: p::Expr,
}

impl Lowering<'_> {
    fn span(&self, node: &impl Ranged) -> Span {
        if let Some(mapping) = &self.program.source_map {
            if let Some(start) =
                mapping.resolve(self.program.source_offset(u32::from(node.start())))
            {
                if let Some((base, length)) = self.original_files.get(&start.filename) {
                    let end = mapping
                        .resolve(self.program.source_offset(u32::from(node.end())))
                        .filter(|end| end.filename == start.filename)
                        .map(|end| end.offset)
                        .unwrap_or(start.offset + 1);
                    return Span::with_root_ctxt(
                        *base + BytePos(start.offset.min(*length)),
                        *base + BytePos(end.max(start.offset).min(*length)),
                    );
                }
            }
        }
        Span::with_root_ctxt(
            self.base + BytePos(self.program.source_offset(u32::from(node.start()))),
            self.base + BytePos(self.program.source_offset(u32::from(node.end()))),
        )
    }

    fn temporary(&mut self) -> String {
        let name = format!("py_tmp_{}", self.next_temporary);
        self.next_temporary += 1;
        name
    }

    pub(super) fn float_result(&self, value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
        if self.float_identity {
            b::try_expr(
                b::call("pyrustc_runtime::fresh_float", vec![value], span),
                span,
            )
        } else {
            value
        }
    }

    fn error(&self, node: &impl Ranged, message: &str) -> String {
        let offset = self.program.source_offset(u32::from(node.start())) as usize;
        let prefix = &self.program.source[..offset.min(self.program.source.len())];
        let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        let diagnostic = crate::frontend::Diagnostic {
            filename: self.program.filename.clone(),
            offset: offset as u32,
            line,
            column,
            message: message.to_owned(),
        };
        if let Some(mapping) = &self.program.source_map {
            mapping.remap_diagnostic(&diagnostic).to_string()
        } else {
            diagnostic.to_string()
        }
    }

    fn kind(&self, expression: &p::Expr) -> Result<Type, String> {
        self.program
            .expression_type(expression)
            .cloned()
            .ok_or_else(|| self.error(expression, "expression has no checked type"))
    }

    fn native_type(&self, ty: &Type, span: Span) -> Result<Box<r::Ty>, String> {
        let result = match ty {
            Type::Int => b::ty_path("i64", vec![], span),
            Type::Float => b::ty_path("f64", vec![], span),
            Type::Bool => b::ty_path("bool", vec![], span),
            Type::None => Box::new(r::Ty {
                id: r::DUMMY_NODE_ID,
                kind: r::TyKind::Tup(Default::default()),
                span,
            }),
            Type::Str => b::ty_path("String", vec![], span),
            Type::Bytes => b::ty_path("pyrustc_runtime::Bytes", vec![], span),
            Type::Error | Type::ExceptionClass(_) => {
                b::ty_path("pyrustc_runtime::PyError", vec![], span)
            }
            Type::ErrorType => b::ty_path("pyrustc_runtime::ExceptionType", vec![], span),
            Type::Traceback => b::ty_path("pyrustc_runtime::Traceback", vec![], span),
            Type::ModuleState => b::ty_path("pyrustc_runtime::ModuleState", vec![], span),
            Type::ModuleEpoch => b::ty_path("pyrustc_runtime::ModuleEpoch", vec![], span),
            Type::Native { rust_path, .. } => b::ty_path(rust_path, vec![], span),
            Type::List(item) => b::ty_path(
                "pyrustc_runtime::List",
                vec![self.native_type(item, span)?],
                span,
            ),
            Type::Dict(key, value) => b::ty_path(
                "pyrustc_runtime::Dict",
                vec![self.native_type(key, span)?, self.native_type(value, span)?],
                span,
            ),
            Type::DictView(_, item) => b::ty_path(
                "pyrustc_runtime::DictView",
                vec![self.native_type(item, span)?],
                span,
            ),
            Type::Set(item) => b::ty_path(
                "pyrustc_runtime::Set",
                vec![self.native_type(item, span)?],
                span,
            ),
            Type::Tuple(items) if items.is_empty() => {
                b::ty_path("pyrustc_runtime::EmptyTuple", vec![], span)
            }
            Type::TupleVar(item) => b::ty_path(
                "pyrustc_runtime::PyTuple",
                vec![self.native_type(item, span)?],
                span,
            ),
            Type::Tuple(items) => Box::new(r::Ty {
                id: r::DUMMY_NODE_ID,
                kind: r::TyKind::Tup(
                    items
                        .iter()
                        .map(|item| self.native_type(item, span))
                        .collect::<Result<Vec<_>, _>>()?
                        .into(),
                ),
                span,
            }),
            Type::Range => b::ty_path("pyrustc_runtime::PyRange", vec![], span),
            Type::Coroutine(result) => b::ty_path(
                "pyrustc_runtime::Coroutine",
                vec![self.native_type(result, span)?],
                span,
            ),
            Type::Task(result) => b::ty_path(
                "pyrustc_runtime::Task",
                vec![self.native_type(result, span)?],
                span,
            ),
            Type::Thread(result) => b::ty_path(
                "pyrustc_runtime::Thread",
                vec![self.native_type(result, span)?],
                span,
            ),
            Type::Queue(item) => b::ty_path(
                "pyrustc_runtime::Queue",
                vec![self.native_type(item, span)?],
                span,
            ),
            Type::Generator(yielded, sent, result) => b::ty_path(
                "pyrustc_runtime::Generator",
                vec![
                    self.native_type(yielded, span)?,
                    self.native_type(sent, span)?,
                    self.native_type(result, span)?,
                ],
                span,
            ),
            Type::Class(name) => self.class_native_type(name, span)?,
            Type::ClassObject(_) => b::ty_path("pyrustc_runtime::ClassToken", vec![], span),
            Type::Function(parameters, result) => self.callable_type(parameters, result, span)?,
            Type::Union(items) if items.len() >= 2 => b::ty_path(
                "pyrustc_runtime::Union2",
                vec![
                    self.native_type(&items[0], span)?,
                    self.native_type(&Type::union(items[1..].to_vec()), span)?,
                ],
                span,
            ),
            other => {
                return Err(format!(
                    "native representation for {other} is not implemented yet"
                ));
            }
        };
        Ok(result)
    }

    fn result_type(&self, ty: &Type, span: Span) -> Result<Box<r::Ty>, String> {
        Ok(b::ty_path(
            "pyrustc_runtime::PyResult",
            vec![self.native_type(ty, span)?],
            span,
        ))
    }

    pub(super) fn effective_function_result(
        &self,
        name: &str,
        signature: &crate::frontend::Signature,
    ) -> Type {
        if self.program.async_functions.contains(name) {
            Type::Coroutine(Box::new(signature.return_type.clone()))
        } else {
            signature.return_type.clone()
        }
    }

    fn coerce(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        target: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if source == target {
            return Ok(value);
        }
        if source.is_exception() && target.is_exception() {
            return Ok(value);
        }
        if let Some(converted) = self.class_coerce(value.clone(), source, target, span)? {
            return self.typed_value(converted, target, span);
        }
        if let (Type::TupleVar(source_element), Type::TupleVar(target_element)) = (source, target) {
            let reference_type = Box::new(r::Ty {
                id: r::DUMMY_NODE_ID,
                kind: r::TyKind::Ref(
                    None,
                    self.native_type(source_element, span)?,
                    r::Mutability::Not,
                ),
                span,
            });
            let parameter = r::Param {
                attrs: Default::default(),
                ty: reference_type,
                pat: b::pattern("py_tuple_element", false, span),
                id: r::DUMMY_NODE_ID,
                span,
                is_placeholder: false,
                has_const_keyword: false,
            };
            let element = b::method(b::name("py_tuple_element", span), "clone", vec![], span);
            let element = self.coerce(element, source_element, target_element, span)?;
            let closure = b::expr(
                r::ExprKind::Closure(Box::new(r::Closure {
                    binder: r::ClosureBinder::NotPresent,
                    capture_clause: r::CaptureBy::Ref,
                    constness: r::Const::No,
                    coroutine_marker: None,
                    movability: r::Movability::Movable,
                    fn_decl: Box::new(r::FnDecl {
                        inputs: vec![parameter].into(),
                        output: r::FnRetTy::Ty(self.result_type(target_element, span)?),
                    }),
                    body: b::call("Ok", vec![element], span),
                    fn_decl_span: span,
                    fn_arg_span: span,
                })),
                span,
            );
            return self.typed_value(
                b::try_expr(b::method(value, "map_values", vec![closure], span), span),
                target,
                span,
            );
        }
        if let (Type::Tuple(items), Type::TupleVar(element)) = (source, target) {
            let name = "py_tuple_conversion";
            let values = items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let field = rustc_span::Ident::new(
                        rustc_span::Symbol::intern(&index.to_string()),
                        span,
                    );
                    let value = b::method(
                        b::expr(r::ExprKind::Field(b::name(name, span), field), span),
                        "clone",
                        vec![],
                        span,
                    );
                    self.coerce(value, item, element, span)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let array = b::expr(r::ExprKind::Array(values.into()), span);
            let converted = b::call(
                "pyrustc_runtime::PyTuple::from_vec",
                vec![b::call("Vec::from", vec![array], span)],
                span,
            );
            let converted = self.typed_value(converted, target, span)?;
            return Ok(b::block_expr(
                vec![b::binding(name, None, Some(value), span)],
                Some(converted),
                span,
            ));
        }
        if let Type::Union(items) = source {
            let temporary = "py_union_value";
            let first = b::try_expr(
                b::method(b::name(temporary, span), "as_a", vec![], span),
                span,
            );
            let rest = b::try_expr(
                b::method(b::name(temporary, span), "as_b", vec![], span),
                span,
            );
            let first = self.coerce(first, &items[0], target, span)?;
            let rest = self.coerce(rest, &Type::union(items[1..].to_vec()), target, span)?;
            let condition = b::method(b::name(temporary, span), "is_a", vec![], span);
            let positive = b::block(
                vec![r::Stmt {
                    id: r::DUMMY_NODE_ID,
                    kind: r::StmtKind::Expr(first),
                    span,
                }],
                span,
            );
            let conditional = b::expr(
                r::ExprKind::If(
                    condition,
                    positive,
                    Some(b::block_expr(vec![], Some(rest), span)),
                ),
                span,
            );
            return Ok(b::block_expr(
                vec![b::binding(temporary, None, Some(value), span)],
                Some(conditional),
                span,
            ));
        }
        if let Type::Union(items) = target {
            if self.native_accepts(&items[0], source) {
                let value = self.coerce(value, source, &items[0], span)?;
                return self.typed_value(
                    b::call("pyrustc_runtime::Union2::A", vec![value], span),
                    target,
                    span,
                );
            }
            let nested = Type::union(items[1..].to_vec());
            let value = self.coerce(value, source, &nested, span)?;
            return self.typed_value(
                b::call("pyrustc_runtime::Union2::B", vec![value], span),
                target,
                span,
            );
        }
        Err(format!(
            "native conversion from {source} to {target} is not implemented"
        ))
    }

    fn native_accepts(&self, target: &Type, source: &Type) -> bool {
        target.accepts(source)
            || self.class_accepts(target, source)
            || match (target, source) {
                (Type::ExceptionClass(expected), Type::ExceptionClass(actual)) => self
                    .program
                    .exception_classes
                    .get(actual)
                    .is_some_and(|class| class.mro.contains(expected)),
                _ => false,
            }
    }

    fn typed_value(
        &self,
        value: Box<r::Expr>,
        ty: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        Ok(b::block_expr(
            vec![b::binding(
                "py_converted_value",
                Some(self.native_type(ty, span)?),
                Some(value),
                span,
            )],
            Some(b::name("py_converted_value", span)),
            span,
        ))
    }

    fn project(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        target: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if source == target {
            return Ok(value);
        }
        if source.is_exception() && target.is_exception() {
            return Ok(value);
        }
        if let Some(converted) = self.class_coerce(value.clone(), source, target, span)? {
            return Ok(converted);
        }
        if let Type::Union(items) = source {
            if self.native_accepts(&items[0], target) {
                let first = b::try_expr(b::method(value, "as_a", vec![], span), span);
                return self.project(first, &items[0], target, span);
            }
            let remainder = b::try_expr(b::method(value, "as_b", vec![], span), span);
            return self.project(remainder, &Type::union(items[1..].to_vec()), target, span);
        }
        Err(format!(
            "native narrowing from {source} to {target} is not implemented"
        ))
    }

    fn variant_test(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        target: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if let (Type::ClassObject(_), Type::ClassObject(target)) = (source, target) {
            return self.class_object_variant_test(value, target, span);
        }
        if source.is_exception() && target.is_exception() {
            let name = if let Type::ExceptionClass(name) = target {
                name.as_str()
            } else {
                "BaseException"
            };
            return Ok(b::method(
                value,
                "matches",
                vec![b::lit_str(name, span)],
                span,
            ));
        }
        if let Some(test) = self.class_variant_test(value.clone(), source, target, span)? {
            return Ok(test);
        }
        let temporary = "py_type_value";
        let result = if source == target || (*source == Type::Bool && *target == Type::Int) {
            b::lit_bool(true, span)
        } else if let Type::Union(items) = source {
            let condition = b::method(b::name(temporary, span), "is_a", vec![], span);
            let first = self.variant_test(
                b::try_expr(
                    b::method(b::name(temporary, span), "as_a", vec![], span),
                    span,
                ),
                &items[0],
                target,
                span,
            )?;
            let rest = self.variant_test(
                b::try_expr(
                    b::method(b::name(temporary, span), "as_b", vec![], span),
                    span,
                ),
                &Type::union(items[1..].to_vec()),
                target,
                span,
            )?;
            let positive = b::block(
                vec![r::Stmt {
                    id: r::DUMMY_NODE_ID,
                    kind: r::StmtKind::Expr(first),
                    span,
                }],
                span,
            );
            b::expr(
                r::ExprKind::If(
                    condition,
                    positive,
                    Some(b::block_expr(vec![], Some(rest), span)),
                ),
                span,
            )
        } else {
            b::lit_bool(false, span)
        };
        Ok(b::block_expr(
            vec![b::binding(temporary, None, Some(value), span)],
            Some(result),
            span,
        ))
    }

    fn target_type(&self, target: &p::Expr) -> Result<Type, String> {
        if let p::Expr::Name(name) = target {
            return self
                .variables
                .get(name.id.as_str())
                .or_else(|| self.program.globals.get(name.id.as_str()))
                .cloned()
                .ok_or_else(|| self.error(target, "assignment target has no declared type"));
        }
        self.kind(target)
    }

    fn context_type(&self, span: Span) -> Result<Box<r::Ty>, String> {
        let mut fields = self
            .program
            .globals
            .values()
            .map(|ty| {
                Ok(b::ty_path(
                    "pyrustc_runtime::Global",
                    vec![self.native_type(ty, span)?],
                    span,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut defaults = self.defaults.values().collect::<Vec<_>>();
        defaults.sort_by_key(|argument| argument.index);
        for argument in defaults {
            fields.push(b::ty_path(
                "pyrustc_runtime::Global",
                vec![self.native_type(&argument.ty, span)?],
                span,
            ));
        }
        for name in self.function_slots.keys() {
            let signature = &self.program.functions[name];
            let parameters = signature
                .parameters
                .iter()
                .map(|(_, ty)| ty.clone())
                .collect::<Vec<_>>();
            let callable = self.callable_type(
                &parameters,
                &self.effective_function_result(name, signature),
                span,
            )?;
            fields.push(b::ty_path("pyrustc_runtime::Global", vec![callable], span));
        }
        for _ in self.function_flags.keys() {
            fields.push(b::ty_path(
                "pyrustc_runtime::Global",
                vec![b::ty_path("bool", vec![], span)],
                span,
            ));
        }
        fields.extend(self.class_context_types(span)?);
        Ok(Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Tup(fields.into()),
            span,
        }))
    }

    fn global_slot(&self, name: &str, span: Span) -> Result<Box<r::Expr>, String> {
        let index = self
            .program
            .globals
            .keys()
            .position(|candidate| candidate == name)
            .ok_or_else(|| format!("global {name} has no slot"))?;
        Ok(self.context_slot(index, span))
    }

    fn context_slot(&self, index: usize, span: Span) -> Box<r::Expr> {
        let field = rustc_span::Ident::new(rustc_span::Symbol::intern(&index.to_string()), span);
        b::expr(r::ExprKind::Field(b::name("py_ctx", span), field), span)
    }

    pub(super) fn context_slot_count(&self) -> usize {
        self.base_context_slot_count() + self.class_slot_count()
    }

    pub(super) fn base_context_slot_count(&self) -> usize {
        self.program.globals.len()
            + self.defaults.len()
            + self.function_slots.len()
            + self.function_flags.len()
    }

    pub(super) fn suspended_context(&self, span: Span) -> Box<r::Expr> {
        let slots = (0..self.context_slot_count())
            .map(|index| b::method(self.context_slot(index, span), "weak_view", vec![], span))
            .collect::<Vec<_>>();
        b::expr(r::ExprKind::Tup(slots.into()), span)
    }

    fn collect_locals(&mut self, statements: &[p::Stmt]) -> Result<(), String> {
        for statement in statements {
            match statement {
                p::Stmt::FunctionDef(function) => self.collect_nested_binding(function)?,
                p::Stmt::AsyncFunctionDef(_) => {
                    self.collect_nested_binding(&function_definition(statement).unwrap())?
                }
                p::Stmt::AnnAssign(node) => {
                    if let p::Expr::Name(name) = &*node.target {
                        let ty = self
                            .program
                            .expression_type(&node.target)
                            .cloned()
                            .ok_or_else(|| self.error(statement, "local type is unavailable"))?;
                        self.variables.insert(name.id.to_string(), ty);
                    }
                }
                p::Stmt::If(node) => {
                    self.collect_locals(&node.body)?;
                    self.collect_locals(&node.orelse)?;
                }
                p::Stmt::While(node) => {
                    self.collect_locals(&node.body)?;
                    self.collect_locals(&node.orelse)?;
                }
                p::Stmt::For(node) => {
                    self.collect_locals(&node.body)?;
                    self.collect_locals(&node.orelse)?;
                }
                p::Stmt::AsyncFor(node) => {
                    self.collect_locals(&node.body)?;
                    self.collect_locals(&node.orelse)?;
                }
                p::Stmt::With(node) => self.collect_locals(&node.body)?,
                p::Stmt::AsyncWith(node) => self.collect_locals(&node.body)?,
                p::Stmt::Try(node) => {
                    self.collect_locals(&node.body)?;
                    self.collect_locals(&node.orelse)?;
                    self.collect_locals(&node.finalbody)?;
                    for handler in &node.handlers {
                        let p::ExceptHandler::ExceptHandler(handler) = handler;
                        if let Some(name) = &handler.name {
                            self.variables.insert(name.to_string(), Type::Error);
                        }
                        self.collect_locals(&handler.body)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) fn lower_function_item(
        &mut self,
        function: &p::StmtFunctionDef,
        signature: &crate::frontend::Signature,
        native_name: &str,
    ) -> Result<Box<r::Item>, String> {
        self.closure_frame = None;
        self.captured_cells.clear();
        self.variables = signature.parameters.iter().cloned().collect();
        self.entry_scope = false;
        self.generator_types = self
            .program
            .generator_functions
            .get(function.name.as_str())
            .cloned();
        self.return_type = self
            .generator_types
            .as_ref()
            .map(|(_, _, result)| result.clone())
            .unwrap_or_else(|| signature.return_type.clone());
        self.collect_locals(&function.body)?;
        let transfers = self.program.ownership_transfers.get(function.name.as_str());
        self.owned_lists = if self
            .program
            .async_functions
            .contains(function.name.as_str())
            || self.generator_types.is_some()
        {
            BTreeSet::new()
        } else if let Some(transfers) = transfers {
            crate::ownership::owned_lists_with_transfers(
                &function.body,
                &self.variables,
                self.program,
                transfers,
            )
        } else {
            crate::ownership::owned_lists(&function.body, &self.variables, self.program)
        };
        let borrowed = self.ownership_parameters(function.name.as_str(), native_name);
        self.owned_lists.extend(borrowed.iter().cloned());
        self.owned_maps = if self
            .program
            .async_functions
            .contains(function.name.as_str())
            || self.generator_types.is_some()
        {
            BTreeSet::new()
        } else {
            crate::ownership::owned_maps(&function.body, &self.variables, self.program)
                .into_iter()
                .filter(|name| {
                    !signature
                        .parameters
                        .iter()
                        .any(|(parameter, _)| parameter == name)
                })
                .collect()
        };
        let span = self.span(function);
        let mut parameters = signature
            .parameters
            .iter()
            .map(|(name, ty)| {
                Ok((
                    format!("py_v_{name}"),
                    if borrowed.contains(name) {
                        self.ownership_parameter_type(ty, span)?
                    } else {
                        self.native_type(ty, span)?
                    },
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let context_reference = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Ref(None, self.context_type(span)?, r::Mutability::Not),
            span,
        });
        parameters.push(("py_ctx".to_owned(), context_reference));
        let parameter_names = signature
            .parameters
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>();
        self.protected_locals.clear();
        self.cells = self
            .captured_locals(&function.body)
            .into_iter()
            .filter(|name| self.variables.contains_key(name))
            .collect();
        self.prepare_suspended_state(
            &signature.parameters,
            self.generator_types.is_some()
                || self
                    .program
                    .async_functions
                    .contains(function.name.as_str()),
        );
        if contains_protected_block(&function.body) {
            self.protected_locals = self
                .variables
                .keys()
                .filter(|name| !parameter_names.contains(&name.as_str()))
                .cloned()
                .collect();
        }
        self.nonnegative_subscripts = if self.generator_types.is_none()
            && !self
                .program
                .async_functions
                .contains(function.name.as_str())
        {
            let excluded = self.cells.union(&self.protected_locals).cloned().collect();
            crate::index_proofs::nonnegative_subscripts(
                &function.body,
                &self.variables,
                &excluded,
                self.program,
            )
        } else {
            BTreeSet::new()
        };
        let mut body = self
            .variables
            .iter()
            .filter(|(name, _)| !parameter_names.contains(&name.as_str()))
            .map(|(name, ty)| {
                let native = if self.owned_lists.contains(name) {
                    let Type::List(element) = ty else {
                        unreachable!()
                    };
                    b::ty_path(
                        "pyrustc_runtime::OwnedList",
                        vec![self.native_type(element, span)?],
                        span,
                    )
                } else if self.owned_maps.contains(name) {
                    self.owned_map_type(ty, span)?
                } else {
                    self.native_type(ty, span)?
                };
                let (native, initial) = if self.protected_locals.contains(name) {
                    (
                        b::ty_path("Option", vec![native], span),
                        Some(b::name("None", span)),
                    )
                } else {
                    (native, None)
                };
                let (native, initial) = if self.cells.contains(name) {
                    (
                        b::ty_path(
                            "pyrustc_runtime::Cell",
                            vec![self.native_type(ty, span)?],
                            span,
                        ),
                        Some(b::call("pyrustc_runtime::Cell::graph_new", vec![], span)),
                    )
                } else {
                    (native, initial)
                };
                Ok(b::binding(
                    &format!("py_v_{name}"),
                    Some(native),
                    initial,
                    span,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        for (name, ty) in &signature.parameters {
            if self.cells.contains(name) {
                let native = b::ty_path(
                    "pyrustc_runtime::Cell",
                    vec![self.native_type(ty, span)?],
                    span,
                );
                let value = b::try_expr(
                    b::call(
                        "pyrustc_runtime::Cell::graph_from_value",
                        vec![b::name(&format!("py_v_{name}"), span)],
                        span,
                    ),
                    span,
                );
                body.push(b::binding(
                    &format!("py_v_{name}"),
                    Some(native),
                    Some(value),
                    span,
                ));
            }
        }
        body.extend(self.prepare_closure_frame(&function.body, span)?);
        let local_transfers = transfers
            .map(|names| {
                names
                    .intersection(&self.owned_lists)
                    .filter(|name| !parameter_names.contains(&name.as_str()))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let previous_transfers = std::mem::replace(&mut self.owned_list_transfers, local_transfers);
        let lowered_body = self.statements(&function.body);
        self.owned_list_transfers = previous_transfers;
        body.extend(lowered_body?);
        let fallback = if self.return_type == Type::None {
            b::call("Ok", vec![b::unit(span)], span)
        } else {
            b::call(
                "pyrustc_runtime::missing_return",
                vec![b::lit_str(function.name.as_str(), span)],
                span,
            )
        };
        body.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            kind: r::StmtKind::Expr(fallback),
            span,
        });
        let result = self.effective_function_result(function.name.as_str(), signature);
        let mut body = if let Some((yielded, sent, returned)) = self.generator_types.clone() {
            self.wrap_generator_body(body, &yielded, &sent, &returned, span)?
        } else if self
            .program
            .async_functions
            .contains(function.name.as_str())
        {
            self.wrap_async_body(body, &signature.return_type, span)?
        } else {
            body
        };
        if let Some(epoch) = self.module_epoch_for_symbol(function.name.as_str(), span)? {
            let guard = b::try_expr(
                b::call(
                    "pyrustc_runtime::enter_module_epoch",
                    vec![b::call("Some", vec![epoch], span)],
                    span,
                ),
                span,
            );
            body.insert(
                0,
                b::binding("py_defining_module_epoch", None, Some(guard), span),
            );
        }
        Ok(b::function(
            native_name,
            parameters,
            self.result_type(&result, span)?,
            b::block(body, span),
            span,
        ))
    }

    fn items(&mut self) -> Result<Vec<Box<r::Item>>, String> {
        let mut items = self.class_items()?;
        items.extend(self.exception_items()?);
        for function in module_function_definitions(&self.program.body) {
            let signature = self
                .program
                .functions
                .get(function.name.as_str())
                .ok_or("missing function signature")?;
            items.push(self.lower_function_item(
                &function,
                signature,
                &format!("py_fn_{}", function.name),
            )?);
        }
        items.extend(self.owned_function_items()?);
        items.extend(self.module_initializer_items()?);
        self.variables.clear();
        self.protected_locals.clear();
        self.cells.clear();
        self.owned_lists.clear();
        self.owned_maps.clear();
        self.nonnegative_subscripts.clear();
        self.captured_cells.clear();
        self.capture_graph = None;
        self.capture_parameters.clear();
        self.closure_frame = None;
        self.entry_scope = true;
        self.return_type = Type::None;
        self.generator_types = None;
        let top_level = self.program.body.clone();
        self.variables = crate::entry_ownership::report(self.program);
        let entry_locals = self
            .variables
            .iter()
            .map(|(name, ty)| {
                Ok(b::binding(
                    &format!("py_v_{name}"),
                    Some(self.native_type(ty, DUMMY_SP)?),
                    None,
                    DUMMY_SP,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let slots = (0..self.context_slot_count())
            .map(|_| b::call("pyrustc_runtime::Global::graph_new", vec![], DUMMY_SP))
            .collect::<Vec<_>>();
        let context = b::expr(r::ExprKind::Tup(slots.into()), DUMMY_SP);
        let mut body = vec![b::binding(
            "py_ctx",
            Some(self.context_type(DUMMY_SP)?),
            Some(context),
            DUMMY_SP,
        )];
        body.push(b::binding(
            "py_program_guard",
            None,
            Some(b::call(
                "pyrustc_runtime::ProgramGuard::new",
                vec![],
                DUMMY_SP,
            )),
            DUMMY_SP,
        ));
        let mut user_body = if let Some(body) = self.module_entry_statements()? {
            body
        } else {
            self.statements(&top_level)?
        };
        user_body.splice(0..0, entry_locals);
        user_body.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            kind: r::StmtKind::Expr(b::call("Ok", vec![b::unit(DUMMY_SP)], DUMMY_SP)),
            span: DUMMY_SP,
        });
        let closure = b::expr(
            r::ExprKind::Closure(Box::new(r::Closure {
                binder: r::ClosureBinder::NotPresent,
                capture_clause: r::CaptureBy::Ref,
                constness: r::Const::No,
                coroutine_marker: None,
                movability: r::Movability::Movable,
                fn_decl: Box::new(r::FnDecl {
                    inputs: Default::default(),
                    output: r::FnRetTy::Ty(self.result_type(&Type::None, DUMMY_SP)?),
                }),
                body: b::block_expr(user_body, None, DUMMY_SP),
                fn_decl_span: DUMMY_SP,
                fn_arg_span: DUMMY_SP,
            })),
            DUMMY_SP,
        );
        let result = b::expr(r::ExprKind::Call(closure, Default::default()), DUMMY_SP);
        body.push(b::binding(
            "py_result",
            Some(self.result_type(&Type::None, DUMMY_SP)?),
            Some(result),
            DUMMY_SP,
        ));
        body.push(b::stmt(
            b::call(
                "drop",
                vec![b::name("py_program_guard", DUMMY_SP)],
                DUMMY_SP,
            ),
            DUMMY_SP,
        ));
        body.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            kind: r::StmtKind::Expr(b::call(
                "pyrustc_runtime::prepare_finish",
                vec![b::name("py_result", DUMMY_SP)],
                DUMMY_SP,
            )),
            span: DUMMY_SP,
        });
        let entry_result = b::ty_path(
            "Result",
            vec![
                self.native_type(&Type::None, DUMMY_SP)?,
                b::ty_path("String", vec![], DUMMY_SP),
            ],
            DUMMY_SP,
        );
        items.push(b::function(
            "py_entry",
            vec![],
            entry_result,
            b::block(body, DUMMY_SP),
            DUMMY_SP,
        ));
        let finish = b::call(
            "pyrustc_runtime::finish_prepared",
            vec![b::call("py_entry", vec![], DUMMY_SP)],
            DUMMY_SP,
        );
        let unit_type = self.native_type(&Type::None, DUMMY_SP)?;
        items.push(b::function(
            "main",
            vec![],
            unit_type,
            b::block(vec![b::stmt(finish, DUMMY_SP)], DUMMY_SP),
            DUMMY_SP,
        ));
        Ok(items)
    }

    fn proven_nonnegative_list_index(&self, node: &p::ExprSubscript) -> bool {
        self.capture_graph.is_none()
            && self
                .nonnegative_subscripts
                .contains(&u32::from(node.start()))
            && matches!(&*node.value, p::Expr::Name(name)
                if self.owned_lists.contains(name.id.as_str())
                    && !self.cells.contains(name.id.as_str())
                    && !self.protected_locals.contains(name.id.as_str()))
    }

    fn statements(&mut self, statements: &[p::Stmt]) -> Result<Vec<r::Stmt>, String> {
        let mut result = Vec::new();
        for statement in statements {
            result.extend(self.statement(statement)?);
        }
        Ok(result)
    }

    fn initialize_function(
        &mut self,
        function: &p::StmtFunctionDef,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(function);
        let mut defaults = self
            .defaults
            .iter()
            .filter(|((name, _), _)| name == function.name.as_str())
            .map(|(_, argument)| argument.clone())
            .collect::<Vec<_>>();
        defaults.sort_by_key(|argument| argument.index);
        let mut statements = Vec::new();
        let mut evaluated = Vec::new();
        for argument in defaults {
            let value = self.expression(&argument.value)?;
            let value = self.coerce(value, &self.kind(&argument.value)?, &argument.ty, span)?;
            let name = self.temporary();
            statements.push(b::binding(
                &name,
                Some(self.native_type(&argument.ty, span)?),
                Some(value),
                span,
            ));
            evaluated.push((argument.index, name));
        }
        // A later default expression may raise. Publish no new default until
        // every expression has succeeded, retaining the previous definition.
        for (index, name) in evaluated {
            let setter = b::method(
                self.context_slot(index, span),
                "set",
                vec![b::name(&name, span)],
                span,
            );
            statements.push(b::stmt(b::try_expr(setter, span), span));
        }
        statements.extend(self.define_named_function(function)?);
        let flag = self.context_slot(self.function_flags[function.name.as_str()], span);
        statements.push(b::stmt(
            b::try_expr(
                b::method(flag, "set_definition", vec![b::lit_bool(true, span)], span),
                span,
            ),
            span,
        ));
        return Ok(statements);
    }

    fn statement(&mut self, statement: &p::Stmt) -> Result<Vec<r::Stmt>, String> {
        let statements = self.statement_unchecked(statement)?;
        Ok(self.annotate_statements(statement, statements))
    }

    fn statement_unchecked(&mut self, statement: &p::Stmt) -> Result<Vec<r::Stmt>, String> {
        if self
            .program
            .nested_functions
            .contains_key(&u32::from(statement.start()))
        {
            if let Some(function) = function_definition(statement) {
                return self.nested_function_statement(&function);
            }
        }
        if let Some(statements) = self.with_statement(statement)? {
            return Ok(statements);
        }
        if let Some(statements) = self.exception_statement(statement)? {
            return Ok(statements);
        }
        if self.entry_scope {
            if let Some(function) = function_definition(statement) {
                return self.initialize_function(&function);
            }
        }
        let span = self.span(statement);
        let expression = match statement {
            p::Stmt::ClassDef(class) => return self.class_statement(class),
            p::Stmt::Import(_) | p::Stmt::ImportFrom(_) => b::unit(span),
            p::Stmt::Global(_) | p::Stmt::Nonlocal(_) => b::unit(span),
            p::Stmt::Expr(node) => {
                if let p::Expr::Yield(yielded) = &*node.value {
                    self.yield_expression(yielded, true)?
                } else {
                    self.expression(&node.value)?
                }
            }
            p::Stmt::Pass(_) => b::unit(span),
            p::Stmt::AnnAssign(node) => {
                if let Some(value) = &node.value {
                    let source = self.kind(value)?;
                    let lowered = if matches!(&*node.target, p::Expr::Name(name) if self.owned_lists.contains(name.id.as_str()))
                    {
                        self.owned_list_literal(value)?
                    } else if matches!(&*node.target,p::Expr::Name(name) if self.owned_maps.contains(name.id.as_str()))
                    {
                        self.owned_map_literal(value)?
                    } else {
                        self.expression(value)?
                    };
                    let value =
                        self.coerce(lowered, &source, &self.target_type(&node.target)?, span)?;
                    let temporary = self.temporary();
                    let mut statements = self.traced_binding(
                        &temporary,
                        None,
                        value,
                        &self.target_type(&node.target)?,
                        span,
                    )?;
                    statements.push(b::stmt(
                        self.store(&node.target, b::name(&temporary, span))?,
                        span,
                    ));
                    return Ok(vec![b::stmt(b::block_expr(statements, None, span), span)]);
                }
                return Ok(vec![]);
            }
            p::Stmt::Assign(node) => {
                if let [p::Expr::Name(name)] = node.targets.as_slice()
                    && self.owned_maps.contains(name.id.as_str())
                {
                    let map = self.owned_map_literal(&node.value)?;
                    let temporary = self.temporary();
                    let mut statements = vec![b::binding(&temporary, None, Some(map), span)];
                    statements.push(b::stmt(
                        self.store(&node.targets[0], b::name(&temporary, span))?,
                        span,
                    ));
                    return Ok(vec![b::stmt(b::block_expr(statements, None, span), span)]);
                }
                let value = self.expression(&node.value)?;
                let temporary = self.temporary();
                let mut output =
                    self.traced_binding(&temporary, None, value, &self.kind(&node.value)?, span)?;
                for (index, target) in node.targets.iter().enumerate() {
                    // A String has no user finalizer or observable object
                    // identity. Keep the original temporary lease for graph
                    // values: a setter may rebind its parameter and run user
                    // cleanup before the store returns.
                    let copy = if index + 1 == node.targets.len()
                        && self.kind(&node.value)? == Type::Str
                    {
                        b::name(&temporary, span)
                    } else {
                        b::method(b::name(&temporary, span), "clone", vec![], span)
                    };
                    let copy = self.coerce(
                        copy,
                        &self.kind(&node.value)?,
                        &self.target_type(target)?,
                        span,
                    )?;
                    output.push(b::stmt(self.store(target, copy)?, span));
                }
                return Ok(vec![b::stmt(b::block_expr(output, None, span), span)]);
            }
            p::Stmt::AugAssign(node) => {
                return self.augmented_assignment(node);
            }
            p::Stmt::Return(node) => {
                let value = if let Some(expression) = &node.value {
                    let value = match &**expression {
                        p::Expr::Name(name)
                            if self.owned_list_transfers.contains(name.id.as_str())
                                && self.owned_lists.contains(name.id.as_str()) =>
                        {
                            let span = self.span(name);
                            b::method(
                                b::name(&format!("py_v_{}", name.id), span),
                                "into_list",
                                vec![],
                                span,
                            )
                        }
                        _ => match self.semantic_integer_return(expression)? {
                            Some(value) => value,
                            None => self.expression(expression)?,
                        },
                    };
                    self.coerce(value, &self.kind(expression)?, &self.return_type, span)?
                } else {
                    b::unit(span)
                };
                b::expr(
                    r::ExprKind::Ret(Some(b::call("Ok", vec![value], span))),
                    span,
                )
            }
            p::Stmt::If(node) => {
                let condition = self.truth(&node.test)?;
                let body = b::block(self.statements(&node.body)?, span);
                let otherwise = if node.orelse.is_empty() {
                    None
                } else {
                    Some(b::block_expr(self.statements(&node.orelse)?, None, span))
                };
                b::expr(r::ExprKind::If(condition, body, otherwise), span)
            }
            p::Stmt::While(node) => {
                let flag = (!node.orelse.is_empty()).then(|| self.temporary());
                self.loops.push(flag.clone());
                let condition = self.truth(&node.test)?;
                let body = b::block(self.statements(&node.body)?, span);
                self.loops.pop();
                let loop_expression = b::expr(r::ExprKind::While(condition, body, None), span);
                let mut output = Vec::new();
                if let Some(name) = &flag {
                    output.push(b::binding(name, None, Some(b::lit_bool(true, span)), span));
                }
                output.push(b::stmt(loop_expression, span));
                if let Some(name) = flag {
                    let else_body = b::block(self.statements(&node.orelse)?, span);
                    output.push(b::stmt(
                        b::expr(r::ExprKind::If(b::name(&name, span), else_body, None), span),
                        span,
                    ));
                }
                return Ok(output);
            }
            p::Stmt::For(node) => {
                if let Some(output) = self.joined_read_for_statement(node)? {
                    return Ok(output);
                }
                let iterable_type = self.kind(&node.iter)?;
                let iterator = self.iterable(&node.iter)?;
                let temporary = self.temporary();
                let flag = (!node.orelse.is_empty()).then(|| self.temporary());
                self.loops.push(flag.clone());
                let yielded = b::try_expr(b::name(&temporary, span), span);
                let yielded = self.coerce(
                    yielded,
                    &iterable_type.iterable_element().ok_or("not an iterable")?,
                    &self.target_type(&node.target)?,
                    span,
                )?;
                let mut body = vec![b::stmt(self.store(&node.target, yielded)?, span)];
                body.extend(self.statements(&node.body)?);
                self.loops.pop();
                let loop_expression = b::expr(
                    r::ExprKind::ForLoop(Box::new(r::ForLoop {
                        pat: b::pattern(&temporary, false, span),
                        iter: iterator,
                        body: b::block(body, span),
                        label: None,
                        kind: r::ForLoopKind::For,
                    })),
                    span,
                );
                let mut output = Vec::new();
                if let Some(name) = &flag {
                    output.push(b::binding(name, None, Some(b::lit_bool(true, span)), span));
                }
                output.push(b::stmt(loop_expression, span));
                if let Some(name) = flag {
                    let else_body = b::block(self.statements(&node.orelse)?, span);
                    output.push(b::stmt(
                        b::expr(r::ExprKind::If(b::name(&name, span), else_body, None), span),
                        span,
                    ));
                }
                return Ok(output);
            }
            p::Stmt::AsyncFor(node) => return self.async_for_statement(node),
            p::Stmt::Break(_) => {
                let mut output = Vec::new();
                if self
                    .protected_loop_depths
                    .last()
                    .is_none_or(|depth| self.loops.len() > *depth)
                {
                    if let Some(Some(flag)) = self.loops.last() {
                        output.push(b::stmt(
                            b::assign(b::name(flag, span), b::lit_bool(false, span), span),
                            span,
                        ));
                    }
                }
                output.push(b::stmt(b::expr(r::ExprKind::Break(None, None), span), span));
                return Ok(output);
            }
            p::Stmt::Continue(_) => b::expr(r::ExprKind::Continue(None), span),
            _ => return Err(self.error(statement, "statement does not have a native lowering yet")),
        };
        Ok(vec![b::stmt(expression, span)])
    }

    fn store(&mut self, target: &p::Expr, value: Box<r::Expr>) -> Result<Box<r::Expr>, String> {
        if self.capture_graph.is_some() {
            let semantic = self.target_type(target)?;
            if semantic.graph_bearing() {
                let span = self.span(target);
                let name = self.temporary();
                let prefix = self.traced_binding(&name, None, value, &semantic, span)?;
                let stored = self.store_unchecked(target, b::name(&name, span))?;
                return Ok(b::block_expr(prefix, Some(stored), span));
            }
        }
        self.store_unchecked(target, value)
    }

    fn store_unchecked(
        &mut self,
        target: &p::Expr,
        value: Box<r::Expr>,
    ) -> Result<Box<r::Expr>, String> {
        if let Some(stored) = self.exception_store(target, value.clone())? {
            return Ok(stored);
        }
        if let Some(stored) = self.class_store(target, value.clone())? {
            return Ok(stored);
        }
        let span = self.span(target);
        match target {
            p::Expr::Name(name) if !self.variables.contains_key(name.id.as_str()) => {
                let slot = self.global_slot(name.id.as_str(), span)?;
                Ok(b::try_expr(b::method(slot, "set", vec![value], span), span))
            }
            p::Expr::Name(name) if self.cells.contains(name.id.as_str()) => {
                let value = self.closure_store_value(name.id.as_str(), value, span)?;
                Ok(b::try_expr(
                    b::method(
                        b::name(&format!("py_v_{}", name.id), span),
                        "set",
                        vec![value],
                        span,
                    ),
                    span,
                ))
            }
            p::Expr::Name(name) => {
                let value = if self.protected_locals.contains(name.id.as_str()) {
                    b::call("Some", vec![value], span)
                } else {
                    value
                };
                Ok(b::assign(
                    b::name(&format!("py_v_{}", name.id), span),
                    value,
                    span,
                ))
            }
            p::Expr::Subscript(node) => {
                let nonnegative = self.proven_nonnegative_list_index(node);
                let receiver = self.expression(&node.value)?;
                let receiver_name = self.temporary();
                let index = self.expression(&node.slice)?;
                let index_name = self.temporary();
                let mut prefix = self.traced_binding(
                    &receiver_name,
                    None,
                    receiver,
                    &self.kind(&node.value)?,
                    span,
                )?;
                prefix.extend(self.traced_binding(
                    &index_name,
                    None,
                    index,
                    &self.kind(&node.slice)?,
                    span,
                )?);
                let index = b::name(&index_name, span);
                let index = if nonnegative {
                    b::expr(
                        r::ExprKind::Cast(index, b::ty_path("usize", vec![], span)),
                        span,
                    )
                } else {
                    index
                };
                Ok(b::block_expr(
                    prefix,
                    Some(b::try_expr(
                        b::method(
                            b::name(&receiver_name, span),
                            if nonnegative {
                                "set_nonnegative"
                            } else {
                                "set"
                            },
                            vec![index, value],
                            span,
                        ),
                        span,
                    )),
                    span,
                ))
            }
            p::Expr::Tuple(tuple) => {
                let name = self.temporary();
                let mut statements = vec![b::binding(&name, None, Some(value), span)];
                for (index, target) in tuple.elts.iter().enumerate() {
                    let field = rustc_span::Ident::new(
                        rustc_span::Symbol::intern(&index.to_string()),
                        span,
                    );
                    let field = b::method(
                        b::expr(r::ExprKind::Field(b::name(&name, span), field), span),
                        "clone",
                        vec![],
                        span,
                    );
                    statements.push(b::stmt(self.store(target, field)?, self.span(target)));
                }
                Ok(b::block_expr(statements, Some(b::unit(span)), span))
            }
            _ => Err(self.error(target, "assignment target is not lowered yet")),
        }
    }

    fn truth(&mut self, expression: &p::Expr) -> Result<Box<r::Expr>, String> {
        let span = self.span(expression);
        let value = self.expression(expression)?;
        let result = match self.kind(expression)? {
            Type::Bool => value,
            Type::Int => b::binary(r::BinOpKind::Ne, value, b::lit_int(0, span), span),
            Type::Float => b::binary(r::BinOpKind::Ne, value, b::lit_float(0.0, span), span),
            Type::None => b::block_expr(
                vec![b::stmt(value, span)],
                Some(b::lit_bool(false, span)),
                span,
            ),
            Type::Str => b::expr(
                r::ExprKind::Unary(r::UnOp::Not, b::method(value, "is_empty", vec![], span)),
                span,
            ),
            _ => b::try_expr(
                b::call(
                    "pyrustc_runtime::truthy",
                    vec![b::borrow(value, span)],
                    span,
                ),
                span,
            ),
        };
        Ok(result)
    }

    fn expression(&mut self, expression: &p::Expr) -> Result<Box<r::Expr>, String> {
        let value = self.expression_unchecked(expression)?;
        let value = if matches!(
            expression,
            p::Expr::Call(_)
                | p::Expr::List(_)
                | p::Expr::Dict(_)
                | p::Expr::Set(_)
                | p::Expr::ListComp(_)
                | p::Expr::SetComp(_)
                | p::Expr::DictComp(_)
                | p::Expr::Await(_)
                | p::Expr::Lambda(_)
                | p::Expr::GeneratorExp(_)
        ) {
            let span = self.span(expression);
            b::try_expr(
                b::call("pyrustc_runtime::graph_checked", vec![value], span),
                span,
            )
        } else {
            value
        };
        Ok(self.annotate_expression(expression, value))
    }

    fn expression_unchecked(&mut self, expression: &p::Expr) -> Result<Box<r::Expr>, String> {
        if let Some(value) = self.exception_payload_expression(expression)? {
            return Ok(value);
        }
        if let Some(value) = self.exception_object_expression(expression)? {
            return Ok(value);
        }
        if let Some(value) = self.sdk_expression(expression)? {
            return Ok(value);
        }
        if let Some(value) = self.class_expression(expression)? {
            return Ok(value);
        }
        if let Some(value) = self.container_expression(expression)? {
            return Ok(value);
        }
        let span = self.span(expression);
        let result = match expression {
            p::Expr::Attribute(attribute)
                if matches!(
                    (self.kind(&attribute.value)?, attribute.attr.as_str()),
                    (Type::Bytes, "decode") | (Type::Str, "encode")
                ) =>
            {
                let helper = if attribute.attr.as_str() == "decode" {
                    "pyrustc_runtime::bytes_decode_callable"
                } else {
                    "pyrustc_runtime::str_encode_callable"
                };
                b::call(helper, vec![self.expression(&attribute.value)?], span)
            }
            p::Expr::Constant(node) => match &node.value {
                p::Constant::Int(value) => b::lit_int(
                    value
                        .to_string()
                        .parse::<i64>()
                        .map_err(|_| self.error(expression, "integer literal exceeds i64"))?,
                    span,
                ),
                p::Constant::Float(value) => b::lit_float(*value, span),
                p::Constant::Bool(value) => b::lit_bool(*value, span),
                p::Constant::None => b::unit(span),
                p::Constant::Str(value) => {
                    b::method(b::lit_str(value, span), "to_owned", vec![], span)
                }
                p::Constant::Bytes(value) => {
                    let values = value
                        .iter()
                        .map(|value| {
                            b::expr(
                                r::ExprKind::Cast(
                                    b::lit_int(i64::from(*value), span),
                                    b::ty_path("u8", vec![], span),
                                ),
                                span,
                            )
                        })
                        .collect::<Vec<_>>();
                    b::call(
                        "pyrustc_runtime::Bytes::from_slice",
                        vec![b::borrow(
                            b::expr(r::ExprKind::Array(values.into()), span),
                            span,
                        )],
                        span,
                    )
                }
                _ => return Err(self.error(expression, "constant type is not lowered yet")),
            },
            p::Expr::Name(node) => {
                if self
                    .program
                    .exception_classes
                    .contains_key(node.id.as_str())
                    && !self.variables.contains_key(node.id.as_str())
                {
                    self.custom_exception_type(node.id.as_str(), span)?
                } else if self.program.functions.contains_key(node.id.as_str())
                    && !self.variables.contains_key(node.id.as_str())
                {
                    self.named_function_value(node.id.as_str(), span)?
                } else if !self.variables.contains_key(node.id.as_str()) {
                    let slot = self.global_slot(node.id.as_str(), span)?;
                    let value = b::try_expr(b::method(slot, "get", vec![], span), span);
                    let declared = &self.program.globals[node.id.as_str()];
                    self.project(value, declared, &self.kind(expression)?, span)?
                } else {
                    let local = b::name(&format!("py_v_{}", node.id), span);
                    let value = if self.owned_lists.contains(node.id.as_str())
                        || self.owned_maps.contains(node.id.as_str())
                    {
                        b::borrow(local, span)
                    } else if self.cells.contains(node.id.as_str()) {
                        b::try_expr(
                            b::call(
                                "pyrustc_runtime::read_cell",
                                vec![
                                    b::borrow(local, span),
                                    b::lit_str(node.id.as_str(), span),
                                    b::lit_bool(
                                        self.captured_cells.contains(node.id.as_str()),
                                        span,
                                    ),
                                ],
                                span,
                            ),
                            span,
                        )
                    } else if self.protected_locals.contains(node.id.as_str()) {
                        b::try_expr(
                            b::call(
                                "pyrustc_runtime::read_local",
                                vec![b::borrow(local, span), b::lit_str(node.id.as_str(), span)],
                                span,
                            ),
                            span,
                        )
                    } else {
                        b::method(local, "clone", vec![], span)
                    };
                    self.project(
                        value,
                        &self.variables[node.id.as_str()],
                        &self.kind(expression)?,
                        span,
                    )?
                }
            }
            p::Expr::BinOp(node) => self.arithmetic(&node.op, &node.left, &node.right, span)?,
            p::Expr::UnaryOp(node) => match node.op {
                p::UnaryOp::Not => {
                    let value = self.truth(&node.operand)?;
                    b::expr(r::ExprKind::Unary(r::UnOp::Not, value), span)
                }
                p::UnaryOp::UAdd => self.expression(&node.operand)?,
                p::UnaryOp::USub => {
                    if let p::Expr::Constant(constant) = &*node.operand {
                        if let p::Constant::Int(value) = &constant.value {
                            let signed = format!("-{value}").parse::<i64>().map_err(|_| {
                                self.error(expression, "integer literal exceeds i64")
                            })?;
                            return Ok(b::lit_int(signed, span));
                        }
                    }
                    let operand = self.expression(&node.operand)?;
                    if self.kind(&node.operand)? == Type::Float {
                        self.float_result(
                            b::expr(r::ExprKind::Unary(r::UnOp::Neg, operand), span),
                            span,
                        )
                    } else {
                        b::try_expr(
                            b::call("pyrustc_runtime::int_neg", vec![operand], span),
                            span,
                        )
                    }
                }
                p::UnaryOp::Invert => {
                    let operand = self.expression(&node.operand)?;
                    b::expr(r::ExprKind::Unary(r::UnOp::Not, operand), span)
                }
            },
            p::Expr::Compare(node) => self.comparison(node)?,
            p::Expr::IfExp(node) => {
                let condition = self.truth(&node.test)?;
                let positive = self.expression(&node.body)?;
                let positive = self.coerce(
                    positive,
                    &self.kind(&node.body)?,
                    &self.kind(expression)?,
                    span,
                )?;
                let negative = self.expression(&node.orelse)?;
                let negative = self.coerce(
                    negative,
                    &self.kind(&node.orelse)?,
                    &self.kind(expression)?,
                    span,
                )?;
                let body = b::block(
                    vec![r::Stmt {
                        id: r::DUMMY_NODE_ID,
                        kind: r::StmtKind::Expr(positive),
                        span,
                    }],
                    span,
                );
                b::expr(
                    r::ExprKind::If(
                        condition,
                        body,
                        Some(b::block_expr(vec![], Some(negative), span)),
                    ),
                    span,
                )
            }
            p::Expr::BoolOp(node) => {
                let mut values = node.values.iter().rev();
                let mut result =
                    self.expression(values.next().ok_or("empty boolean expression")?)?;
                let result_type = self.kind(expression)?;
                let last_type = self.kind(node.values.last().ok_or("empty boolean expression")?)?;
                result = self.coerce(result, &last_type, &result_type, span)?;
                for value in values {
                    let temporary = self.temporary();
                    let left = self.expression(value)?;
                    let left_type = self.kind(value)?;
                    let prefix = self.traced_binding(&temporary, None, left, &left_type, span)?;
                    let cloned = b::method(b::name(&temporary, span), "clone", vec![], span);
                    let truth = b::try_expr(
                        b::call(
                            "pyrustc_runtime::truthy",
                            vec![b::borrow(b::name(&temporary, span), span)],
                            span,
                        ),
                        span,
                    );
                    let original = self.coerce(cloned, &self.kind(value)?, &result_type, span)?;
                    let mut release = Vec::new();
                    if self.capture_graph.is_some() && left_type.graph_bearing() {
                        release.push(b::stmt(
                            b::try_expr(
                                b::method(
                                    b::name(&format!("py_graph_{temporary}"), span),
                                    "clear",
                                    vec![],
                                    span,
                                ),
                                span,
                            ),
                            span,
                        ));
                    }
                    release.push(b::stmt(
                        b::call(
                            "pyrustc_runtime::discard",
                            vec![b::name(&temporary, span)],
                            span,
                        ),
                        span,
                    ));
                    let next = b::block_expr(release, Some(result), span);
                    let (positive, negative) = if node.op == p::BoolOp::And {
                        (next, original)
                    } else {
                        (original, next)
                    };
                    let body = b::block(
                        vec![r::Stmt {
                            id: r::DUMMY_NODE_ID,
                            kind: r::StmtKind::Expr(positive),
                            span,
                        }],
                        span,
                    );
                    let conditional = b::expr(
                        r::ExprKind::If(
                            truth,
                            body,
                            Some(b::block_expr(vec![], Some(negative), span)),
                        ),
                        span,
                    );
                    result = b::block_expr(prefix, Some(conditional), span);
                }
                result
            }
            p::Expr::Call(node) => self.call(node)?,
            p::Expr::Lambda(node) => self.lambda_value(node)?,
            p::Expr::Await(node) => self.await_expression(node)?,
            p::Expr::Yield(node) => self.yield_expression(node, false)?,
            p::Expr::YieldFrom(node) => self.yield_from_expression(node)?,
            p::Expr::List(node) => {
                let values = node
                    .elts
                    .iter()
                    .map(|item| self.expression(item))
                    .collect::<Result<Vec<_>, _>>()?;
                let array = b::expr(r::ExprKind::Array(values.into()), span);
                let vector = b::call("Vec::from", vec![array], span);
                b::call("pyrustc_runtime::List::from_vec", vec![vector], span)
            }
            p::Expr::Tuple(node) => b::expr(
                r::ExprKind::Tup(
                    node.elts
                        .iter()
                        .map(|item| self.expression(item))
                        .collect::<Result<Vec<_>, _>>()?
                        .into(),
                ),
                span,
            ),
            p::Expr::Subscript(node) => {
                let receiver = self.expression(&node.value)?;
                let index = self.expression(&node.slice)?;
                match self.kind(&node.value)? {
                    Type::List(_) | Type::Dict(_, _) => {
                        b::try_expr(b::method(receiver, "get", vec![index], span), span)
                    }
                    Type::Str => b::try_expr(
                        b::call(
                            "pyrustc_runtime::str_get",
                            vec![b::borrow(receiver, span), index],
                            span,
                        ),
                        span,
                    ),
                    _ => return Err(self.error(expression, "index operation is not lowered yet")),
                }
            }
            _ => {
                return Err(
                    self.error(expression, "expression does not have a native lowering yet")
                );
            }
        };
        Ok(result)
    }

    fn comparison(&mut self, comparison: &p::ExprCompare) -> Result<Box<r::Expr>, String> {
        let span = self.span(comparison);
        let initial = self.expression(&comparison.left)?;
        let left_name = self.temporary();
        let mut prefix = self.traced_binding(
            &left_name,
            None,
            initial,
            &self.kind(&comparison.left)?,
            span,
        )?;
        let result = self.comparison_link(
            &left_name,
            &self.kind(&comparison.left)?,
            &comparison.ops,
            &comparison.comparators,
            span,
        )?;
        Ok(b::block_expr(
            std::mem::take(&mut prefix),
            Some(result),
            span,
        ))
    }

    fn identity_comparison(
        &self,
        left: Box<r::Expr>,
        right: Box<r::Expr>,
        left_type: &Type,
        right_type: &Type,
        dynamic: bool,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if let Type::Union(items) = left_type {
            let name = "py_identity_left";
            let value = b::name(name, span);
            let first = self.identity_comparison(
                b::try_expr(b::method(value.clone(), "as_a", vec![], span), span),
                right.clone(),
                &items[0],
                right_type,
                true,
                span,
            )?;
            let rest = self.identity_comparison(
                b::try_expr(b::method(value.clone(), "as_b", vec![], span), span),
                right,
                &Type::union(items[1..].to_vec()),
                right_type,
                true,
                span,
            )?;
            let branch = b::expr(
                r::ExprKind::If(
                    b::method(value, "is_a", vec![], span),
                    b::block(
                        vec![r::Stmt {
                            id: r::DUMMY_NODE_ID,
                            kind: r::StmtKind::Expr(first),
                            span,
                        }],
                        span,
                    ),
                    Some(b::block_expr(vec![], Some(rest), span)),
                ),
                span,
            );
            return Ok(b::block_expr(
                vec![b::binding(name, None, Some(left), span)],
                Some(branch),
                span,
            ));
        }
        if let Type::Union(items) = right_type {
            let name = "py_identity_right";
            let value = b::name(name, span);
            let first = self.identity_comparison(
                left.clone(),
                b::try_expr(b::method(value.clone(), "as_a", vec![], span), span),
                left_type,
                &items[0],
                true,
                span,
            )?;
            let rest = self.identity_comparison(
                left,
                b::try_expr(b::method(value.clone(), "as_b", vec![], span), span),
                left_type,
                &Type::union(items[1..].to_vec()),
                true,
                span,
            )?;
            let branch = b::expr(
                r::ExprKind::If(
                    b::method(value, "is_a", vec![], span),
                    b::block(
                        vec![r::Stmt {
                            id: r::DUMMY_NODE_ID,
                            kind: r::StmtKind::Expr(first),
                            span,
                        }],
                        span,
                    ),
                    Some(b::block_expr(vec![], Some(rest), span)),
                ),
                span,
            );
            return Ok(b::block_expr(
                vec![b::binding(name, None, Some(right), span)],
                Some(branch),
                span,
            ));
        }
        if let Some(result) =
            self.class_identity(left.clone(), right.clone(), left_type, right_type, span)?
        {
            return Ok(result);
        }
        if left_type != right_type && !(left_type.is_exception() && right_type.is_exception()) {
            if supports_identity(left_type) && supports_identity(right_type) {
                return Ok(b::try_expr(
                    b::call(
                        "pyrustc_runtime::identity_cross",
                        vec![b::borrow(left, span), b::borrow(right, span)],
                        span,
                    ),
                    span,
                ));
            }
            return Ok(b::lit_bool(false, span));
        }
        if !supports_identity(left_type) {
            if dynamic {
                return Ok(b::try_expr(
                    b::call("pyrustc_runtime::identity_unavailable", vec![], span),
                    span,
                ));
            }
            return Err(
                "identity for numeric and string values requires an explicit object representation"
                    .to_owned(),
            );
        }
        Ok(b::try_expr(
            b::call(
                "pyrustc_runtime::PyIdentity::py_is",
                vec![b::borrow(left, span), b::borrow(right, span)],
                span,
            ),
            span,
        ))
    }

    fn comparison_link(
        &mut self,
        left: &str,
        left_type: &Type,
        operators: &[p::CmpOp],
        right: &[p::Expr],
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if operators.is_empty() {
            return Ok(b::lit_bool(true, span));
        }
        let right_name = self.temporary();
        let value = self.expression(&right[0])?;
        let right_type = self.kind(&right[0])?;
        let mut left_value = b::method(b::name(left, span), "clone", vec![], span);
        let mut right_value = b::method(b::name(&right_name, span), "clone", vec![], span);
        let operator = operators[0];
        let class_comparison = if matches!(operator, p::CmpOp::Eq | p::CmpOp::NotEq) {
            self.class_equality(
                left_value.clone(),
                right_value.clone(),
                left_type,
                &right_type,
                span,
            )?
        } else {
            None
        };
        let comparison = if let Some(comparison) = class_comparison {
            comparison
        } else if matches!(operator, p::CmpOp::Is | p::CmpOp::IsNot) && right_type == Type::None {
            self.variant_test(left_value, left_type, &Type::None, span)?
        } else if matches!(operator, p::CmpOp::Is | p::CmpOp::IsNot) {
            self.identity_comparison(left_value, right_value, left_type, &right_type, false, span)
                .map_err(|error| self.error(&right[0], &error))?
        } else if matches!(operator, p::CmpOp::In | p::CmpOp::NotIn) {
            let result = if right_type == Type::Str {
                b::method(
                    right_value,
                    "contains",
                    vec![b::borrow(left_value, span)],
                    span,
                )
            } else if right_type == Type::Range {
                b::method(right_value, "contains", vec![left_value], span)
            } else if matches!(&right_type,Type::Tuple(items) if items.is_empty()) {
                b::lit_bool(false, span)
            } else {
                let element = right_type
                    .iterable_element()
                    .ok_or("membership receiver is not iterable")?;
                left_value = self.coerce(left_value, left_type, &element, span)?;
                if matches!(right_type, Type::Tuple(_)) {
                    right_value = self.coerce(
                        right_value,
                        &right_type,
                        &Type::TupleVar(Box::new(element)),
                        span,
                    )?;
                }
                if matches!(right_type, Type::Generator(..)) {
                    b::try_expr(
                        b::call(
                            "pyrustc_runtime::iterable_contains",
                            vec![b::borrow(right_value, span), b::borrow(left_value, span)],
                            span,
                        ),
                        span,
                    )
                } else {
                    b::try_expr(
                        b::method(
                            right_value,
                            "contains",
                            vec![b::borrow(left_value, span)],
                            span,
                        ),
                        span,
                    )
                }
            };
            result
        } else {
            let common = if !matches!(operator, p::CmpOp::Is | p::CmpOp::IsNot) {
                if matches!(left_type, Type::Tuple(_) | Type::TupleVar(_))
                    && matches!(&right_type, Type::Tuple(_) | Type::TupleVar(_))
                {
                    let elements = [left_type, &right_type]
                        .into_iter()
                        .flat_map(|ty| match ty {
                            Type::Tuple(items) => items.clone(),
                            Type::TupleVar(item) => vec![*item.clone()],
                            _ => unreachable!(),
                        })
                        .collect::<Vec<_>>();
                    Type::TupleVar(Box::new(if elements.is_empty() {
                        Type::None
                    } else {
                        Type::union(elements)
                    }))
                } else {
                    Type::union(vec![left_type.clone(), right_type.clone()])
                }
            } else {
                Type::union(vec![left_type.clone(), right_type.clone()])
            };
            left_value = self.coerce(left_value, left_type, &common, span)?;
            right_value = self.coerce(right_value, &right_type, &common, span)?;
            let function = match operator {
                p::CmpOp::Eq | p::CmpOp::NotEq => "equal",
                p::CmpOp::Lt => "less",
                p::CmpOp::LtE => "less_equal",
                p::CmpOp::Gt => "greater",
                p::CmpOp::GtE => "greater_equal",
                _ => unreachable!(),
            };
            b::try_expr(
                b::call(
                    &format!("pyrustc_runtime::{function}"),
                    vec![b::borrow(left_value, span), b::borrow(right_value, span)],
                    span,
                ),
                span,
            )
        };
        let comparison = if matches!(
            operator,
            p::CmpOp::NotEq | p::CmpOp::NotIn | p::CmpOp::IsNot
        ) {
            b::expr(r::ExprKind::Unary(r::UnOp::Not, comparison), span)
        } else {
            comparison
        };
        let compared = self.temporary();
        let mut prefix = self.traced_binding(&right_name, None, value, &right_type, span)?;
        prefix.push(b::binding(&compared, None, Some(comparison), span));
        if self.capture_graph.is_some() && left_type.graph_bearing() {
            prefix.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name(&format!("py_graph_{left}"), span),
                        "clear",
                        vec![],
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        prefix.push(b::stmt(
            b::call("pyrustc_runtime::discard", vec![b::name(left, span)], span),
            span,
        ));
        let rest =
            self.comparison_link(&right_name, &right_type, &operators[1..], &right[1..], span)?;
        let combined = b::binary(r::BinOpKind::And, b::name(&compared, span), rest, span);
        Ok(b::block_expr(prefix, Some(combined), span))
    }
}

fn contains_protected_block(statements: &[p::Stmt]) -> bool {
    statements.iter().any(|statement| match statement {
        p::Stmt::Try(_) | p::Stmt::With(_) | p::Stmt::AsyncWith(_) => true,
        p::Stmt::If(node) => {
            contains_protected_block(&node.body) || contains_protected_block(&node.orelse)
        }
        p::Stmt::While(node) => {
            contains_protected_block(&node.body) || contains_protected_block(&node.orelse)
        }
        p::Stmt::For(node) => {
            contains_protected_block(&node.body) || contains_protected_block(&node.orelse)
        }
        p::Stmt::AsyncFor(node) => {
            contains_protected_block(&node.body) || contains_protected_block(&node.orelse)
        }
        _ => false,
    })
}

fn function_definition(statement: &p::Stmt) -> Option<p::StmtFunctionDef> {
    match statement {
        p::Stmt::FunctionDef(function) => Some(function.clone()),
        p::Stmt::AsyncFunctionDef(function) => Some(p::StmtFunctionDef {
            range: function.range,
            name: function.name.clone(),
            args: function.args.clone(),
            body: function.body.clone(),
            decorator_list: function.decorator_list.clone(),
            returns: function.returns.clone(),
            type_comment: function.type_comment.clone(),
            type_params: function.type_params.clone(),
        }),
        _ => None,
    }
}

fn module_function_definitions(body: &[p::Stmt]) -> Vec<p::StmtFunctionDef> {
    fn collect(body: &[p::Stmt], output: &mut Vec<p::StmtFunctionDef>) {
        for statement in body {
            if let Some(function) = function_definition(statement) {
                output.push(function);
                continue;
            }
            match statement {
                p::Stmt::If(node) => {
                    collect(&node.body, output);
                    collect(&node.orelse, output);
                }
                p::Stmt::For(node) => {
                    collect(&node.body, output);
                    collect(&node.orelse, output);
                }
                p::Stmt::While(node) => {
                    collect(&node.body, output);
                    collect(&node.orelse, output);
                }
                p::Stmt::With(node) => collect(&node.body, output),
                p::Stmt::Try(node) => {
                    collect(&node.body, output);
                    collect(&node.orelse, output);
                    collect(&node.finalbody, output);
                    for handler in &node.handlers {
                        let p::ExceptHandler::ExceptHandler(handler) = handler;
                        collect(&handler.body, output);
                    }
                }
                _ => {}
            }
        }
    }
    let mut output = vec![];
    collect(body, &mut output);
    output
}

fn supports_identity(ty: &Type) -> bool {
    match ty {
        Type::Bool
        | Type::Bytes
        | Type::None
        | Type::List(_)
        | Type::TupleVar(_)
        | Type::Dict(_, _)
        | Type::DictView(_, _)
        | Type::Set(_)
        | Type::Function(_, _)
        | Type::Coroutine(_)
        | Type::Task(_)
        | Type::Class(_)
        | Type::ClassObject(_)
        | Type::Native { .. }
        | Type::ErrorType
        | Type::Traceback
        | Type::Generator(_, _, _)
        | Type::Error
        | Type::ExceptionClass(_) => true,
        Type::Union(items) => items.iter().all(supports_identity),
        _ => false,
    }
}
