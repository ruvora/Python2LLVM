use pyrustc_web_compat_runtime::*;
use serde_json::Value as Json;
fn decode(v:&Json)->Value{
    if let Some(v)=v.get("int"){return Value::Int(v.as_str().unwrap().parse().unwrap());}
    if let Some(v)=v.get("float"){return Value::Float(f64::from_bits(u64::from_str_radix(v.as_str().unwrap(),16).unwrap()));}
    if let Some(v)=v.get("bool"){return Value::Bool(v.as_bool().unwrap());}
    if let Some(v)=v.get("str"){return Value::from(v.as_str().unwrap());}
    Value::None
}
#[test]
fn exact_decimal_rounding_matches_independent_cpython_binary64_bits_and_errors(){
    let reference:Json=serde_json::from_str(include_str!("fixtures/rounding-python314.json")).unwrap();
    assert!(reference["reference_version"].as_str().unwrap().starts_with("3.14."));
    let heap=Heap::new();let mut differences=Vec::new();
    for (i,row)in reference["cases"].as_array().unwrap().iter().enumerate(){
        let observed=native_round(&heap,decode(&row["number"]),Some(decode(&row["ndigits"])));
        let matched=if let Some(expected)=row.get("output"){
            match (&observed,decode(expected)){
                (Ok(Value::Float(a)),Value::Float(b))=>a.to_bits()==b.to_bits()||a.is_nan()&&b.is_nan(),
                (Ok(a),b)=>a==&b&&a.kind()==b.kind(),_=>false,
            }
        }else{match &observed{
            Err(RuntimeError::TypeError(m))=>row["error"]=="TypeError"&&row["message"]==m.as_str(),
            Err(RuntimeError::ValueError(m))=>row["error"]=="ValueError"&&row["message"]==m.as_str(),
            Err(RuntimeError::OverflowError(m))=>row["error"]=="OverflowError"&&row["message"]==m.as_str(),
            _=>false,
        }};
        if !matched&&differences.len()<12{differences.push(format!("case {i}: {row} => {observed:?}"));}
        heap.collect().unwrap();
    }
    assert!(differences.is_empty(),"{}",differences.join("\n"));
}
