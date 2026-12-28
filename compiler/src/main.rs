#![feature(rustc_private)]

use pyrustc::backend::{self, BuildOptions};
use pyrustc::modules;
use std::path::PathBuf;

fn execute() -> Result<i32, String> {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    if arguments.is_empty() || matches!(arguments[0].as_str(), "--help" | "-h") {
        println!(
            "pyrustc <check|build|run|inspect> input.py [-O] [-o output] [--emit typed-ir|native-plan|mir|llvm-ir] [--compat-native | --strict-ownership] [--package-sources inventory.json] [--include-module dotted.name ...] [--target x86_64-pc-windows-gnu|x86_64-pc-windows-msvc|x86_64-unknown-linux-gnu]"
        );
        return Ok(0);
    }
    if arguments[0] == "--version" {
        println!("pyrustc {} (nightly-2026-12-03)", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    let command = &arguments[0];
    if !matches!(command.as_str(), "check" | "build" | "run" | "inspect") {
        return Err(format!("unknown command {command:?}"));
    }
    let input = arguments.get(1).ok_or("a Python input file is required")?;
    let mut optimize = false;
    let mut output = None;
    let mut emit = None;
    let mut target = None;
    let mut package_sources = None;
    let mut console_entry = None;
    let mut included_modules = Vec::new();
    let mut compat_native = false;
    let mut strict_ownership = false;
    let mut program_arguments = Vec::new();
    let mut index = 2;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "-O" => optimize = true,
            "--compat-native" => compat_native = true,
            "--strict-ownership" => strict_ownership = true,
            "-o" | "--output" => {
                index += 1;
                output = Some(PathBuf::from(
                    arguments.get(index).ok_or("output path is missing")?,
                ));
            }
            "--emit" => {
                index += 1;
                emit = Some(
                    arguments
                        .get(index)
                        .ok_or("emit format is missing")?
                        .clone(),
                );
            }
            "--target" => {
                index += 1;
                target = Some(
                    arguments
                        .get(index)
                        .ok_or("target triple is missing")?
                        .clone(),
                );
            }
            "--package-sources" => {
                index += 1;
                package_sources = Some(PathBuf::from(
                    arguments
                        .get(index)
                        .ok_or("package source inventory path is missing")?,
                ));
            }
            "--include-module" => {
                index += 1;
                included_modules.push(arguments.get(index).ok_or("module name is missing")?.clone());
            }
            "--console-entry" => {
                index += 1;
                console_entry = Some(arguments.get(index).ok_or("console entry is missing")?);
            }
            "--" => {
                program_arguments.extend_from_slice(&arguments[index + 1..]);
                break;
            }
            option => return Err(format!("unknown option {option:?}")),
        }
        index += 1;
    }
    if !compat_native && !included_modules.is_empty() {
        return Err("--include-module requires --compat-native".into());
    }
    if !compat_native && console_entry.is_some() {
        return Err("--console-entry requires --compat-native".into());
    }
    if compat_native && strict_ownership {
        return Err("--strict-ownership requires the typed compilation path".into());
    }
    let selected_target = pyrustc::platform::resolve_target(target.as_deref())?;
    let trace_phases = std::env::var_os("PYRUSTC_TRACE_PHASES").is_some();
    let parsing_started = std::time::Instant::now();
    let (program, compat_program) = if compat_native {
        let inventory = package_sources
            .as_deref()
            .map(pyrustc::package_sources::SourceInventory::load)
            .transpose()?;
        let input_path = PathBuf::from(input);
        let program = if let Some(entry) = console_entry {
            let (module, callable) = entry.split_once(':').ok_or("expected --console-entry module:function")?;
            pyrustc::compat_codegen::parse_console_project(
                &input_path, module, callable, inventory.as_ref(), &included_modules,
            )?
        } else {
            pyrustc::compat_codegen::parse_project_with_modules(
                &input_path, inventory.as_ref(), &included_modules,
            )?
        };
        (None, Some(program))
    } else {
        let loaded = if let Some(path) = package_sources {
            let inventory = pyrustc::package_sources::SourceInventory::load(&path)?;
            modules::load_project_with_sources(&PathBuf::from(input), inventory)
        } else {
            modules::load_project(&PathBuf::from(input))
        };
        let program = loaded
            .and_then(|project| project.analyze())
            .and_then(|mut program| {
                if strict_ownership {
                    pyrustc::ownership::enforce_strict(&mut program)?;
                }
                Ok(program)
            })
            .map_err(|diagnostics| {
                diagnostics
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n")
            })?;
        (Some(program), None)
    };
    if trace_phases {
        let modules = compat_program.as_ref().and_then(|p|p.graph.as_ref()).map_or(1,|g|g.modules.len());
        eprintln!("pyrustc-phase parse-project {:.3}s modules={modules}", parsing_started.elapsed().as_secs_f64());
    }
    if command == "inspect" && emit.as_deref() == Some("native-plan") {
        let compat = compat_program.as_ref().ok_or("native-plan inspection requires --compat-native")?;
        let plan = pyrustc::native_request_plan::inspect(compat);
        let rendered = serde_json::to_string_pretty(&plan).map_err(|error| error.to_string())?;
        if let Some(path) = output {
            std::fs::write(path, rendered + "\n").map_err(|error| error.to_string())?;
        } else {
            println!("{rendered}");
        }
        return Ok(0);
    }
    if command == "inspect" && emit.as_deref().unwrap_or("typed-ir") == "typed-ir" {
        if let Some(compat) = &compat_program {
            println!("experimental native compatibility AST {:#?}", compat.body);
            return Ok(0);
        }
        let program = program.as_ref().expect("typed program");
        println!(
            "functions {:#?}\nglobals {:#?}\ngeneric instances {:#?}\nstack-owned lists {:#?}\nstack-owned maps {:#?}\njoined read loops {:#?}\nbatched worker spawns {:#?}\nstable functions {:#?}\nfunction effects {:#?}\nentry-owned scalars {:#?}\nNaN identity observed {}\nexpression types {:#?}",
            program.functions,
            program.globals,
            program.generic_instances,
            pyrustc::ownership::report(&program),
            pyrustc::ownership::owned_map_report(&program),
            pyrustc::join_reads::report(&program),
            pyrustc::join_reads::append_batches(&program),
            pyrustc::stable_functions::report(&program),
            pyrustc::ownership::summaries(&program),
            pyrustc::entry_ownership::report(&program),
            pyrustc::ownership::needs_nan_identity(&program),
            program.expression_types
        );
        return Ok(0);
    }
    if command == "inspect" && !matches!(emit.as_deref(), Some("mir" | "llvm-ir")) {
        return Err("inspect supports typed-ir, native-plan, mir, and llvm-ir".to_owned());
    }
    if command != "inspect" && emit.is_some() {
        return Err("--emit requires inspect".to_owned());
    }
    let input_path = PathBuf::from(input);
    let stem = input_path.file_stem().ok_or("input has no file name")?;
    let default_output = if command == "check" {
        std::env::temp_dir().join(format!("pyrustc-check-{}.rmeta", std::process::id()))
    } else {
        let extension = match emit.as_deref() {
            Some("mir") => Some("mir"),
            Some("llvm-ir") => Some("ll"),
            _ => pyrustc::platform::executable_extension(selected_target),
        };
        let path = PathBuf::from("dist").join(stem);
        extension.map_or_else(|| path.clone(), |extension| path.with_extension(extension))
    };
    let output_path = output.unwrap_or(default_output);
    let effective_emit = if command == "check" {
        Some("metadata".to_owned())
    } else {
        emit
    };
    let options = BuildOptions {
        output: output_path.clone(),
        optimize,
        emit: effective_emit,
        target,
    };
    if let Some(compat) = compat_program {
        backend::compile_compat(compat, options)?;
    } else {
        backend::compile(program.expect("typed program"), options)?;
    }
    if command == "check" {
        std::fs::remove_file(&output_path).map_err(|error| error.to_string())?;
        println!("checked {input}");
        return Ok(0);
    }
    if command == "run" {
        let executable = std::fs::canonicalize(&output_path).map_err(|error| error.to_string())?;
        let result = std::process::Command::new(executable)
            .args(program_arguments)
            .status()
            .map_err(|error| error.to_string())?;
        return Ok(result.code().unwrap_or(1));
    }
    println!("built {}", output_path.display());
    Ok(0)
}

fn main() {
    match execute() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
