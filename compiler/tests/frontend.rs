#![feature(rustc_private)]

use pyrustc::frontend::{Program, analyze};
use pyrustc::types::Type;
use rustpython_parser::ast;

fn checked(source: &str) -> Program {
    analyze(source, "test.py").unwrap_or_else(|errors| {
        panic!(
            "{}",
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        )
    })
}

fn rejects(source: &str, expected: &str) {
    let errors = analyze(source, "test.py").expect_err("source should have been rejected");
    assert!(
        errors.iter().any(|error| error.message.contains(expected)),
        "{errors:#?}"
    );
}

#[test]
fn checks_recursive_functions_and_typed_loops() {
    let program = checked(
        "def factorial(n: int) -> int:\n    if n < 2:\n        return 1\n    return n * factorial(n - 1)\n\nresult: int = 0\ni: int\nfor i in range(6):\n    result += factorial(i)\nprint(result)\n",
    );
    assert_eq!(program.functions["factorial"].return_type, Type::Int);
    assert_eq!(program.globals["result"], Type::Int);
}

#[test]
fn rejects_missing_variable_and_parameter_annotations() {
    rejects("value = 1\n", "requires a type annotation");
    rejects(
        "def f(value) -> int:\n    return 1\n",
        "requires a type annotation",
    );
    rejects(
        "def f(value: int):\n    return value\n",
        "requires a return type",
    );
}

#[test]
fn preserves_nested_expression_types_with_same_start() {
    let program = checked("value: int = 1\nresult: float = value + 0.5\n");
    let ast::Stmt::AnnAssign(assignment) = &program.body[1] else {
        panic!()
    };
    let ast::Expr::BinOp(operation) = &**assignment.value.as_ref().unwrap() else {
        panic!()
    };
    assert_eq!(
        program.expression_type(assignment.value.as_ref().unwrap()),
        Some(&Type::Float)
    );
    assert_eq!(program.expression_type(&operation.left), Some(&Type::Int));
}

#[test]
fn checks_definite_initialization_across_branches() {
    rejects(
        "x: int\nif True:\n    x = 1\nprint(x)\n",
        "before initialization",
    );
    checked("x: int\nif True:\n    x = 1\nelse:\n    x = 2\nprint(x)\n");
    checked(
        "def f(flag: bool) -> int:\n    x: int\n    if flag:\n        return 1\n    else:\n        x = 2\n    return x\n",
    );
}

#[test]
fn loop_assignment_does_not_initialize_after_zero_iterations() {
    rejects(
        "i: int\nfor i in range(0):\n    pass\nprint(i)\n",
        "before initialization",
    );
}

#[test]
fn requires_return_on_every_reachable_path() {
    rejects(
        "def f(flag: bool) -> int:\n    if flag:\n        return 1\n",
        "may finish without returning",
    );
}

#[test]
fn checks_mutable_container_invariance() {
    rejects(
        "a: list[int] = [1]\nb: list[int | str] = a\n",
        "expected list[",
    );
    checked("a: list[int | str] = [1, 'x']\na.append('next')\n");
}

#[test]
fn empty_containers_use_declaration_context() {
    let program =
        checked("a: list[int] = []\nb: dict[str, int] = {}\nc: set[int] = set()\na.append(1)\n");
    assert_eq!(program.globals["a"], Type::List(Box::new(Type::Int)));
    rejects("print([])\n", "empty container requires");
}

#[test]
fn checks_union_narrowing() {
    checked(
        "def f(value: int | None) -> int:\n    if value is None:\n        return 0\n    else:\n        return value + 1\n",
    );
    checked(
        "def f(value: int | str) -> int:\n    if isinstance(value, int):\n        return value + 1\n    else:\n        return len(value)\n",
    );
    checked(
        "def f(value: int | None) -> int:\n    if value is None:\n        return 0\n    return value + 1\n",
    );
}

#[test]
fn function_locals_shadow_globals_and_require_local_annotations() {
    checked("value: str = 'global'\ndef f() -> int:\n    value: int = 1\n    return value\n");
    rejects(
        "value: int = 1\ndef f() -> int:\n    value = 2\n    return value\n",
        "requires a type annotation",
    );
    rejects(
        "value: int = 1\ndef f() -> int:\n    print(value)\n    value: int = 2\n    return value\n",
        "unknown name",
    );
}

#[test]
fn accepts_i64_minimum_and_rejects_out_of_range_literals() {
    checked("minimum: int = -9223372036854775808\nmaximum: int = 9223372036854775807\n");
    rejects("value: int = 9223372036854775808\n", "signed 64-bit range");
    rejects("value: int = -9223372036854775809\n", "signed 64-bit range");
}

#[test]
fn distinguishes_constant_and_dynamic_integer_power() {
    checked("square: int = 3 ** 2\nfraction: float = 2 ** -1\n");
    rejects(
        "def f(base: int, power: int) -> int:\n    return base ** power\n",
        "return requires int",
    );
}

#[test]
fn validates_keywords_defaults_and_duplicate_arguments() {
    checked(
        "def add(a: int, b: int = 2) -> int:\n    return a + b\nprint(add(1), add(b=3, a=1))\n",
    );
    rejects(
        "def f(a: int) -> int:\n    return a\nf(1, a=2)\n",
        "multiple values",
    );
    rejects(
        "def f(a: int) -> int:\n    return a\nf()\n",
        "missing argument",
    );
}

#[test]
fn diagnostics_use_unicode_character_columns() {
    let errors = analyze("텍스트: str = '한글'\nprint(없는값)\n", "unicode.py").unwrap_err();
    let error = errors
        .iter()
        .find(|error| error.message.contains("unknown name"))
        .unwrap();
    assert_eq!((error.line, error.column), (2, 7));
    assert!(error.to_string().starts_with("unicode.py:2:7:"));
}

#[test]
fn checks_callable_lambda_with_explicit_context() {
    checked(
        "from collections.abc import Callable\ndouble: Callable[[int], int] = lambda value: value * 2\nprint(double(3))\n",
    );
    rejects(
        "print(lambda value: value)\n",
        "explicit Callable type context",
    );
    rejects(
        "def named(value: int) -> int:\n    return value\ndef caller() -> None:\n    named: int = 1\n    named(2)\n",
        "not callable",
    );
}

#[test]
fn checks_supported_comprehension_and_tuple_unpacking() {
    checked(
        "item: int\nvalues: list[int] = [item * 2 for item in range(5) if item > 1]\na: int\nb: str\na, b = (1, 'value')\n",
    );
}

#[test]
fn infers_exact_tuple_slice_shapes() {
    checked(
        "original: tuple[int, str, bool] = (1, 'value', True)\ntail: tuple[str, bool] = original[1:]\nreverse: tuple[bool, str, int] = original[::-1]\nempty: tuple[()] = original[1:1]\n",
    );
    let dynamic = checked(
        "original: tuple[int, str] = (1, 'value')\nindex: int = 0\nresult: tuple[int | str, ...] = original[index:]\n",
    );
    assert_eq!(
        dynamic.globals["result"],
        Type::TupleVar(Box::new(Type::union([Type::Int, Type::Str])))
    );
    rejects(
        "original: tuple[int, str] = (1, 'value')\nprint(original[::0])\n",
        "slice step cannot be zero",
    );
}

#[test]
fn checks_exception_constructors_raise_and_handler_bindings() {
    checked(
        "def f(value: int) -> int:\n    try:\n        if value == 0:\n            raise ValueError('zero')\n        return 10 // value\n    except (ValueError, ZeroDivisionError) as error:\n        print(str(error))\n        return 0\n",
    );
    rejects("raise 1\n", "expected Exception");
    rejects(
        "try:\n    pass\nexcept int:\n    pass\n",
        "supported exception type",
    );
}

#[test]
fn raised_paths_satisfy_function_return_requirements() {
    checked(
        "def f(value: bool) -> int:\n    if value:\n        return 1\n    else:\n        raise ValueError('missing')\n",
    );
    checked("def f() -> int:\n    raise RuntimeError('always')\n");
}

#[test]
fn initializes_values_on_normal_and_exception_paths() {
    checked(
        "def f(value: int) -> int:\n    result: int\n    try:\n        result = 10 // value\n    except ZeroDivisionError:\n        result = 0\n    return result\n",
    );
    rejects(
        "def f(value: int) -> int:\n    result: int\n    try:\n        result = 10 // value\n    except ZeroDivisionError:\n        pass\n    return result\n",
        "before initialization",
    );
}

#[test]
fn handler_initialization_accounts_for_failure_before_assignment() {
    rejects(
        "def f(value: int) -> int:\n    result: int\n    try:\n        result = 10 // value\n    except ZeroDivisionError:\n        return result\n    return result\n",
        "before initialization",
    );
    checked(
        "def f(value: int) -> int:\n    result: int\n    try:\n        result = 1\n        print(10 // value)\n    except ZeroDivisionError:\n        return result\n    return result\n",
    );
}

#[test]
fn finally_initialization_and_control_flow_are_checked() {
    checked(
        "def f(value: int) -> int:\n    result: int\n    try:\n        print(value)\n    finally:\n        result = 4\n    return result\n",
    );
    checked("def f() -> int:\n    try:\n        pass\n    finally:\n        return 3\n");
    checked(
        "def f(value: int) -> int:\n    result: int\n    try:\n        result = 10 // value\n    except Exception:\n        result = 0\n    finally:\n        print(result)\n    return result\n",
    );
    rejects(
        "def f(value: int) -> int:\n    result: int\n    try:\n        result = 10 // value\n    finally:\n        print(result)\n    return result\n",
        "before initialization",
    );
}

#[test]
fn exception_alias_is_cleared_after_its_handler() {
    rejects(
        "try:\n    raise ValueError('x')\nexcept ValueError as error:\n    print(error)\nprint(error)\n",
        "before initialization",
    );
}

#[test]
fn bare_raise_and_exception_cause_are_validated() {
    checked("raise\n");
    checked(
        "try:\n    raise ValueError('x')\nexcept ValueError:\n    raise RuntimeError('wrapped') from None\n",
    );
    rejects("raise ValueError('x') from 1\n", "exception cause must");
}

#[test]
fn unreachable_assignments_do_not_initialize_outer_finally_values() {
    rejects(
        "def f() -> int:\n    result: int\n    try:\n        try:\n            return 1\n        finally:\n            pass\n        result = 2\n    finally:\n        print(result)\n",
        "before initialization",
    );
}

#[test]
fn input_has_a_string_result_and_optional_string_prompt() {
    checked("value: str = input()\nother: str = input('value: ')\nnumber: int = int(input())\n");
    rejects("value: str = input(1)\n", "expected str");
    rejects(
        "value: str = input('a', 'b')\n",
        "zero or one string prompt",
    );
}

#[test]
fn fixed_tuple_and_callable_boundaries_have_source_diagnostics() {
    let values = (0..13)
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let types = std::iter::repeat_n("int", 13)
        .collect::<Vec<_>>()
        .join(", ");
    rejects(
        &format!("value: tuple[{types}] = ({values})\n"),
        "fixed tuples support at most 12",
    );
    rejects(
        &format!("print(({values}))\n"),
        "fixed tuples support at most 12",
    );
    let program = checked(&format!("value: tuple[int, ...] = ({values})\n"));
    assert_eq!(
        program.globals["value"],
        Type::TupleVar(Box::new(Type::Int))
    );
    rejects(
        &format!("from typing import Callable\nvalue: Callable[[{types}], int]\n"),
        "Callable signatures support at most 12",
    );
    let parameters = (0..13)
        .map(|index| format!("p{index}: int"))
        .collect::<Vec<_>>()
        .join(", ");
    rejects(
        &format!("def oversized({parameters}) -> int:\n    return 0\n"),
        "native function signatures support at most 12",
    );
    let twelve_types = std::iter::repeat_n("int", 12)
        .collect::<Vec<_>>()
        .join(", ");
    let twelve_values = (0..12)
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    checked(&format!(
        "value: tuple[{twelve_types}] = ({twelve_values})\nprint(value)\n"
    ));
}

#[test]
fn list_search_methods_check_one_needle_and_return_int() {
    let program = checked(
        "values: list[int] = [1, 2, 1]\ncount: int = values.count(1)\nindex: int = values.index(2)\n",
    );
    assert_eq!(program.globals["count"], Type::Int);
    assert_eq!(program.globals["index"], Type::Int);
    rejects(
        "values: list[int] = []\nvalues.count()\n",
        "exactly one needle",
    );
    rejects(
        "values: list[int] = []\nvalues.index(1, 0)\n",
        "start/stop bounds",
    );
    rejects(
        "values: list[int] = []\nvalues.count('wrong')\n",
        "expected int",
    );
}
