#![feature(rustc_private)]
mod support_compat_reference;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

struct Case {
    directory: PathBuf,
    source: PathBuf,
}
impl Case {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-compat-formatting-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("main.py");
        fs::write(&path, source).unwrap();
        Self {
            directory,
            source: path,
        }
    }
    fn compare(&self, name: &str) {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/compat_formatting-python314.json"))
                .unwrap();
        assert!(
            fixture["reference_version"]
                .as_str()
                .unwrap()
                .starts_with("3.14.")
        );
        let source = fs::read_to_string(&self.source)
            .unwrap()
            .replace("\r\n", "\n");
        let expected = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        let warning_filter = expected
            .get("reference_warning_filter")
            .and_then(serde_json::Value::as_str);
        if let Some(filter) = warning_filter {
            assert_eq!(filter, "ignore::SyntaxWarning");
        }
        assert_eq!(
            expected["source_sha256"],
            pyrustc::package_sources::sha256(source.as_bytes())
        );
        let expected = expected["stdout"].as_str().unwrap().replace("\r\n", "\n");
        let override_python = std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
        let reference = || {
            let mut command = Command::new(override_python.as_deref().unwrap_or_else(|| {
                std::ffi::OsStr::new(if cfg!(windows) { "py" } else { "python3" })
            }));
            if cfg!(windows) && override_python.is_none() {
                command.arg("-3.14");
            }
            if let Some(filter) = warning_filter {
                command.env("PYTHONWARNINGS", filter);
            }
            command
        };
        let available = support_compat_reference::available(&mut reference());
        if override_python.is_some() {
            assert!(available, "explicit reference Python is unavailable");
        }
        if available {
            let output = deadline(
                reference()
                    .arg(&self.source)
                    .env("PYTHONIOENCODING", "utf-8"),
            );
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.stderr.is_empty());
            assert_eq!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                expected
            );
        }
        for optimize in [false, true] {
            let executable = self.directory.join(if cfg!(windows) {
                if optimize {
                    "optimized.exe"
                } else {
                    "debug.exe"
                }
            } else if optimize {
                "optimized"
            } else {
                "debug"
            });
            let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
            command
                .arg("build")
                .arg(&self.source)
                .arg("--compat-native")
                .arg("-o")
                .arg(&executable);
            if optimize {
                command.arg("-O");
            }
            let built = deadline(&mut command);
            assert!(
                built.status.success(),
                "{}",
                String::from_utf8_lossy(&built.stderr)
            );
            let hidden = self.directory.join("hidden-entry.py");
            fs::rename(&self.source, &hidden).unwrap();
            let output = deadline(
                Command::new(executable)
                    .env("PATH", "")
                    .env_remove("PYTHONHOME")
                    .env_remove("PYTHONPATH"),
            );
            fs::rename(&hidden, &self.source).unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.stderr.is_empty());
            assert_eq!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                expected
            );
        }
        assert!(!self.directory.read_dir().unwrap().any(|entry| {
            entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|extension| extension == "rs")
        }));
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}
fn deadline(command: &mut Command) -> Output {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= until {
            let _ = child.kill();
            panic!("native operations regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
macro_rules! oracle {
    ($test:ident, $name:literal) => {
        #[test]
        fn $test() {
            Case::new(include_str!(concat!(
                "fixtures/compat_formatting/",
                $name,
                ".py"
            )))
            .compare($name);
        }
    };
}
oracle!(formatting_values_and_unicode_fields_match_python, "basics");
oracle!(
    conversion_nested_spec_and_custom_slots_match_python,
    "order"
);
oracle!(formatting_typed_errors_match_python, "errors");
oracle!(
    pep701_quotes_backslashes_and_comments_match_python,
    "pep701"
);
oracle!(
    template_literals_metadata_nested_values_and_closures_match_python,
    "templates"
);
oracle!(
    template_values_are_evaluated_once_without_eager_conversion,
    "template_order"
);
oracle!(
    unicode_join_iterator_hint_order_and_error_priority_match_python,
    "join"
);
oracle!(
    generator_expression_evaluation_is_lazy_and_outer_iterator_is_eager,
    "generators"
);
oracle!(
    generator_expression_scopes_and_shared_cells_match_python,
    "generator_scope"
);
oracle!(
    generator_expression_preserves_native_frame_and_code_identity,
    "generator_frames"
);
oracle!(
    generator_expression_send_errors_and_pep479_match_python,
    "generator_errors"
);
oracle!(
    assertions_preserve_lazy_message_builtin_identity_and_exception_context,
    "assertions"
);
oracle!(
    expanded_calls_preserve_argument_order_and_native_values,
    "call_expansion"
);
oracle!(
    expanded_call_error_priority_matches_python,
    "call_expansion_errors"
);
oracle!(
    native_set_values_operators_aliases_and_iteration_match_python,
    "sets"
);
oracle!(
    assignment_expressions_preserve_value_scope_cells_and_short_circuiting,
    "named_expressions"
);
oracle!(
    deletion_preserves_partial_changes_shared_cells_and_descriptors,
    "deletion"
);
oracle!(
    dictionary_unpacking_preserves_order_overwrites_live_keys_and_errors,
    "dictionary_unpacking"
);
oracle!(
    eager_comprehensions_preserve_pep709_scopes_filters_and_order,
    "eager_comprehensions"
);
oracle!(
    eager_comprehensions_use_existing_frames_and_restore_live_proxies,
    "comprehension_frames"
);
oracle!(
    attribute_builtins_preserve_descriptor_fallback_and_error_identity,
    "attribute_builtins"
);
oracle!(
    frame_builtins_preserve_globals_alias_and_optimized_local_snapshots,
    "frame_builtins"
);
oracle!(
    starred_displays_preserve_iteration_hints_prefix_groups_and_errors,
    "starred_displays"
);
oracle!(
    native_coroutine_factories_preserve_laziness_frames_cells_and_return_values,
    "coroutines"
);
oracle!(
    native_coroutine_errors_cleanup_and_pep479_match_python,
    "coroutine_errors"
);
oracle!(
    await_without_suspension_preserves_composition_protocols_defaults_and_cleanup,
    "awaits"
);
oracle!(
    async_for_with_without_suspension_preserve_iteration_flow_and_cleanup,
    "async_protocols"
);
oracle!(
    async_for_with_protocol_error_stages_and_causes_match_python,
    "async_protocol_errors"
);
oracle!(
    ellipsis_literal_preserves_singleton_type_constructor_and_rebinding,
    "ellipsis"
);
oracle!(
    list_slice_mutation_preserves_aliases_callback_order_and_partial_changes,
    "slice_mutation"
);
oracle!(
    unicode_percent_formatting_preserves_native_values_mapping_and_width,
    "percent"
);
oracle!(
    unicode_percent_formatting_preserves_protocol_errors_and_callbacks,
    "percent_errors"
);
oracle!(
    native_generator_functions_preserve_send_return_cells_loops_and_frames,
    "generator_functions"
);
oracle!(
    native_generator_function_errors_preserve_throw_close_and_pep479,
    "generator_function_errors"
);
oracle!(
    native_await_suspension_preserves_delegation_send_aliases_frames_and_loops,
    "await_suspension"
);
oracle!(
    native_await_suspension_errors_preserve_throw_close_and_completion,
    "await_suspension_errors"
);
oracle!(
    native_generator_delegation_preserves_iteration_send_and_return,
    "generator_delegation"
);
oracle!(
    native_generator_delegation_errors_preserve_throw_close_and_type_checks,
    "generator_delegation_errors"
);
oracle!(
    suspended_finally_preserves_pending_returns_loops_and_cleanup,
    "resumable_finally"
);
oracle!(
    suspended_finally_preserves_exception_context_close_and_reraise,
    "resumable_finally_errors"
);
oracle!(
    suspended_with_preserves_bound_exit_values_nested_cleanup_and_close,
    "resumable_with"
);
oracle!(
    suspended_with_preserves_original_errors_suppression_and_failed_enter,
    "resumable_with_errors"
);
oracle!(
    suspended_except_preserves_owned_errors_alias_cleanup_else_and_loops,
    "resumable_except"
);
oracle!(
    suspended_except_preserves_selection_context_reraise_and_close,
    "resumable_except_errors"
);
oracle!(
    starred_assignment_preserves_nested_targets_list_values_and_iteration_order,
    "starred_assignment"
);
oracle!(
    async_builtins_preserve_real_awaitable_identity_and_defaults,
    "async_builtins"
);
oracle!(
    async_builtin_errors_preserve_acquisition_drive_and_call_protocols,
    "async_builtins_errors"
);
oracle!(
    multiple_generator_clauses_preserve_laziness_cells_frames_and_prepared_iterator,
    "generator_multiple"
);
oracle!(
    multiple_generator_clause_errors_preserve_traceback_and_context,
    "generator_multiple_errors"
);
oracle!(
    truth_reductions_preserve_lazy_iteration_short_circuiting_and_error_identity,
    "truth_reductions"
);
oracle!(
    class_base_resolution_preserves_mro_entries_metaclass_order_and_original_bases,
    "class_base_resolution"
);
oracle!(
    match_values_preserve_subject_identity_comparison_order_guards_and_capture_scopes,
    "match_values"
);
oracle!(
    nested_await_operands_preserve_call_order_branches_aliases_and_unwinding,
    "await_operands"
);
oracle!(
    async_comprehensions_preserve_cells_iteration_awaits_frame_and_cleanup,
    "async_comprehensions"
);
oracle!(
    match_classes_preserve_extraction_order_nested_captures_and_native_errors,
    "match_classes"
);
oracle!(
    subclass_checks_preserve_lazy_class_info_metaclass_hooks_and_errors,
    "subclass_checks"
);

#[test]
fn await_contexts_reject_nested_sync_bodies_and_async_generator_shapes() {
    for source in [
        "value = await ready()\n",
        "def f():\n return await ready()\n",
        "def f():\n return call(value=await ready())\n",
        "async def f():\n def inner():\n  return await ready()\n",
        "async def f():\n value = lambda: await ready()\n",
        "async def f():\n class C:\n  value = await ready()\n",
        "async def f():\n return (await ready(item) for item in [1])\n",
    ] {
        assert!(
            pyrustc::compat_codegen::parse(source, "await-context.py").is_err(),
            "{source}"
        );
    }
    for source in [
        "async def f():\n def inner(value=await ready()):\n  return value\n",
        "async def f():\n return [await ready(item) for item in [1]]\n",
        "async def f():\n return (item for item in await ready())\n",
    ] {
        pyrustc::compat_codegen::parse(source, "await-context.py").unwrap();
    }
}

#[test]
fn comprehension_assignment_rejects_iteration_rebinding_and_iterable_assignment() {
    for source in [
        "g = ((i := 0) for i in [1])\n",
        "g = (i for i in (x := [1]))\n",
    ] {
        let error = pyrustc::compat_codegen::parse(source, "walrus.py").unwrap_err();
        assert!(error.contains("assignment expression"), "{error}");
    }
}

#[test]
fn match_rejects_invalid_bindings_unreachable_cases_and_unimplemented_shapes() {
    for source in [
        "match value:\n case (1 as left) | (2 as right): pass\n",
        "match value:\n case _ | 1: pass\n",
        "match value:\n case name: pass\n case 1: pass\n",
        "match value:\n case (1 as name) as name: pass\n",
        "match value:\n case [first, first]: pass\n",
        "match value:\n case {'key': capture, **capture}: pass\n",
        "match value:\n case Class(capture, other=capture): pass\n",
        "def suspended(value):\n match value:\n  case 1 if (yield value): yield value\n",
        "match 1:\n case _: yield 1\n",
        "match 1:\n case _: from __future__ import annotations\n",
    ] {
        assert!(
            pyrustc::compat_codegen::parse(source, "patterns.py").is_err(),
            "{source}"
        );
    }
}

#[test]
fn native_sys_flags_tuple_shape_readonly_fields_and_constructor_errors_match_python() {
 Case::new(include_str!("fixtures/compat_formatting/sys_flags.py")).compare("sys_flags");
}

#[test]
fn native_arbitrary_integer_ranges_preserve_lazy_iteration_slices_and_index_callbacks() {
 Case::new(include_str!("fixtures/compat_formatting/ranges.py")).compare("ranges");
}

#[test]
fn native_time_clocks_sleep_and_conversion_errors_match_python() {
 Case::new(include_str!("fixtures/compat_formatting/native_time.py")).compare("native_time");
}
#[test]
fn native_calendar_struct_sequence_and_conversion_errors_match_python() {
 Case::new(include_str!("fixtures/compat_formatting/native_calendar.py")).compare("native_calendar");
}
#[test]
fn native_divmod_integer_float_and_paired_slots_match_python() {
 Case::new(include_str!("fixtures/compat_formatting/native_divmod.py")).compare("native_divmod");
}
#[test]
fn native_round_exact_decimal_and_custom_slots_match_python() {
 Case::new(include_str!("fixtures/compat_formatting/native_round.py")).compare("native_round");
}
oracle!(native_bytearray_storage_and_live_iteration_match_python, "native_bytearray");
oracle!(native_memory_views_share_buffers_and_enforce_release_match_python, "native_memory_views");
oracle!(native_deque_bounded_mutation_and_iterators_match_python, "native_deque");
oracle!(native_file_descriptors_match_python, "native_file_descriptors");
oracle!(native_io_memory_matches_python, "native_io_memory");
oracle!(native_io_layers_match_python, "native_io_layers");
oracle!(native_sum_compensation_and_callbacks_match_python, "native_sum");
oracle!(native_sqlite_dbapi_transactions_callbacks_and_rows_match_python, "native_sqlite_dbapi");
oracle!(native_text_codecs_preserve_utf8_and_codec_argument_binding, "native_text_codecs");
oracle!(native_callable_uses_type_slots_and_never_invokes_descriptors, "native_callable");
oracle!(native_hex_preserves_index_and_arbitrary_precision, "native_int_hex");
oracle!(exact_primitive_descriptor_lookup_reports_attribute_absence, "native_primitive_descriptors");
oracle!(native_integer_bit_length_uses_the_absolute_magnitude, "native_int_bit_length");
oracle!(native_mapping_length_descriptor_reads_live_dictionary_storage, "native_dict_len");
oracle!(stdlib_code_points_extrema_fromkeys_match_python, "native_stdlib_builtins");
oracle!(native_first_class_slice_objects_and_overrides_match_python, "native_slice_objects");

#[test]
fn scalar_string_interning_preserves_live_identity_and_module_receivers() {
 Case::new(include_str!("fixtures/compat_formatting/interned_strings.py")).compare("interned_strings");
}
