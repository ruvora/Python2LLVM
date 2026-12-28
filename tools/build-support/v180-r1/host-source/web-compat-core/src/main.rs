//! JSON-line test driver for the native subset. No Python process or DLL is used.
use num_bigint::BigInt;
use pyrustc_web_compat_core::{
    ABI_VERSION, NativeCallbacks, NativeSchema, bigint_json, json_integer,
};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn callbacks() -> NativeCallbacks {
    let mut callbacks = NativeCallbacks::default();
    callbacks.register("double_even", |value| {
        let value = json_integer(&value).ok_or_else(|| "callback requires integer".to_owned())?;
        if &value % BigInt::from(2) != BigInt::from(0) {
            return Err("must be even".to_owned());
        }
        Ok(bigint_json(&(value * BigInt::from(2))))
    });
    callbacks.register("int_tag", |value| {
        let value = json_integer(&value).ok_or_else(|| "serializer requires integer".to_owned())?;
        Ok(Value::String(format!("n={value}")))
    });
    callbacks
}

fn execute(request: &Value) -> Value {
    let Some(schema) = request.get("schema") else {
        return json!({"status":"protocol-error","error":"schema missing"});
    };
    let Some(input) = request.get("input") else {
        return json!({"status":"protocol-error","error":"input missing"});
    };
    let compiled = match NativeSchema::compile(schema, callbacks()) {
        Ok(compiled) => compiled,
        Err(error) => return json!({"status":"unsupported-schema","error":error}),
    };
    match compiled.validate(input) {
        Err(errors) => json!({"status":"validation-error","errors":errors}),
        Ok(value) => match compiled.to_json(&value) {
            Ok(serialized) => json!({"status":"ok","value":value,"serialized":serialized}),
            Err(error) => json!({"status":"serialization-error","error":error}),
        },
    }
}

fn main() {
    if std::env::args().any(|a| a == "--version") {
        println!("pyrustc-web-compat-core PoC ABI {ABI_VERSION}; CoreSchema subset; no Python");
        return;
    }
    let stdout = io::stdout();
    let mut output = stdout.lock();
    for line in io::stdin().lock().lines() {
        let response = match line {
            Ok(line) => match serde_json::from_str::<Value>(&line) {
                Ok(request) => execute(&request),
                Err(error) => json!({"status":"protocol-error","error":error.to_string()}),
            },
            Err(error) => json!({"status":"protocol-error","error":error.to_string()}),
        };
        writeln!(output, "{response}").expect("write JSON response");
        output.flush().expect("flush JSON response");
    }
}
