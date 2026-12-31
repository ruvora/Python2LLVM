use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/backend/string_support.c");
    println!("cargo:rerun-if-changed=src/backend/list_support.c");
    println!("cargo:rerun-if-changed=src/backend/list_support.h");
    println!("cargo:rerun-if-changed=src/backend/dict_support.c");
    println!("cargo:rerun-if-changed=src/backend/dict_support.h");
    println!("cargo:rerun-if-changed=src/backend/strdict_support.c");
    println!("cargo:rerun-if-changed=src/backend/strdict_support.h");
    println!("cargo:rerun-if-changed=src/backend/siphash.h");
    println!("cargo:rerun-if-changed=src/backend/ref_list_support.c");
    println!("cargo:rerun-if-changed=src/backend/ref_list_support.h");
    println!("cargo:rerun-if-changed=src/backend/record_list_support.c");
    println!("cargo:rerun-if-changed=src/backend/record_owner.h");
    println!("cargo:rerun-if-changed=src/backend/string_owner.h");
    println!("cargo:rerun-if-changed=src/backend/json_syntax_support.c");
    println!("cargo:rerun-if-changed=src/backend/json_syntax.h");
    println!("cargo:rerun-if-changed=src/backend/json_utf8.h");
    println!("cargo:rerun-if-changed=src/backend/json_scalar_output_support.c");
    println!("cargo:rerun-if-changed=src/backend/json_scalar_output.h");
    println!("cargo:rerun-if-changed=src/backend/bytes_support.c");
    println!("cargo:rerun-if-changed=src/backend/startup_environment_support.c");
    println!("cargo:rerun-if-changed=src/backend/bytes_support.h");
    println!("cargo:rerun-if-changed=src/backend/io_support.c");
    println!("cargo:rerun-if-changed=src/backend/io_support.h");
    println!("cargo:rerun-if-changed=src/backend/io_reactor.c");
    println!("cargo:rerun-if-changed=src/backend/io_reactor.h");
    println!("cargo:rerun-if-changed=src/backend/io_task_support.c");
    println!("cargo:rerun-if-changed=src/backend/io_task_support.h");
    println!("cargo:rerun-if-env-changed=CC");
    if env::var_os("CARGO_FEATURE_LLVM").is_none()
        || env::var("TARGET").as_deref() != Ok("x86_64-unknown-linux-gnu")
    {
        return;
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for kind in ["startup_environment", "string", "list", "dict", "strdict", "ref_list", "ref_elements", "ref_string",
        "error_string", "ref_error_string", "json_syntax", "json_scalar_output", "bytes", "io", "io_reactor", "io_task",
        "service_json_scalar_output", "strrefdict", "strpackeddict", "record_list", "record_dict", "compound_record_dict", "strrecord_dict", "strrecord_dict_uncached"] {
        let mut command = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()));
        let source = match kind {
            "ref_string" | "error_string" | "ref_error_string" => {
                if kind != "error_string" {
                    command.arg("-DPYR_REFERENCE_LIST_STRINGS");
                }
                if kind != "ref_string" {
                    command.arg("-DPYR_EXPLICIT_ERROR_MESSAGES");
                }
                "string"
            }
            "strrefdict" | "strpackeddict" => {
                command.arg("-DPYR_STRDICT_REFERENCE_VALUES");
                if kind == "strpackeddict" {
                    command.arg("-DPYR_STRDICT_PACKED_VALUES");
                }
                "strdict"
            }
            "service_json_scalar_output" => {
                command.arg("-DPYR_SERVICE_JSON_OUTPUT");
                "json_scalar_output"
            }
            "ref_elements" => {
                command.arg("-DPYR_REF_ELEMENT_EXPORTS");
                "ref_list"
            }
            "record_dict" | "compound_record_dict" => {
                command.arg("-DPYR_DICT_RECORD_VALUES");
                if kind == "compound_record_dict" {
                    command.arg("-DPYR_DICT_COMPOUND_VALUES");
                }
                "dict"
            }
            "strrecord_dict" | "strrecord_dict_uncached" => {
                command.arg("-DPYR_STRDICT_RECORD_VALUES");
                if kind == "strrecord_dict_uncached" {
                    command.arg("-DPYR_STRDICT_NO_STATIC_HASH");
                }
                "strdict"
            }
            _ => kind,
        };
        let status = command.args([
                "-std=c11",
                "-O2",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-fPIC",
                "-ffunction-sections",
                "-c",
            ])
            .arg(if kind == "io_reactor" { "src/backend/io_reactor.c".to_owned() }
                else { format!("src/backend/{source}_support.c") })
            .arg("-o")
            .arg(output.join(format!("native-{kind}.o")))
            .status()
            .expect("start native support compiler");
        assert!(status.success(), "native {kind} support compilation failed");
    }
}
