#![feature(rustc_private)]

use pyrustc::frontend::{Program, analyze};
use pyrustc::types::Type;

fn checked(source: &str) -> Program {
    analyze(source, "classes.py").unwrap_or_else(|errors| {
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
    let errors = analyze(source, "classes.py").expect_err("class program should be rejected");
    assert!(
        errors.iter().any(|error| error.message.contains(expected)),
        "{errors:#?}"
    );
}

#[test]
fn collects_fixed_fields_and_implicit_receiver_type() {
    let program = checked(
        "class Counter:\n    default: int = 3\n    def __init__(self, value: int) -> None:\n        self.value: int = value\n    def get(self) -> int:\n        return self.value\nitem: Counter = Counter(4)\nitem.value = 5\nprint(item.get(), Counter.default)\n",
    );
    let class = &program.classes["Counter"];
    assert_eq!(class.fields["value"], Type::Int);
    assert_eq!(
        class.own_methods["get"].signature.parameters[0],
        ("self".into(), Type::Class("Counter".into()))
    );
    assert!(class.instance_fields.contains("value"));
    assert!(class.class_variables.contains_key("default"));
    assert_eq!(class.field_default_owners["default"], "Counter");
    assert!(
        class.methods["__init__"]
            .initialized_fields
            .contains("value")
    );
}

#[test]
fn supports_subtype_assignments_virtual_methods_and_super_initializers() {
    let program = checked(
        "class Base:\n    def __init__(self, value: int) -> None:\n        self.value: int = value\n    def get(self) -> int:\n        return self.value\nclass Child(Base):\n    def __init__(self, value: int) -> None:\n        super().__init__(value)\n        self.extra: int = 2\n    def get(self) -> int:\n        return super().get() + self.extra\ndef read(item: Base) -> int:\n    return item.get()\nitem: Base = Child(4)\nprint(read(item))\n",
    );
    assert_eq!(program.classes["Child"].mro, ["Child", "Base"]);
    assert_eq!(program.classes["Child"].methods["get"].owner, "Child");
    assert!(program.classes["Child"].fields.contains_key("value"));
}

#[test]
fn computes_c3_multiple_inheritance_and_default_owners() {
    let program = checked(
        "class Root:\n    value: int = 1\n    def name(self) -> str:\n        return 'root'\nclass Left(Root):\n    def name(self) -> str:\n        return 'left'\nclass Right(Root):\n    value: int = 2\nclass Diamond(Left, Right):\n    pass\nitem: Root = Diamond()\nprint(item.name())\n",
    );
    let diamond = &program.classes["Diamond"];
    assert_eq!(diamond.mro, ["Diamond", "Left", "Right", "Root"]);
    assert_eq!(diamond.methods["name"].owner, "Left");
    assert_eq!(diamond.field_default_owners["value"], "Right");
}

#[test]
fn rejects_invalid_hierarchies_and_method_overrides() {
    rejects(
        "class A:\n    pass\nclass B(A, A):\n    pass\n",
        "duplicate direct base",
    );
    rejects(
        "class Root:\n    pass\nclass A(Root):\n    pass\nclass B(Root):\n    pass\nclass X(A, B):\n    pass\nclass Y(B, A):\n    pass\nclass Invalid(X, Y):\n    pass\n",
        "inconsistent C3",
    );
    rejects(
        "class Base:\n    def method(self, value: int) -> int:\n        return value\nclass Child(Base):\n    def method(self, value: str) -> int:\n        return len(value)\n",
        "incompatible with its inherited signature",
    );
}

#[test]
fn initialization_checks_all_normal_paths_and_reads() {
    rejects(
        "class Item:\n    def __init__(self, condition: bool) -> None:\n        if condition:\n            self.value: int = 1\n",
        "does not initialize fields",
    );
    rejects(
        "class Item:\n    def __init__(self) -> None:\n        print(self.value)\n        self.value: int = 1\n",
        "read before initialization",
    );
    checked(
        "class Item:\n    def __init__(self, condition: bool) -> None:\n        self.value: int\n        if condition:\n            self.value = 1\n        else:\n            self.value = 2\n",
    );
}

#[test]
fn reflection_uses_declared_field_and_method_schemas() {
    checked(
        "from collections.abc import Callable\nclass Record:\n    count: int = 1\n    name: str = 'entry'\n    def __len__(self) -> int:\n        return self.count\n    def value(self) -> int:\n        return self.count\nitem: Record = Record()\nclass_name: str = type(item).__name__\nerror_name: str = type(ValueError('value')).__name__\ncount: int = getattr(item, 'count')\nmethod: Callable[[], int] = getattr(item, 'value')\nfallback: str = getattr(item, 'missing', 'default')\nsetattr(item, 'count', 3)\nprint(len(item), hasattr(item, 'missing'), method())\n",
    );
    rejects(
        "class Record:\n    count: int = 1\nitem: Record = Record()\nsetattr(item, 'count', 'invalid')\n",
        "expected int",
    );
    rejects(
        "class Record:\n    count: int = 1\nitem: Record = Record()\nsetattr(item, 'missing', 2)\n",
        "cannot create",
    );
    rejects(
        "class Record:\n    async def __enter__(self) -> Record:\n        return self\n",
        "synchronous context manager protocols",
    );
    checked(
        "class Base:\n    pass\nclass Child(Base):\n    extra: int = 5\nitem: Base = Child()\nextra: int = getattr(item, 'extra')\nsetattr(item, 'extra', 7)\n",
    );
}

#[test]
fn checks_properties_static_methods_and_class_method_binding() {
    let program = checked(
        "from typing import Callable\nclass Record:\n    def __init__(self, value: int) -> None:\n        self._value: int = value\n    @property\n    def value(self) -> int:\n        return self._value\n    @value.setter\n    def value(self, value: int) -> None:\n        self._value = value\n    @staticmethod\n    def doubled(value: int) -> int:\n        return value * 2\n    @classmethod\n    def make(cls, value: int) -> Record:\n        return cls(value)\nrecord: Record = Record.make(2)\nrecord.value = Record.doubled(record.value)\noperation: Callable[[int], int] = record.doubled\nfactory: Callable[[int], Record] = record.make\nprint(record.value, operation(3), factory(4).value)\n",
    );
    use pyrustc::classes::MethodKind;
    assert_eq!(
        program.classes["Record"].methods["doubled"].kind,
        MethodKind::Static
    );
    assert_eq!(
        program.classes["Record"].methods["make"].kind,
        MethodKind::Class
    );
    assert_eq!(
        program.classes["Record"].properties["value"]
            .setter
            .as_ref()
            .unwrap()
            .name,
        "_pyrust_property_set_value"
    );
    rejects(
        "class Value:\n    @property\n    def current(self) -> int:\n        return 1\nvalue: Value = Value()\nvalue.current = 2\n",
        "read-only",
    );
    rejects(
        "class Value:\n    @property\n    def current(self) -> int:\n        return 1\n    @current.setter\n    def current(self, value: str) -> None:\n        pass\n",
        "getter's declared return type",
    );
    rejects(
        "class Value:\n    @staticmethod\n    def __len__() -> int:\n        return 1\n",
        "including the receiver",
    );
}

#[test]
fn super_is_checked_as_direct_protocol_access() {
    checked(
        "class Base:\n    @property\n    def value(self) -> int:\n        return 1\n    def read(self) -> int:\n        return self.value\nclass Child(Base):\n    def read(self) -> int:\n        return super().read() + super().value\n",
    );
    rejects(
        "class Base:\n    pass\nclass Child(Base):\n    def read(self) -> int:\n        value: Base = super()\n        return 1\n",
        "super proxy cannot be saved",
    );
    rejects(
        "from typing import Callable\nclass Base:\n    def read(self) -> int:\n        return 1\nclass Child(Base):\n    def method(self) -> int:\n        value: Callable[[], int] = super().read\n        return value()\n",
        "bound super method cannot be saved",
    );
}

#[test]
fn repeated_class_definitions_are_rejected_before_old_instances_can_share_new_defaults() {
    let source = "index: int = 0\nwhile index < 2:\n    class Item:\n        value: int = index\n    index += 1\n";
    let errors = pyrustc::frontend::analyze(source, "class_definition.py").unwrap_err();
    assert!(
        errors
            .iter()
            .any(|error| error.filename == "class_definition.py"
                && error.line == 3
                && error
                    .message
                    .contains("class definitions cannot execute repeatedly")),
        "{errors:?}"
    );
    rejects(
        "index: int\nfor index in range(2):\n    if index == 0:\n        class Item:\n            value: int = index\n",
        "class definitions cannot execute repeatedly",
    );
    checked(
        "index: int\nfor index in range(2):\n    pass\nelse:\n    class Item:\n        value: int = 1\n",
    );
}

#[test]
fn validates_constructor_arguments_fields_and_receiver_annotations() {
    rejects(
        "class Item:\n    def __init__(self, value: int) -> None:\n        self.value: int = value\nitem: Item = Item('wrong')\n",
        "expected int",
    );
    rejects(
        "class Item:\n    def __init__(self) -> None:\n        self.value: int = 1\nitem: Item = Item()\nitem.other = 2\n",
        "no declared field",
    );
    rejects(
        "class Item:\n    def method(self: int) -> None:\n        pass\n",
        "receiver annotation",
    );
    checked("class Item:\n    def __init__(self: Self) -> None:\n        super().__init__()\n");
}

#[test]
fn class_object_types_and_bound_method_values_are_checked() {
    checked(
        "from collections.abc import Callable\nclass Item:\n    def method(self, value: int = 2) -> int:\n        return value\nfactory: type[Item] = Item\ninstance: Item = factory()\nmethod: Callable[[int], int] = instance.method\nprint(method(3), Item.method(instance, 4))\n",
    );
}

#[test]
fn validates_object_protocol_method_shapes() {
    checked(
        "class Value:\n    def __str__(self) -> str:\n        return 'value'\n    def __repr__(self) -> str:\n        return 'Value()'\n    def __bool__(self) -> bool:\n        return True\n    def __len__(self) -> int:\n        return 1\n    def __eq__(self, other: Value) -> bool:\n        return self is other\n",
    );
    rejects(
        "class Value:\n    def __str__(self) -> int:\n        return 1\n",
        "return type str",
    );
    rejects(
        "class Value:\n    def __eq__(self) -> bool:\n        return True\n",
        "requires 2 parameter",
    );
}

#[test]
fn initializer_returns_include_finally_field_initialization() {
    checked(
        "class Item:\n    def __init__(self) -> None:\n        try:\n            return\n        finally:\n            self.value: int = 1\n",
    );
    rejects(
        "class Item:\n    def __init__(self, condition: bool) -> None:\n        self.value: int\n        if condition:\n            try:\n                return\n            finally:\n                pass\n        self.value = 1\n",
        "does not initialize fields",
    );
}

#[test]
fn cooperative_multiple_inheritance_initializes_the_concrete_mro_chain() {
    checked(
        "class Root:\n    def __init__(self) -> None:\n        self.root: int = 1\nclass Left(Root):\n    def __init__(self) -> None:\n        super().__init__()\n        self.left: int = 2\nclass Right(Root):\n    def __init__(self) -> None:\n        super().__init__()\n        self.right: int = 3\nclass Diamond(Left, Right):\n    def __init__(self) -> None:\n        super().__init__()\n        self.child: int = 4\nvalue: Diamond = Diamond()\n",
    );
}
