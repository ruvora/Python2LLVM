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
        let env = heap.module("fixture").unwrap();
        let root = heap.root(Value::Object(env)).unwrap();
        let log = heap.list(vec![]).unwrap();
        heap.set_attr(env, "events", Value::Object(log)).unwrap();
        Self {
            heap,
            env,
            _root: root,
        }
    }
    fn typ(&self, name: &str, bases: Vec<ObjectHandle>) -> ObjectHandle {
        let value = self
            .heap
            .type_object(TypeMetadata {
                name: name.into(),
                module: "fixture".into(),
                bases,
            })
            .unwrap();
        self.heap
            .set_attr(self.env, name, Value::Object(value))
            .unwrap();
        value
    }
    fn function(&self, name: &str, code: NativeCode, names: &[&str], varkw: bool) -> ObjectHandle {
        self.heap
            .function(NativeFunction {
                code,
                environment: Some(self.env),
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: name.into(),
                    module: "fixture".into(),
                    signature: Signature {
                        parameters: names
                            .iter()
                            .map(|n| Parameter::required(n, ParameterKind::PositionalOrKeyword))
                            .collect(),
                        varkw: varkw.then(|| "kwargs".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap()
    }
    fn events(&self) -> Vec<String> {
        let log = self
            .heap
            .get_attr(self.env, "events")
            .unwrap()
            .unwrap()
            .object()
            .unwrap();
        self.heap
            .list_items(log)
            .unwrap()
            .into_iter()
            .map(text)
            .collect()
    }
}
fn text(v: Value) -> String {
    match v {
        Value::Unicode(s) => s.to_string(),
        Value::Int(n) => n.to_string(),
        _ => panic!("expected text/int, got {v:?}"),
    }
}
fn object(arguments: &BoundCall, name: &str) -> ObjectHandle {
    arguments.get(name).unwrap().object().unwrap()
}
fn log(
    heap: &Heap,
    environment: Option<ObjectHandle>,
    message: impl Into<String>,
) -> RuntimeResult<()> {
    let events = heap
        .get_attr(environment.unwrap(), "events")?
        .unwrap()
        .object()
        .unwrap();
    heap.list_append(events, Value::from(message.into()))
}
fn call_args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}

fn descriptor_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    log(heap, env, "get")?;
    heap.collect()?;
    Ok(heap.get_attr(object(&arguments, "self"), "value")?.unwrap())
}
fn descriptor_set(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    log(heap, env, "set")?;
    heap.collect()?;
    heap.set_attr(
        object(&arguments, "self"),
        "value",
        arguments.get("value").unwrap().clone(),
    )?;
    Ok(Value::None)
}
fn method(heap: &mut Heap, _: Option<ObjectHandle>, arguments: BoundCall) -> RuntimeResult<Value> {
    add(
        heap,
        heap.get_attr(object(&arguments, "self"), "offset")?
            .unwrap(),
        arguments.get("value").unwrap().clone(),
    )
}

fn descriptor_case() -> Json {
    let mut fixture = Fixture::new();
    let data_class = fixture.typ("Data", vec![]);
    let nondata_class = fixture.typ("NonData", vec![]);
    let getter = fixture.function(
        "__get__",
        descriptor_get,
        &["self", "instance", "owner"],
        false,
    );
    let setter = fixture.function(
        "__set__",
        descriptor_set,
        &["self", "instance", "value"],
        false,
    );
    fixture
        .heap
        .set_attr(data_class, "__get__", Value::Object(getter))
        .unwrap();
    fixture
        .heap
        .set_attr(data_class, "__set__", Value::Object(setter))
        .unwrap();
    fixture
        .heap
        .set_attr(nondata_class, "__get__", Value::Object(getter))
        .unwrap();
    let data = fixture.heap.instance(data_class).unwrap();
    let nondata = fixture.heap.instance(nondata_class).unwrap();
    fixture
        .heap
        .set_attr(data, "value", Value::from("data-value"))
        .unwrap();
    fixture
        .heap
        .set_attr(nondata, "value", Value::from("nondata-value"))
        .unwrap();
    let class = fixture.typ("Owner", vec![]);
    fixture
        .heap
        .set_attr(class, "data", Value::Object(data))
        .unwrap();
    fixture
        .heap
        .set_attr(class, "nondata", Value::Object(nondata))
        .unwrap();
    let method = fixture.function("method", method, &["self", "value"], false);
    fixture
        .heap
        .set_attr(class, "method", Value::Object(method))
        .unwrap();
    let instance = fixture.heap.instance(class).unwrap();
    fixture
        .heap
        .set_attr(fixture.env, "instance", Value::Object(instance))
        .unwrap();
    fixture
        .heap
        .set_attr(instance, "data", Value::from("instance-shadow"))
        .unwrap();
    fixture
        .heap
        .set_attr(instance, "nondata", Value::from("instance-shadow"))
        .unwrap();
    fixture
        .heap
        .set_attr(instance, "offset", Value::from(7i64))
        .unwrap();
    let before = text(
        fixture
            .heap
            .get_attribute(Value::Object(instance), "data")
            .unwrap()
            .get()
            .unwrap(),
    );
    let shadow = text(
        fixture
            .heap
            .get_attribute(Value::Object(instance), "nondata")
            .unwrap()
            .get()
            .unwrap(),
    );
    fixture
        .heap
        .set_attribute(Value::Object(instance), "data", Value::from("assigned"))
        .unwrap();
    let after = text(
        fixture
            .heap
            .get_attribute(Value::Object(instance), "data")
            .unwrap()
            .get()
            .unwrap(),
    );
    let class_access = text(
        fixture
            .heap
            .get_attribute(Value::Object(class), "data")
            .unwrap()
            .get()
            .unwrap(),
    );
    let method = fixture
        .heap
        .get_attribute(Value::Object(instance), "method")
        .unwrap();
    let result = fixture
        .heap
        .call(
            method.get().unwrap().object().unwrap(),
            call_args(vec![Value::from(5i64)]),
        )
        .unwrap();
    json!({"before":before,"nondata_shadow":shadow,"after":after,"class_access":class_access,"method":text(result.get().unwrap()),"events":fixture.events()})
}

fn object_new(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    log(heap, env, "new")?;
    Ok(Value::Object(heap.instance(object(&arguments, "cls"))?))
}
fn object_init(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    log(heap, env, "init")?;
    heap.set_attr(
        object(&arguments, "self"),
        "value",
        arguments.get("value").unwrap().clone(),
    )?;
    Ok(Value::None)
}
fn object_call(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    log(heap, env, "call")?;
    add(
        heap,
        heap.get_attr(object(&arguments, "self"), "value")?.unwrap(),
        arguments.get("increment").unwrap().clone(),
    )
}
fn call_case() -> Json {
    let mut f = Fixture::new();
    let class = f.typ("Callable", vec![]);
    let new = f.function("__new__", object_new, &["cls", "value"], false);
    let init = f.function("__init__", object_init, &["self", "value"], false);
    let call = f.function("__call__", object_call, &["self", "increment"], false);
    f.heap
        .set_attr(
            class,
            "__new__",
            Value::Object(f.heap.static_method(new).unwrap()),
        )
        .unwrap();
    f.heap
        .set_attr(class, "__init__", Value::Object(init))
        .unwrap();
    f.heap
        .set_attr(class, "__call__", Value::Object(call))
        .unwrap();
    let instance = f
        .heap
        .call(class, call_args(vec![Value::from(7i64)]))
        .unwrap();
    let handle = instance.get().unwrap().object().unwrap();
    f.heap.set_attr(handle, "__call__", Value::None).unwrap();
    let result = f
        .heap
        .call(handle, call_args(vec![Value::from(5i64)]))
        .unwrap();
    json!({"result":text(result.get().unwrap()),"events":f.events()})
}

fn prepare(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    log(heap, env, "prepare")?;
    Ok(Value::Object(heap.dict()?))
}
fn class_body(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    log(heap, env, "body")?;
    let descriptor = heap.get_attr(env.unwrap(), "descriptor")?.unwrap();
    heap.dict_set(
        object(&arguments, "namespace"),
        Value::from("field"),
        descriptor,
    )?;
    Ok(Value::None)
}
fn set_name(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let name = heap.type_metadata(object(&arguments, "owner"))?.name;
    log(
        heap,
        env,
        format!(
            "set_name:{name}.{}",
            text(arguments.get("name").unwrap().clone())
        ),
    )?;
    heap.collect()?;
    Ok(Value::None)
}
fn init_subclass(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let name = heap.type_metadata(object(&arguments, "cls"))?.name;
    let flag = arguments
        .varkw
        .iter()
        .find(|(k, _)| k == "flag")
        .map(|(_, v)| text(v.clone()))
        .unwrap_or_default();
    log(heap, env, format!("init_subclass:{name}:{flag}"))?;
    Ok(Value::None)
}
fn meta_new(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    log(heap, env, "meta_new:before")?;
    let bases = heap
        .tuple_items(object(&arguments, "bases"))?
        .iter()
        .map(|v| v.object().unwrap())
        .collect();
    let result = heap.type_new(
        text(arguments.get("name").unwrap().clone()),
        "fixture".into(),
        bases,
        object(&arguments, "namespace"),
        Some(object(&arguments, "meta")),
        arguments.varkw,
    )?;
    log(heap, env, "meta_new:after")?;
    result.get()
}
fn meta_init(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    log(heap, env, "meta_init")?;
    Ok(Value::None)
}
fn hooks_case() -> Json {
    let mut f = Fixture::new();
    let descriptor_class = f.typ("Descriptor", vec![]);
    let setname = f.function("__set_name__", set_name, &["self", "owner", "name"], false);
    f.heap
        .set_attr(descriptor_class, "__set_name__", Value::Object(setname))
        .unwrap();
    let descriptor = f.heap.instance(descriptor_class).unwrap();
    f.heap
        .set_attr(f.env, "descriptor", Value::Object(descriptor))
        .unwrap();
    let base = f.typ("Base", vec![]);
    let init = f.function("__init_subclass__", init_subclass, &["cls"], true);
    let init = f.heap.class_method(init).unwrap();
    f.heap
        .set_attr(base, "__init_subclass__", Value::Object(init))
        .unwrap();
    let meta = f.typ("Meta", vec![]);
    let prepare = f.function("__prepare__", prepare, &["meta", "name", "bases"], true);
    let prepare = f.heap.class_method(prepare).unwrap();
    f.heap
        .set_attr(meta, "__prepare__", Value::Object(prepare))
        .unwrap();
    let new = f.function(
        "__new__",
        meta_new,
        &["meta", "name", "bases", "namespace"],
        true,
    );
    let init = f.function(
        "__init__",
        meta_init,
        &["cls", "name", "bases", "namespace"],
        true,
    );
    f.heap
        .set_attr(meta, "__new__", Value::Object(new))
        .unwrap();
    f.heap
        .set_attr(meta, "__init__", Value::Object(init))
        .unwrap();
    let body = f.function("body", class_body, &["namespace"], false);
    let child = f
        .heap
        .build_class(
            ClassSpec {
                name: "Child".into(),
                module: "fixture".into(),
                bases: vec![base],
                metaclass: Some(meta),
                keywords: vec![("flag".into(), Value::from("yes"))],
            },
            body,
        )
        .unwrap();
    let child = child.get().unwrap().object().unwrap();
    json!({"events":f.events(),"name":f.heap.type_metadata(child).unwrap().name,"metaclass":f.heap.type_metadata(f.heap.metaclass(child).unwrap().unwrap()).unwrap().name})
}

fn raise_fixture(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let exception = heap
        .get_attr(env.unwrap(), "exception")?
        .unwrap()
        .object()
        .unwrap();
    Err(heap.raise(exception)?)
}
fn exception_case() -> Json {
    let mut f = Fixture::new();
    let exception = f
        .heap
        .exception("ValueError", "identity fixture", None)
        .unwrap();
    f.heap
        .set_attr(f.env, "exception", Value::Object(exception))
        .unwrap();
    let descriptor_class = f.typ("FailingDescriptor", vec![]);
    let getter = f.function(
        "__get__",
        raise_fixture,
        &["self", "instance", "owner"],
        false,
    );
    f.heap
        .set_attr(descriptor_class, "__get__", Value::Object(getter))
        .unwrap();
    let descriptor = f.heap.instance(descriptor_class).unwrap();
    let class = f.typ("Owner", vec![]);
    f.heap
        .set_attr(class, "field", Value::Object(descriptor))
        .unwrap();
    let instance = f.heap.instance(class).unwrap();
    let caught = match f.heap.get_attribute(Value::Object(instance), "field") {
        Err(RuntimeError::Raised(handle)) => handle,
        _ => panic!("expected identity-preserving exception"),
    };
    f.heap.collect().unwrap();
    let info = f.heap.exception_info(caught).unwrap();
    json!({"same_exception":caught==exception,"type":info.type_name,"message":info.message})
}

fn set_name_exception_case() -> Json {
    let mut f = Fixture::new();
    let exception = f.heap.exception("ValueError", "identity", None).unwrap();
    f.heap
        .set_attr(f.env, "exception", Value::Object(exception))
        .unwrap();
    let descriptor_class = f.typ("Descriptor", vec![]);
    let fail = f.function(
        "__set_name__",
        raise_fixture,
        &["self", "owner", "name"],
        false,
    );
    f.heap
        .set_attr(descriptor_class, "__set_name__", Value::Object(fail))
        .unwrap();
    let descriptor = f.heap.instance(descriptor_class).unwrap();
    let namespace = f.heap.dict().unwrap();
    f.heap
        .dict_set(namespace, Value::from("field"), Value::Object(descriptor))
        .unwrap();
    let caught = match f.heap.type_new(
        "Owner".into(),
        "fixture".into(),
        vec![],
        namespace,
        None,
        vec![],
    ) {
        Err(RuntimeError::Raised(exception)) => exception,
        _ => panic!("expected original __set_name__ error"),
    };
    let info = f.heap.exception_info(caught).unwrap();
    json!({"same_exception":caught==exception,"type":info.type_name,"message":info.message,"cause_none":info.cause.is_none(),"notes":info.notes})
}
fn meta_call(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let class = object(&arguments, "cls");
    heap.set_attr(class, "called", Value::Bool(true))?;
    let value = heap.call_type_default(class, CallArgs::default())?;
    value.get()
}
fn metaclass_call_case() -> Json {
    let mut f = Fixture::new();
    let meta = f.typ("MetaCall", vec![]);
    let method = f.function("__call__", meta_call, &["cls"], false);
    f.heap
        .set_attr(meta, "__call__", Value::Object(method))
        .unwrap();
    let owner = f.typ("Owner", vec![]);
    f.heap.set_metaclass(owner, Some(meta)).unwrap();
    let instance = f
        .heap
        .call(owner, CallArgs::default())
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    json!({"called":f.heap.get_attr(owner,"called").unwrap()==Some(Value::Bool(true)),"instance":f.heap.instance_class(instance).unwrap()==owner})
}

pub fn run() -> Json {
    let f = Fixture::new();
    let a = f.typ("A", vec![]);
    let b = f.typ("B", vec![a]);
    let c = f.typ("C", vec![a]);
    let d = f.typ("D", vec![b, c]);
    let mro = f
        .heap
        .type_mro(d)
        .unwrap()
        .iter()
        .map(|h| f.heap.type_metadata(*h).unwrap().name)
        .collect::<Vec<_>>();
    let x = f.typ("X", vec![]);
    let y = f.typ("Y", vec![]);
    let xy = f.typ("XY", vec![x, y]);
    let yx = f.typ("YX", vec![y, x]);
    let conflict = matches!(
        f.heap.type_object(TypeMetadata {
            name: "Conflict".into(),
            module: "fixture".into(),
            bases: vec![xy, yx]
        }),
        Err(RuntimeError::TypeError(_))
    );
    let mut f = f;
    let new_only = f.typ("NewOnly", vec![]);
    let new = f.function("__new__", object_new, &["cls", "value"], false);
    f.heap
        .set_attr(new_only, "__new__", Value::Object(new))
        .unwrap();
    let instance = f
        .heap
        .call(new_only, call_args(vec![Value::from(7i64)]))
        .unwrap();
    let new_only_ok = f
        .heap
        .kind(instance.get().unwrap().object().unwrap())
        .unwrap()
        == ObjectKind::Instance;
    fn noninstance(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        Ok(Value::from(99i64))
    }
    let other = f.typ("NonInstance", vec![]);
    let new = f.function("__new__", noninstance, &["cls", "value"], false);
    f.heap
        .set_attr(other, "__new__", Value::Object(new))
        .unwrap();
    let other = f
        .heap
        .call(other, call_args(vec![Value::from(7i64)]))
        .unwrap()
        .get()
        .unwrap();
    json!({"c3_mro":mro,"c3_conflict":conflict,"descriptors":descriptor_case(),"class_call":call_case(),"class_hooks":hooks_case(),"exception_identity":exception_case(),"new_only":new_only_ok,"noninstance_new":text(other),"set_name_exception":set_name_exception_case(),"metaclass_call":metaclass_call_case()})
}
