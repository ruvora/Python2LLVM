use pyrustc_web_compat_runtime::*;
use serde_json::{json, Value as Json};
use std::io::{self, Read};
fn decode(value: &Json) -> Value {
    if let Some(value) = value.get("int") {
        return Value::Int(value.as_str().unwrap().parse().unwrap());
    }
    if let Some(value) = value.get("float") {
        return Value::Float(f64::from_bits(
            u64::from_str_radix(value.as_str().unwrap(), 16).unwrap(),
        ));
    }
    if let Some(value) = value.get("bool") {
        return Value::Bool(value.as_bool().unwrap());
    }
    if let Some(value) = value.get("str") {
        return Value::from(value.as_str().unwrap());
    }
    Value::None
}
fn encode(heap: &Heap, value: Value) -> RuntimeResult<Json> {
    Ok(match value {
        Value::Int(value) => json!({"int":value.to_string()}),
        Value::Float(value) => json!({"float":format!("{:016x}",value.to_bits())}),
        Value::Bool(value) => json!({"bool":value}),
        Value::Object(handle) => {
            json!({"tuple":heap.tuple_items(handle)?.into_iter().map(|value|encode(heap,value)).collect::<RuntimeResult<Vec<_>>>()?})
        }
        _ => return Err(RuntimeError::Unsupported("unexpected native math result")),
    })
}
fn main() {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    let rows: Vec<Json> = serde_json::from_str(&input).unwrap();
    let heap = Heap::new();
    let mut output = Vec::new();
    for row in rows {
        let result = native_math_call(
            &heap,
            row["function"].as_str().unwrap(),
            row["arguments"]
                .as_array()
                .unwrap()
                .iter()
                .map(decode)
                .collect(),
        );
        let observed = match result {
            Ok(value) => {
                let _root = heap.root(value.clone()).unwrap();
                json!({"value":encode(&heap,value).unwrap()})
            }
            Err(error) => match heap.prepare_error(error).unwrap() {
                RuntimeError::Raised(handle) => {
                    let name = heap
                        .type_metadata(heap.type_of(&Value::Object(handle)).unwrap())
                        .unwrap()
                        .name;
                    let message = string_value(&heap, &Value::Object(handle)).unwrap();
                    heap.clear_exception(handle).unwrap();
                    json!({"error":name,"message":message})
                }
                error => json!({"internal":format!("{error:?}")}),
            },
        };
        output.push(observed);
        heap.collect().unwrap();
    }
    println!("{}", serde_json::to_string(&output).unwrap());
}
