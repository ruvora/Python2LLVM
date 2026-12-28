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
    println!("cargo:rerun-if-env-changed=CC");
    if env::var_os("CARGO_FEATURE_LLVM").is_none()
        || env::var("TARGET").as_deref() != Ok("x86_64-unknown-linux-gnu")
    {
        return;
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for kind in ["string", "list", "dict", "strdict", "ref_list", "ref_elements", "ref_string",
        "strrefdict", "strpackeddict", "record_list", "record_dict", "compound_record_dict", "strrecord_dict", "strrecord_dict_uncached"] {
        let mut command = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()));
        let source = match kind {
            "ref_string" => {
                command.arg("-DPYR_REFERENCE_LIST_STRINGS");
                "string"
            }
            "strrefdict" | "strpackeddict" => {
                command.arg("-DPYR_STRDICT_REFERENCE_VALUES");
                if kind == "strpackeddict" {
                    command.arg("-DPYR_STRDICT_PACKED_VALUES");
                }
                "strdict"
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
            .arg(format!("src/backend/{source}_support.c"))
            .arg("-o")
            .arg(output.join(format!("native-{kind}.o")))
            .status()
            .expect("start native support compiler");
        assert!(status.success(), "native {kind} support compilation failed");
    }
}
