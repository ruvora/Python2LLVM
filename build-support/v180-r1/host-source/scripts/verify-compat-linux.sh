#!/bin/sh
set -eu
export RUST_TEST_THREADS=${RUST_TEST_THREADS:-2}
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
pyrustc_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$pyrustc_root"
pyrustc_artifacts=${PYRUSTC_COMPAT_ARTIFACT_DIR:-/compat-verification}
mkdir -p "$pyrustc_artifacts"

sh scripts/cargo.sh test -p pyrustc --example write_web_notices --locked
sh scripts/cargo.sh test -p pyrustc --example write_python_notices --locked
sh scripts/cargo.sh test -p pyrustc-web-compat-runtime --locked
sh scripts/cargo.sh test -p pyrustc --lib --locked compat_parser
sh scripts/cargo.sh test -p pyrustc --locked --test compat_imports \
    --test compat_codegen --test compat_classes --test compat_module_codegen \
    --test compat_operations --test compat_protected --test compat_formatting \
    --test compat_function_attributes --test compat_closures --test compat_metadata \
    --test compat_annotations --test compat_annotation_owners --test compat_nested_classes \
    --test compat_generator_functions --test compat_type_parameters \
    --test compat_context_vars --test compat_function_type \
    --test compat_match_suspension --test compat_comprehension_callables \
    --test compat_for_await --test compat_descriptor_subtypes \
    --test compat_module_batches --test compat_project_emission --test compat_module_steps \
    --test compat_rust_module_layout --test compat_literal_data \
    --test compat_collection_patterns --test compat_dictionary_views \
    --test compat_getset_descriptors --test compat_abc \
    --test compat_itertools --test compat_operator --test compat_warning_categories \
    --test compat_native_math --test compat_sre \
    --test compat_native_iterators --test compat_int_subclasses --test compat_tuple_subclasses \
    --test compat_starmap --test compat_original_datetime \
    --test compat_dynamic_class_attribute --test compat_weakref --test compat_list_subclasses \
    --test compat_concrete_iterators --test compat_reversed

pyrustc_fixture=${PYRUSTC_COMPAT_FIXTURE:-compiler/tests/fixtures/compat_formatting/basics.py}
sh scripts/cargo.sh run -p pyrustc --release --locked -- build \
    "$pyrustc_fixture" --compat-native -O \
    -o "$pyrustc_artifacts/app"
env -i PATH=/nonexistent "$pyrustc_artifacts/app" > "$pyrustc_artifacts/stdout.txt"
ldd "$pyrustc_artifacts/app" > "$pyrustc_artifacts/dependencies.txt"
if grep -E 'libpython|rustc_driver|not found' "$pyrustc_artifacts/dependencies.txt"; then
    echo 'unexpected native application dependency' >&2
    exit 1
fi
sha256sum "$pyrustc_artifacts/app" target/release/pyrustc Cargo.lock Dockerfile \
    scripts/verify-compat-linux.sh scripts/cargo.sh rust-toolchain.toml \
    "$pyrustc_fixture" > "$pyrustc_artifacts/artifacts.sha256"
find compiler runtime sdk-example web-runtime web-db web-compat-core web-compat-runtime web-compat-server \
    -type f -print0 | sort -z | xargs -0 sha256sum > "$pyrustc_artifacts/source-inputs.sha256"
rustc +nightly-2026-12-03 -vV > "$pyrustc_artifacts/rustc.txt"
echo 'Native compatibility subset verified on Linux; original frameworks remain a separate incomplete gate.'
