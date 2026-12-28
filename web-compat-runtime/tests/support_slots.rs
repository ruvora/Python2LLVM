use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};

struct Fixture {
    heap: Heap,
    env: ObjectHandle,
    _root: RootGuard,
}
impl Fixture {
    fn new() -> Self {
        let heap = Heap::new();
        let env = heap.module("slots").unwrap();
        let root = heap.root(Value::Object(env)).unwrap();
        let log = heap.list(vec![]).unwrap();
        heap.set_attr(env, "log", Value::Object(log)).unwrap();
        Self {
            heap,
            env,
            _root: root,
        }
    }
    fn class(&self, name: &str, bases: Vec<ObjectHandle>) -> ObjectHandle {
        let class = self
            .heap
            .type_object(TypeMetadata {
                name: name.into(),
                module: "slots".into(),
                bases,
            })
            .unwrap();
        self.heap
            .set_attr(self.env, name, Value::Object(class))
            .unwrap();
        class
    }
    fn method(&self, class: ObjectHandle, name: &str, label: &str, value: Value) {
        let env = self.heap.module(label).unwrap();
        self.heap
            .set_attr(env, "owner", Value::Object(self.env))
            .unwrap();
        self.heap
            .set_attr(env, "label", Value::from(label))
            .unwrap();
        self.heap.set_attr(env, "value", value).unwrap();
        let method = self
            .heap
            .function(NativeFunction {
                code: method,
                environment: Some(env),
                metadata: FunctionMetadata {
                    name: name.into(),
                    signature: Signature {
                        varargs: Some("arguments".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        self.heap
            .set_attr(class, name, Value::Object(method))
            .unwrap();
    }
    fn instance(&self, class: ObjectHandle) -> Value {
        Value::Object(self.heap.instance(class).unwrap())
    }
    fn observe(&self, result: RuntimeResult<Value>) -> Json {
        let result = match result {
            Ok(Value::Unicode(value)) => json!({"value":value.to_string()}),
            Ok(Value::Bool(value)) => json!({"value":value}),
            Ok(Value::Int(value)) => json!({"value":value.to_string()}),
            Ok(Value::None) => json!({"value":null}),
            Ok(Value::NotImplemented) => json!({"value":"NotImplemented"}),
            Ok(other) => panic!("unexpected test result {other:?}"),
            Err(RuntimeError::TypeError(_)) => json!({"error":"TypeError"}),
            Err(RuntimeError::ValueError(_)) => json!({"error":"ValueError"}),
            Err(RuntimeError::OverflowError(_)) => json!({"error":"OverflowError"}),
            Err(error) => panic!("unexpected error {error:?}"),
        };
        let log = self
            .heap
            .get_attr(self.env, "log")
            .unwrap()
            .unwrap()
            .object()
            .unwrap();
        let events = self
            .heap
            .list_items(log)
            .unwrap()
            .iter()
            .map(|v| match v {
                Value::Unicode(s) => s.to_string(),
                _ => panic!(),
            })
            .collect::<Vec<_>>();
        json!({"result":result,"events":events})
    }
}
fn method(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let owner = heap.get_attr(env, "owner")?.unwrap().object().unwrap();
    let log = heap.get_attr(owner, "log")?.unwrap().object().unwrap();
    let label = heap.get_attr(env, "label")?.unwrap();
    heap.list_append(log, label)?;
    // Every ordinary slot call reenters collection, testing operand/method/env roots.
    heap.collect()?;
    heap.get_attr(env, "value")?
        .ok_or_else(|| RuntimeError::NameError("value".into()))
}
fn binary_case(mode: &str, operation: &str) -> Json {
    let f = Fixture::new();
    let a = f.class("A", vec![]);
    let b = f.class(
        "B",
        if mode.starts_with("subclass") {
            vec![a]
        } else {
            vec![]
        },
    );
    let (forward, reflected) = match operation {
        "sub" => ("__sub__", "__rsub__"),
        "mul" => ("__mul__", "__rmul__"),
        _ => ("__add__", "__radd__"),
    };
    let declined = matches!(
        mode,
        "decline" | "same_decline" | "both_decline" | "none_reflected"
    );
    if mode != "missing_forward" {
        f.method(
            a,
            forward,
            "A.forward",
            if declined {
                Value::NotImplemented
            } else if mode == "forward_none_value" {
                Value::None
            } else {
                Value::from("left")
            },
        );
    }
    if mode == "forward_none_slot" {
        f.heap.set_attr(a, forward, Value::None).unwrap();
    }
    f.method(a, reflected, "A.reflected", Value::from("inherited"));
    if mode != "subclass_inherited" {
        f.method(
            b,
            reflected,
            "B.reflected",
            if mode == "subclass_decline" || mode == "both_decline" {
                Value::NotImplemented
            } else {
                Value::from("right")
            },
        );
    }
    if mode == "none_reflected" {
        f.heap.set_attr(b, reflected, Value::None).unwrap();
    }
    let lhs = f.instance(a);
    let rhs = if mode == "same_decline" {
        f.instance(a)
    } else {
        f.instance(b)
    };
    let result = match operation {
        "sub" => subtract(&f.heap, lhs, rhs),
        "mul" => multiply(&f.heap, lhs, rhs),
        _ => add(&f.heap, lhs, rhs),
    };
    f.observe(result)
}
fn truth_case(mode: &str) -> Json {
    let f = Fixture::new();
    let a = f.class("A", vec![]);
    match mode {
        "bool_false" => {
            f.method(a, "__bool__", "bool", Value::Bool(false));
            f.method(a, "__len__", "len", Value::from(8i64));
        }
        "bool_int" => f.method(a, "__bool__", "bool", Value::from(1i64)),
        "bool_notimplemented" => f.method(a, "__bool__", "bool", Value::NotImplemented),
        "bool_none_slot" => {
            f.heap.set_attr(a, "__bool__", Value::None).unwrap();
        }
        "len_zero" => f.method(a, "__len__", "len", Value::from(0i64)),
        "len_positive" => f.method(a, "__len__", "len", Value::from(3i64)),
        "len_negative" => f.method(a, "__len__", "len", Value::from(-1i64)),
        "len_overflow" => f.method(
            a,
            "__len__",
            "len",
            Value::Int(num_bigint::BigInt::from(1u8) << 100),
        ),
        "len_float" => f.method(a, "__len__", "len", Value::Float(1.5)),
        "len_index" | "index_nonint" => {
            let index = f.class("Index", vec![]);
            f.method(
                index,
                "__index__",
                "index",
                if mode == "len_index" {
                    Value::from(7i64)
                } else {
                    Value::Float(7.0)
                },
            );
            f.method(a, "__len__", "len", f.instance(index));
        }
        "len_bool" => f.method(a, "__len__", "len", Value::Bool(true)),
        "default" | "instance_shadow" => {}
        _ => panic!("unknown truth case"),
    }
    let value = f.instance(a);
    if mode == "instance_shadow" {
        f.heap
            .set_attr(value.object().unwrap(), "__bool__", Value::None)
            .unwrap();
    }
    f.observe(truthy(&f.heap, &value).map(Value::Bool))
}
pub fn run() -> Json {
    let mut result = serde_json::Map::new();
    for mode in [
        "forward",
        "decline",
        "subclass_override",
        "subclass_decline",
        "subclass_inherited",
        "same_decline",
        "both_decline",
        "none_reflected",
        "forward_none_slot",
        "forward_none_value",
        "missing_forward",
    ] {
        result.insert(mode.into(), binary_case(mode, "add"));
    }
    for operation in ["sub", "mul"] {
        result.insert(
            format!("{operation}_subclass"),
            binary_case("subclass_override", operation),
        );
    }
    for mode in [
        "bool_false",
        "bool_int",
        "bool_notimplemented",
        "bool_none_slot",
        "len_zero",
        "len_positive",
        "len_negative",
        "len_overflow",
        "len_float",
        "len_index",
        "index_nonint",
        "len_bool",
        "default",
        "instance_shadow",
    ] {
        result.insert(mode.into(), truth_case(mode));
    }
    let f = Fixture::new();
    let a = f.class("Right", vec![]);
    f.method(a, "__radd__", "right", Value::from("primitive-reflected"));
    result.insert(
        "primitive_reflected".into(),
        f.observe(add(&f.heap, Value::from(3i64), f.instance(a))),
    );
    result.insert(
        "notimplemented_truth".into(),
        f.observe(truthy(&f.heap, &Value::NotImplemented).map(Value::Bool)),
    );
    Json::Object(result)
}
