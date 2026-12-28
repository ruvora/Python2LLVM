#![feature(rustc_private)]

use std::{fs, path::PathBuf, process::Command};

struct Case(PathBuf);

impl Case {
    fn new(name: &str, source: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("pyrustc-ir-{name}-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("main.py"), source).unwrap();
        Self(directory)
    }

    fn compile(&self, compat: bool, emit_mir: bool) -> PathBuf {
        let output = self.0.join(if emit_mir {
            "app.mir"
        } else if compat {
            "compat.exe"
        } else {
            "typed.exe"
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command
            .arg(if emit_mir { "inspect" } else { "build" })
            .arg(self.0.join("main.py"));
        if emit_mir {
            command.args(["--emit", "mir"]);
        }
        if compat {
            command.arg("--compat-native");
        }
        let result = command.arg("-o").arg(&output).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        output
    }

    fn run(&self, compat: bool) -> (String, String) {
        let result = Command::new(self.compile(compat, false))
            .env("PYRUSTC_TRACE_NATIVE_FUNCTIONS", "1")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        (
            String::from_utf8(result.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            String::from_utf8(result.stderr)
                .unwrap()
                .replace("\r\n", "\n"),
        )
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn record_reduction_keeps_fixed_fields_and_replays_only_the_suffix_on_failure() {
    let case = Case::new(
        "record-loop",
        r#"
class Row:
    x: int
    multiplier: int
    def __init__(self, value):
        self.x = value
        self.multiplier = 2

last = None
def initialize(value):
    global last
    print('constructor')
    last = Row(value)
    return last

def advance(row: Row, step: int):
    row.x = row.x + step
    return row.x * row.multiplier

def reply(row: Row, step: int):
    score = advance(row, step)
    return {'tag': 'sample', 'score': score, 'updated': row.x}

def run(count, value):
    row: Row = initialize(value)
    checksum = 0
    for index in range(count):
        data = reply(row, index % 7)
        checksum += data['score'] + data['updated']
    return checksum + row.x

print(run(3, 7), last.x)
print(run(0, 7), last.x)
print(run(2, 4611686018427387903), last.x)

def custom(row, step):
    print('replacement')
    row.x = row.x + 10
    return {'score': step, 'updated': row.x}

globals()['reply'] = custom
print(run(2, 7), last.x)
"#,
    );
    let (stdout, trace) = case.run(true);
    assert_eq!(
        stdout,
        concat!(
            "constructor\n85 10\n",
            "constructor\n7 7\n",
            "constructor\n32281802128991715325 4611686018427387904\n",
            "constructor\nreplacement\nreplacement\n72 27\n",
        )
    );
    assert_eq!(
        trace.lines().filter(|line| *line == "pyrustc_native_function run").count(),
        2,
    );
    let mir = fs::read_to_string(case.compile(true, true)).unwrap();
    let step = mir.split("\nfn ").find(|body| body.starts_with("compat_record_loop_step_")).unwrap();
    assert!(step.contains("compat_record_kernel_"));
    assert!(!step.contains("dict_set"));
    assert!(step.lines().any(|line| line.contains("copy (") && line.contains(": i64")));
}

#[test]
fn both_backends_emit_the_shared_integer_region() {
    let case = Case::new(
        "shared",
        r#"
def product(z: int, a: int) -> int:
    return z * 10 + a

def middle(z: int, a: int) -> int:
    return product(z, a) - 1

def mixed(z: int, a: int) -> int:
    print('before')
    return middle(z, a) + 2

print(mixed(4, 5))
"#,
    );
    let (typed, _) = case.run(false);
    let (compat, trace) = case.run(true);
    assert_eq!(typed, "before\n46\n");
    assert_eq!(typed, compat);
    assert_eq!(trace, "pyrustc_native_function mixed\n");
    let typed_mir = fs::read_to_string(case.compile(false, true)).unwrap();
    let compat_mir = fs::read_to_string(case.compile(true, true)).unwrap();
    assert!(typed_mir.contains("debug ir_value_"));
    assert!(
        typed_mir
            .lines()
            .any(|line| line.contains("_middle(") && line.contains(" -> [return:"))
    );
    assert_eq!(
        compat_mir
            .lines()
            .filter(|line| line.starts_with("fn compat_integer_kernel_"))
            .count(),
        2
    );
    assert!(compat_mir.contains("source_exact_i64_slot"));
    assert!(compat_mir.contains("source_native_callee_is"));
}

#[test]
fn guard_misses_keep_python_values_and_never_replay_the_prefix() {
    let case = Case::new(
        "fallback",
        r#"
def leaf(a, b):
    return a * b

def combine(a, b):
    return leaf(a, b) + 1

def before():
    print('before')

def mixed(a, b):
    before()
    return combine(a, b) + 2

class Custom(int):
    def __mul__(self, other):
        print('custom multiplication')
        return 100

print(mixed(3, 4))
print(mixed(9223372036854775807, 2))
print(mixed(Custom(3), 4))

def replacement(a, b):
    print('replacement')
    return 20

globals()['leaf'] = replacement
print(mixed(3, 4))

def fail(a, b):
    print('fail')
    raise ValueError('bad')

def replace_in_prefix():
    print('replace in prefix')
    globals()['leaf'] = fail

before = replace_in_prefix
try:
    mixed(3, 4)
except ValueError as error:
    print(error)

def unbound(flag):
    if flag:
        first = 4
    return combine(first, 1)

try:
    unbound(False)
except UnboundLocalError:
    print('unbound')
"#,
    );
    let (stdout, trace) = case.run(true);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            "before",
            "15",
            "before",
            "18446744073709551617",
            "before",
            "custom multiplication",
            "103",
            "before",
            "replacement",
            "23",
            "replace in prefix",
            "fail",
            "bad",
            "unbound",
        ]
    );
    assert_eq!(trace, "pyrustc_native_function mixed\n");
}

#[test]
fn typed_region_reports_overflow_in_operand_order() {
    let case = Case::new(
        "overflow",
        r#"
def report(value: int) -> int:
    print('later operand')
    return value

def calculate(a: int, b: int) -> int:
    return (a + b) + report(1)

try:
    calculate(9223372036854775807, 1)
except OverflowError:
    print('overflow first')
print(calculate(2, 3))
"#,
    );
    let (stdout, _) = case.run(false);
    assert_eq!(stdout, "overflow first\nlater operand\n6\n");
}

#[test]
fn outlined_region_keeps_protected_return_and_finally_in_the_source_function() {
    let case = Case::new(
        "protected",
        r#"
def protected(a, b):
    try:
        return (a + b) * 2
    finally:
        print('finally')

print(protected(2, 3))
print(protected(9223372036854775807, 1))
print(protected('a', 'b'))
"#,
    );
    let (stdout, trace) = case.run(true);
    assert_eq!(
        stdout,
        "finally\n10\nfinally\n18446744073709551616\nfinally\nabab\n"
    );
    assert_eq!(trace, "pyrustc_native_function protected\n");
}

#[test]
fn record_values_cross_direct_calls_and_return_an_ordered_projection() {
    let case = Case::new(
        "record",
        r#"
class Row:
    x: int
    y: int
    def __init__(self, x, y):
        self.x = x
        self.y = y

def bump(row: Row, step: int) -> int:
    row.x = row.x + step
    return row.x * row.y

def update(row: Row, step: int) -> int:
    partial: int = bump(row, step)
    row.y = row.y + 1
    return partial + row.x

def project(row: Row):
    return {'y': row.y, 'x': row.x, 'kind': 'row', 'valid': True, 'extra': None}

row = Row(7, 3)
alias = row
print(update(row, step=2))
print(alias.x, alias.y)
print(project(alias))
"#,
    );
    let (stdout, trace) = case.run(true);
    assert_eq!(
        stdout,
        "36\n9 4\n{'y': 4, 'x': 9, 'kind': 'row', 'valid': True, 'extra': None}\n"
    );
    assert_eq!(
        trace,
        "pyrustc_native_function update\npyrustc_native_function project\n"
    );
    let mir = fs::read_to_string(case.compile(true, true)).unwrap();
    let kernels: Vec<_> = mir
        .split("\nfn ")
        .filter(|body| body.starts_with("compat_record_kernel_"))
        .collect();
    assert_eq!(kernels.len(), 3);
    assert!(kernels.iter().any(|body| {
        body.lines()
            .skip(1)
            .any(|line| line.contains("compat_record_kernel_"))
    }));
    assert!(kernels.iter().all(|body| !body.contains("get_attribute")));
}

#[test]
fn record_guard_failures_preserve_mutation_rebinding_and_descriptors() {
    let case = Case::new(
        "record-fallback",
        r#"
class Row:
    x: int
    y: int
    def __init__(self, x, y):
        self.x = x
        self.y = y

def bump(row: Row, step: int) -> int:
    row.x = row.x + step
    return row.x

def update(row: Row, step: int) -> int:
    row.y = row.y + 1
    return bump(row, step) * 2

row = Row(4611686018427387903, 3)
print(update(row, 2), row.x, row.y)

def replacement(row, step):
    print('rebound')
    return step + row.y

globals()['bump'] = replacement
print(update(row, 2), row.x, row.y)

class WithProperty:
    def __init__(self):
        self._y = 8
        self.x = 7
    @property
    def y(self):
        print('read property')
        return self._y
    @y.setter
    def y(self, value):
        print('write property')
        self._y = value

def touch(row: Row) -> int:
    row.y = row.y + 1
    return row.x

print(touch(WithProperty()))
dictionary = row.__dict__
print(touch(row), dictionary['y'])
"#,
    );
    let (stdout, trace) = case.run(true);
    assert_eq!(
        stdout,
        concat!(
            "9223372036854775810 4611686018427387905 4\n",
            "rebound\n14 4611686018427387905 5\n",
            "read property\nwrite property\n7\n",
            "4611686018427387905 6\n",
        )
    );
    // The overflow occurs after both native writes are staged. The dynamic
    // replay enters bump on its own and must apply each write exactly once.
    assert_eq!(trace, "pyrustc_native_function bump\n");
}

#[test]
fn literal_projection_borrows_nested_storage_and_preserves_order_on_a_guard_miss() {
    let case = Case::new(
        "projection",
        r#"
class Base:
    def __getattr__(self, name):
        print('missing', name)
        return 9

class Payload(Base):
    pass

class Descriptor(Payload):
    @property
    def override(self):
        print('descriptor')
        return 'property'

def response(item, option):
    return {'labels': item.inner.labels, 'slot': item.override, 'option': option}

source = Payload()
source.inner = Payload()
source.inner.labels = ['original']
source.override = 'stored'
source.__dict__['override'] = 'live'
reply = response(source, None)
print(reply, reply['labels'] is source.inner.labels)

descriptor = Descriptor()
descriptor.inner = source.inner
descriptor.__dict__['override'] = 'hidden'
print(response(descriptor, 'dynamic'))
del source.__dict__['override']
print(response(source, 'missing'))

class Override(Payload):
    def __getattribute__(self, name):
        if name == 'override':
            print('hook')
            return 'hooked'
        return super().__getattribute__(name)

custom = Override()
custom.inner = source.inner
custom.override = 'hidden'
print(response(custom, None))
"#,
    );
    let (stdout, trace) = case.run(true);
    assert_eq!(
        stdout,
        concat!(
            "{'labels': ['original'], 'slot': 'live', 'option': None} True\n",
            "descriptor\n{'labels': ['original'], 'slot': 'property', 'option': 'dynamic'}\n",
            "missing override\n{'labels': ['original'], 'slot': 9, 'option': 'missing'}\n",
            "hook\n{'labels': ['original'], 'slot': 'hooked', 'option': None}\n",
        )
    );
    assert_eq!(trace, "pyrustc_native_function response\n");
    let mir = fs::read_to_string(case.compile(true, true)).unwrap();
    assert!(mir.contains("source_project_record"));
}

#[test]
fn one_counted_region_calls_native_helpers_and_replays_only_on_a_guard_miss() {
    let case = Case::new("counted", r#"
def leaf(a):
    return a + a

def total(count):
    checksum = 0
    for value in range(count):
        checksum += leaf(value)
    return checksum

def overflow(count):
    checksum = 9223372036854775807
    for value in range(count):
        checksum += leaf(value)
    return checksum

print(total(5), total(-2), overflow(2))
saved_range = range
def other_range(count):
    print('range callback')
    return [3, 9]
globals()['range'] = other_range
print(total(4))
globals()['range'] = saved_range

class Count:
    def __index__(self):
        print('index callback')
        return 3
print(total(Count()))

def replacement(value):
    print('leaf callback')
    return 1
globals()['leaf'] = replacement
print(total(2))
"#);
    let (stdout, trace) = case.run(true);
    assert_eq!(stdout, concat!(
        "20 0 9223372036854775809\n",
        "range callback\n24\n",
        "index callback\n6\n",
        "leaf callback\nleaf callback\n2\n",
    ));
    assert_eq!(trace, "pyrustc_native_function total\npyrustc_native_function total\n");
    let mir = fs::read_to_string(case.compile(true, true)).unwrap();
    assert!(mir.contains("source_canonical_range"));
    assert!(mir.contains("compat_counted_reduction_"));
}

#[test]
fn typed_scalar_maps_keep_local_storage_and_publish_shared_literals_in_order() {
    let case = Case::new("scalar-maps", r#"
def local(count: int) -> int:
    reply: dict[str, int]
    total: int = 0
    index: int
    for index in range(count):
        reply = {'cost': index, 'units': 1}
        total += reply['cost'] + reply['units']
    return total

def shared() -> dict[str, int]:
    reply: dict[str, int] = {'first': 1, 'second': 2, 'first': 3}
    alias: dict[str, int] = reply
    reply['second'] = 4
    return alias

print(local(5))
print(shared())
"#);
    let (stdout, _) = case.run(false);
    assert_eq!(stdout, "15\n{'first': 3, 'second': 4}\n");
    let mir = fs::read_to_string(case.compile(false, true)).unwrap();
    assert!(mir.contains("OwnedMap::<std::string::String, i64"));
    assert!(mir.contains("from_scalar_literal::<3>"));
}
