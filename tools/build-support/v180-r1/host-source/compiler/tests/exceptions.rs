#![feature(rustc_private)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_CASE: AtomicU64 = AtomicU64::new(0);

struct NativeCase {
    directory: PathBuf,
    input: PathBuf,
}

impl NativeCase {
    fn new(source: &str) -> Self {
        let directory = std::env::temp_dir().join(format!(
            "pyrustc-exceptions-{}-{}",
            std::process::id(),
            NEXT_CASE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        let input = directory.join("main.py");
        fs::write(&input, source).unwrap();
        Self { directory, input }
    }

    fn run(&self, optimize: bool) -> Output {
        let executable = self.directory.join(if optimize {
            "optimized.exe"
        } else {
            "debug.exe"
        });
        let mut compiler = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        compiler
            .arg("build")
            .arg(&self.input)
            .arg("-o")
            .arg(&executable);
        if optimize {
            compiler.arg("-O");
        }
        let built = compiler.output().unwrap();
        assert!(
            built.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&built.stdout),
            String::from_utf8_lossy(&built.stderr)
        );
        Command::new(executable).env("PATH", "").output().unwrap()
    }
}

impl Drop for NativeCase {
    fn drop(&mut self) {
        if !std::thread::panicking()
            && self.directory.parent() == Some(std::env::temp_dir().as_path())
        {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

fn stdout(source: &str, expected: &str) {
    let case = NativeCase::new(source);
    let result = case.run(false);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&result.stdout).replace("\r\n", "\n"),
        expected
    );
    assert!(
        result.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn arithmetic_errors_are_caught_and_else_runs_only_after_normal_body() {
    stdout(
        "i: int\nfor i in range(2):\n    try:\n        print(10 // i)\n    except (ValueError, ZeroDivisionError):\n        print('caught')\n    else:\n        print('normal')\n    finally:\n        print('cleanup')\n",
        "caught\ncleanup\n10\nnormal\ncleanup\n",
    );
}

#[test]
fn function_locals_initialize_across_caught_errors() {
    stdout(
        "def divide(value: int) -> int:\n    result: int\n    try:\n        result = 10 // value\n    except ZeroDivisionError as error:\n        print(str(error))\n        result = 0\n    return result\nprint(divide(0), divide(2))\n",
        "integer division or modulo by zero\n0 5\n",
    );
}

#[test]
fn finally_preserves_return_values_and_can_override_them() {
    stdout(
        "def original() -> int:\n    try:\n        return 1\n    finally:\n        print('first cleanup')\ndef override() -> int:\n    try:\n        return 2\n    finally:\n        return 3\nprint(original(), override())\n",
        "first cleanup\n1 3\n",
    );
}

#[test]
fn finally_return_overrides_pending_errors() {
    stdout(
        "def recover() -> int:\n    try:\n        raise ValueError('ignored')\n    finally:\n        return 7\nprint(recover())\n",
        "7\n",
    );
}

#[test]
fn nested_finally_executes_in_order_before_return() {
    stdout(
        "def run() -> int:\n    try:\n        try:\n            return 4\n        finally:\n            print('inner')\n    finally:\n        print('outer')\nprint(run())\n",
        "inner\nouter\n4\n",
    );
}

#[test]
fn break_overridden_by_finally_continue_preserves_loop_else() {
    stdout(
        "i: int\nfor i in range(3):\n    try:\n        break\n    finally:\n        print(i)\n        continue\nelse:\n    print('completed')\n",
        "0\n1\n2\ncompleted\n",
    );
}

#[test]
fn final_break_exits_loop_and_suppresses_loop_else() {
    stdout(
        "i: int\nfor i in range(3):\n    try:\n        if i == 1:\n            break\n        print('body')\n    finally:\n        print('cleanup', i)\nelse:\n    print('unexpected')\nprint('done')\n",
        "body\ncleanup 0\ncleanup 1\ndone\n",
    );
}

#[test]
fn loops_inside_try_keep_their_own_break_target() {
    stdout(
        "i: int\ntry:\n    for i in range(3):\n        print(i)\n        break\n    print('after loop')\nfinally:\n    print('cleanup')\n",
        "0\nafter loop\ncleanup\n",
    );
}

#[test]
fn bare_raise_survives_a_function_call_and_nested_handlers() {
    stdout(
        "def reraiser() -> None:\n    raise\ntry:\n    try:\n        raise ValueError('original')\n    except ValueError:\n        reraiser()\nexcept ValueError as error:\n    print(str(error))\n",
        "original\n",
    );
}

#[test]
fn assertion_messages_are_evaluated_only_on_failure() {
    stdout(
        "def message() -> str:\n    print('message evaluated')\n    return 'failed'\nassert True, message()\ntry:\n    assert False, message()\nexcept AssertionError as error:\n    print(str(error))\n",
        "message evaluated\nfailed\n",
    );
}

#[test]
fn errors_from_else_are_caught_only_by_outer_handlers() {
    stdout(
        "try:\n    try:\n        print('body')\n    except ValueError:\n        print('unexpected inner')\n    else:\n        raise ValueError('else error')\n    finally:\n        print('inner cleanup')\nexcept ValueError as error:\n    print(str(error))\n",
        "body\ninner cleanup\nelse error\n",
    );
}

#[test]
fn bare_raise_in_finally_reraises_pending_exception() {
    stdout(
        "try:\n    try:\n        raise ValueError('pending')\n    finally:\n        print('cleanup')\n        raise\nexcept ValueError as error:\n    print(str(error))\n",
        "cleanup\npending\n",
    );
}

#[test]
fn explicit_causes_and_context_are_visible_in_unhandled_errors() {
    let case = NativeCase::new(
        "try:\n    raise ValueError('first')\nexcept ValueError as error:\n    raise RuntimeError('second') from error\n",
    );
    let output = case.run(false);
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("ValueError: first"), "{error}");
    assert!(error.contains("direct cause"), "{error}");
    assert!(error.contains("RuntimeError: second"), "{error}");
}

#[test]
fn debug_and_optimized_exception_cleanup_agree() {
    let case = NativeCase::new(
        "def run(value: int) -> int:\n    try:\n        return 10 // value\n    except ZeroDivisionError:\n        return 0\n    finally:\n        print('cleanup')\nprint(run(0), run(2))\n",
    );
    let debug = case.run(false);
    let optimized = case.run(true);
    assert!(
        debug.status.success(),
        "{}",
        String::from_utf8_lossy(&debug.stderr)
    );
    assert!(
        optimized.status.success(),
        "{}",
        String::from_utf8_lossy(&optimized.stderr)
    );
    assert_eq!(debug.stdout, optimized.stdout);
    assert_eq!(debug.stderr, optimized.stderr);
}

#[test]
fn nested_handler_restores_the_outer_active_exception() {
    stdout(
        "try:\n    try:\n        raise ValueError('outer')\n    except ValueError:\n        try:\n            raise TypeError('inner')\n        except TypeError:\n            print('inner caught')\n        raise\nexcept ValueError as error:\n    print(str(error))\n",
        "inner caught\nouter\n",
    );
}

#[test]
fn absent_active_exception_becomes_a_catchable_runtime_error() {
    stdout(
        "try:\n    raise\nexcept RuntimeError as error:\n    print(str(error))\n",
        "no active exception to reraise\n",
    );
}

#[test]
fn implicit_context_and_explicit_suppression_are_preserved() {
    let implicit = NativeCase::new(
        "try:\n    raise ValueError('original')\nexcept ValueError:\n    print(1 // 0)\n",
    )
    .run(false);
    assert!(!implicit.status.success());
    let implicit_error = String::from_utf8_lossy(&implicit.stderr);
    assert!(
        implicit_error.contains("ValueError: original"),
        "{implicit_error}"
    );
    assert!(
        implicit_error.contains("During handling"),
        "{implicit_error}"
    );
    let suppressed = NativeCase::new("try:\n    raise ValueError('original')\nexcept ValueError:\n    raise RuntimeError('replacement') from None\n").run(false);
    assert!(!suppressed.status.success());
    let suppressed_error = String::from_utf8_lossy(&suppressed.stderr);
    assert!(
        !suppressed_error.contains("ValueError: original"),
        "{suppressed_error}"
    );
    assert!(
        suppressed_error.contains("RuntimeError: replacement"),
        "{suppressed_error}"
    );
}

#[test]
fn custom_exception_classes_preserve_c3_matching_identity_and_type_names() {
    let case = NativeCase::new(
        "class ApplicationError(Exception):\n    pass\nclass InvalidValue(ApplicationError, ValueError):\n    pass\nclass Detailed(InvalidValue):\n    pass\noriginal: Exception = Detailed('custom')\ntry:\n    raise original\nexcept InvalidValue as error:\n    print(error is original, type(error).__name__, type(error) is Detailed)\n    print(isinstance(error, ApplicationError), isinstance(error, ValueError), isinstance(error, TypeError))\ntry:\n    raise Detailed\nexcept (TypeError, ApplicationError):\n    print('base caught')\n",
    );
    let output = case.run(false);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n"),
        "True Detailed True\nTrue True False\nbase caught\n"
    );
}

#[test]
fn custom_exception_definitions_and_selectors_observe_source_order() {
    let case = NativeCase::new(
        "try:\n    raise Later('early')\nexcept NameError:\n    print('early rejected')\nclass Later(ValueError):\n    pass\ntry:\n    try:\n        raise ValueError('value')\n    except (ValueError, Future):\n        print('unreachable')\nexcept NameError:\n    print('selector rejected')\nclass Future(Exception):\n    pass\ntry:\n    raise Later('late') from Future('cause')\nexcept ValueError as error:\n    print(type(error).__name__, str(error))\n",
    );
    let output = case.run(false);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n"),
        "early rejected\nselector rejected\nLater late\n"
    );
}

#[test]
fn reraising_an_existing_exception_replaces_context_and_repairs_implicit_chains() {
    let case = NativeCase::new(
        r#"
original: Exception = ValueError("original")
first: Exception = RuntimeError("first")
second: Exception = TypeError("second")
wrapped: Exception = RuntimeError("wrapped")
try:
    raise first
except RuntimeError:
    try:
        raise original
    except ValueError as error:
        print(error is original, error.__context__ is first)
try:
    raise second
except TypeError:
    try:
        raise original
    except ValueError as error:
        print(error is original, error.__context__ is second)
try:
    raise original
except ValueError:
    try:
        raise wrapped
    except RuntimeError:
        try:
            raise original
        except ValueError as error:
            print(error is original, error.__context__ is wrapped, wrapped.__context__ is None)
"#,
    );
    for optimized in [false, true] {
        let output = case.run(optimized);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            "True True\nTrue True\nTrue True True\n"
        );
    }
}
