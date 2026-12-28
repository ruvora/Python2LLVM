#![feature(rustc_private)]
use pyrustc::{frontend::analyze, index_proofs, types::Type};
use rustpython_ast::Visitor;
use rustpython_parser::ast as p;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

fn selected(source: &str, name: &str) -> BTreeSet<u32> {
    let program = analyze(source, "index_proofs.py").unwrap_or_else(|e| panic!("{e:?}"));
    let function = program
        .body
        .iter()
        .find_map(|statement| match statement {
            p::Stmt::FunctionDef(function) if function.name.as_str() == name => Some(function),
            _ => None,
        })
        .unwrap();
    struct Locals<'a> {
        program: &'a pyrustc::frontend::Program,
        variables: BTreeMap<String, Type>,
    }
    impl Visitor for Locals<'_> {
        fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
            if let p::Expr::Name(name) = &*node.target
                && let Some(ty) = self.program.expression_type(&node.target)
            {
                self.variables.insert(name.id.to_string(), ty.clone());
            }
        }
        fn visit_stmt_function_def(&mut self, _: p::StmtFunctionDef) {}
        fn visit_stmt_async_function_def(&mut self, _: p::StmtAsyncFunctionDef) {}
    }
    let mut locals = Locals {
        program: &program,
        variables: program.functions[name].parameters.iter().cloned().collect(),
    };
    for statement in &function.body {
        locals.visit_stmt(statement.clone());
    }
    index_proofs::nonnegative_subscripts(
        &function.body,
        &locals.variables,
        &BTreeSet::new(),
        &program,
    )
}

#[test]
fn nested_range_indices_are_proved_without_fixing_the_input_dimension() {
    let source = include_str!("../../../benchmarks/matrix.py");
    let result = selected(source, "checksum");
    assert_eq!(
        result.len(),
        4,
        "left/right loads, result store, final load: {result:?}"
    );
}

#[test]
fn loop_rebinding_empty_ranges_and_shadowed_range_keep_general_indexing() {
    let source = r#"
def changed(dimension: int) -> None:
    values: list[int] = [10, 20, 30]
    row: int
    for row in range(dimension):
        dimension = -1
        print(values[row * dimension])
    index: int = -1
    for index in range(0):
        pass
    print(values[index])
def branch(dimension: int) -> None:
    values: list[int] = [10, 20, 30]
    index: int
    for index in range(dimension):
        if index == 1:
            index = -1
        print(values[index])
"#;
    assert!(selected(source, "changed").is_empty());
    assert!(selected(source, "branch").is_empty());
    let source = r#"
def range(stop: int) -> list[int]:
    return [-1]
def use() -> int:
    values: list[int] = [4]
    index: int
    for index in range(1):
        return values[index]
    return 0
"#;
    assert!(selected(source, "use").is_empty());
}

#[test]
fn suspended_captured_and_comprehension_indices_are_conservative() {
    for source in [
        "def use() -> int:\n    values: list[int] = [4]\n    index: int = 0\n    def change() -> int:\n        nonlocal index\n        index = -1\n        return 0\n    return values[index]\n",
        "def use() -> int:\n    values: list[int] = [4]\n    index: int = 0\n    result: list[int] = [values[index] for index in [-1]]\n    return result[0]\n",
        "def use() -> int:\n    values: list[int] = [4]\n    index: int = 0\n    try:\n        return values[index]\n    finally:\n        index = -1\n",
    ] {
        assert!(selected(source, "use").is_empty());
    }
}

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Case(PathBuf);
impl Case {
    fn new(source: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "pyrustc-index-proofs-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("main.py"), source).unwrap();
        Self(path)
    }
    fn both(&self, expected: &str) {
        for optimize in [false, true] {
            let executable = self.0.join(if optimize {
                "optimized.exe"
            } else {
                "debug.exe"
            });
            let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
            command
                .arg("build")
                .arg(self.0.join("main.py"))
                .arg("-o")
                .arg(&executable);
            if optimize {
                command.arg("-O");
            }
            let built = command.output().unwrap();
            assert!(
                built.status.success(),
                "{}",
                String::from_utf8_lossy(&built.stderr)
            );
            let output = Command::new(&executable).env("PATH", "").output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                expected
            );
            assert!(output.stderr.is_empty());
        }
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn nonnegative_matrix_paths_keep_negative_empty_and_small_dimensions() {
    let prefix = include_str!("../../../benchmarks/matrix.py")
        .split("count: int")
        .next()
        .unwrap();
    Case::new(&format!(
        "{prefix}\nprint(checksum(-2), checksum(0), checksum(1), checksum(4))\n"
    ))
    .both("0 0 0 1761\n");
}

#[test]
fn mutated_indices_and_checked_arithmetic_keep_values_and_error_priority() {
    Case::new(
        r#"
def changed(dimension: int) -> None:
    values: list[int] = [10, 20, 30]
    index: int
    for index in range(dimension):
        if index == 1:
            index = -1
        print(values[index])
def overflow(dimension: int) -> int:
    values: list[int] = [9]
    index: int
    for index in range(dimension):
        if index == 0:
            continue
        return values[index * 9223372036854775807 + 1]
    return 0
def bound() -> int:
    values: list[int] = [9]
    index: int = 1
    return values[index]
changed(3)
try:
    print(overflow(2))
except OverflowError:
    print("overflow first")
try:
    print(bound())
except IndexError:
    print("bound")
"#,
    )
    .both("10\n30\n30\noverflow first\nbound\n");
}
