use pyrustc_web_compat_runtime::*;
#[test]
fn paired_integer_division_keeps_floor_sign_and_arbitrary_precision(){
    let heap=Heap::new();
    for a in [-17,0,17]{for b in [-3,3]{
        let result=native_divmod(&heap,Value::from(a),Value::from(b)).unwrap();
        let fields=heap.tuple_items(result.object().unwrap()).unwrap();
        let q=a.div_euclid(b);let r=a.rem_euclid(b);
        // Python's remainder follows divisor, while div_euclid is positive.
        let(q,r)=if b<0&&r!=0{(q-1,r+b)}else{(q,r)};
        assert_eq!(fields,vec![Value::from(q),Value::from(r)]);
    }}
    let huge=num_bigint::BigInt::from(1)<<800usize;
    let result=native_divmod(&heap,Value::Int(huge.clone()+7),Value::from(3)).unwrap();
    let fields=heap.tuple_items(result.object().unwrap()).unwrap();
    let(Value::Int(q),Value::Int(r))=(&fields[0],&fields[1])else{panic!("integer pair")};
    assert_eq!(q*3+r,huge+7);
}
fn collect_return(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
    let self_value=call.get("self").unwrap().clone();heap.collect()?;
    assert_eq!(heap.kind(self_value.object().unwrap())?,ObjectKind::Instance);
    Ok(Value::Object(env.unwrap()))
}
#[test]
fn paired_slot_roots_operands_and_exact_return_identity_during_callback_gc(){
    let heap=Heap::new();let class=heap.type_object(TypeMetadata{name:"Pair".into(),module:"test".into(),bases:vec![heap.builtin_type(BuiltinType::Object).unwrap()]}).unwrap();
    let result=heap.list(vec![Value::from("result")]).unwrap();
    let method=heap.function(NativeFunction{code:collect_return,environment:Some(result),metadata:FunctionMetadata{signature:Signature{parameters:vec![Parameter::required("self",ParameterKind::PositionalOnly),Parameter::required("other",ParameterKind::PositionalOnly)],..Default::default()},..Default::default()}}).unwrap();
    heap.set_attr(class,"__divmod__",Value::Object(method)).unwrap();let instance=heap.instance(class).unwrap();
    assert_eq!(native_divmod(&heap,Value::Object(instance),Value::from(3)).unwrap(),Value::Object(result));
}
