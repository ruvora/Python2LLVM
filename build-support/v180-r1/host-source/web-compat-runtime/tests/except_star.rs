use pyrustc_web_compat_runtime::*;
fn leaf(h: &Heap, k: BuiltinType, s: &str) -> ObjectHandle {
    h.builtin_exception(k, vec![Value::from(s)], None).unwrap()
}
fn group(h: &Heap, name: &str, children: Vec<ObjectHandle>) -> ObjectHandle {
    let t = h
        .tuple(children.into_iter().map(Value::Object).collect())
        .unwrap();
    h.builtin_exception(
        BuiltinType::BaseExceptionGroup,
        vec![Value::from(name), Value::Object(t)],
        None,
    )
    .unwrap()
}
fn children(h: &Heap, g: ObjectHandle) -> Vec<ObjectHandle> {
    h.tuple_items(h.exception_group_children(g).unwrap())
        .unwrap()
        .into_iter()
        .map(|v| v.object().unwrap())
        .collect()
}
fn selector(h: &Heap, k: BuiltinType) -> Value {
    Value::Object(h.builtin_type(k).unwrap())
}
fn raised(flow: CapturedFlow) -> ObjectHandle {
    let Err(RuntimeError::Raised(h)) = flow.outcome else {
        panic!("expected raised flow")
    };
    h
}
#[test]
fn new_errors_precede_projected_bare_reraises_and_unmatched_leaves() {
    let h = Heap::new();
    let caller = leaf(&h, BuiltinType::KeyError, "caller");
    let _caller = h.enter_exception(caller).unwrap();
    let a = leaf(&h, BuiltinType::ValueError, "a");
    let b = leaf(&h, BuiltinType::TypeError, "b");
    let c = leaf(&h, BuiltinType::IndexError, "c");
    let g = group(&h, "root", vec![a, b, c]);
    let mut state = h.begin_except_star(h.raise_explicit(g).unwrap()).unwrap();
    let v = state
        .select(selector(&h, BuiltinType::ValueError))
        .unwrap()
        .unwrap();
    let vh = v.get().unwrap().object().unwrap();
    assert_eq!(children(&h, vh), vec![a]);
    assert_eq!(h.active_exception().unwrap(), Some(vh));
    let new = leaf(&h, BuiltinType::RuntimeError, "new");
    let e = h.prepare_error(h.raise(new).unwrap()).unwrap();
    state
        .record_handler(CapturedFlow::new(&h, Err(e)).unwrap())
        .unwrap();
    assert_eq!(h.active_exception().unwrap(), Some(vh));
    let t = state
        .select(selector(&h, BuiltinType::TypeError))
        .unwrap()
        .unwrap();
    let th = t.get().unwrap().object().unwrap();
    assert_eq!(children(&h, th), vec![b]);
    state
        .record_handler(CapturedFlow::new(&h, Err(h.reraise().unwrap())).unwrap())
        .unwrap();
    let result = raised(state.finish().unwrap());
    let parts = children(&h, result);
    assert_eq!(parts[0], new);
    assert_eq!(children(&h, parts[1]), vec![b, c]);
    assert_eq!(h.exception_info(new).unwrap().context, Some(vh));
    assert_eq!(h.exception_info(parts[1]).unwrap().context, Some(caller));
    assert_eq!(h.exception_info(result).unwrap().context, None);
    assert_eq!(h.active_exception().unwrap(), Some(caller));
    h.clear_exception(result).unwrap();
}
#[test]
fn naked_exceptions_wrap_only_on_match_and_bare_reraise_keeps_the_wrapper() {
    let h = Heap::new();
    let e = leaf(&h, BuiltinType::ValueError, "naked");
    let mut state = h.begin_except_star(h.raise(e).unwrap()).unwrap();
    assert!(state
        .select(selector(&h, BuiltinType::TypeError))
        .unwrap()
        .is_none());
    assert_eq!(raised(state.finish().unwrap()), e);
    h.clear_exception(e).unwrap();
    let mut state = h.begin_except_star(h.raise(e).unwrap()).unwrap();
    let matched = state
        .select(selector(&h, BuiltinType::ValueError))
        .unwrap()
        .unwrap();
    let wrapper = matched.get().unwrap().object().unwrap();
    assert_ne!(wrapper, e);
    assert_eq!(children(&h, wrapper), vec![e]);
    assert_eq!(
        h.exception_info(wrapper).unwrap().arguments[0],
        Value::from("")
    );
    assert_eq!(
        h.kind(
            h.exception_info(wrapper).unwrap().arguments[1]
                .object()
                .unwrap()
        )
        .unwrap(),
        ObjectKind::Tuple
    );
    state
        .record_handler(CapturedFlow::new(&h, Err(h.reraise().unwrap())).unwrap())
        .unwrap();
    assert_eq!(raised(state.finish().unwrap()), wrapper);
    h.clear_exception(wrapper).unwrap();
}
#[test]
fn every_selector_is_validated_after_exhaustion_and_previous_match_is_still_active() {
    let h = Heap::new();
    let e = leaf(&h, BuiltinType::ValueError, "v");
    let mut state = h.begin_except_star(h.raise(e).unwrap()).unwrap();
    let matched = state
        .select(selector(&h, BuiltinType::ValueError))
        .unwrap()
        .unwrap();
    let current = matched.get().unwrap().object().unwrap();
    state
        .record_handler(CapturedFlow::new(&h, Ok(Flow::Next)).unwrap())
        .unwrap();
    assert_eq!(h.active_exception().unwrap(), Some(current));
    let invalid = state.select(selector(&h, BuiltinType::Int)).err().unwrap();
    let error = h.prepare_error(invalid).unwrap();
    let RuntimeError::Raised(error) = error else {
        panic!()
    };
    assert_eq!(h.exception_info(error).unwrap().context, Some(current));
    h.clear_exception(error).unwrap();
    assert!(state
        .select(selector(&h, BuiltinType::TypeError))
        .unwrap()
        .is_none());
    assert!(state.finish().unwrap().is_next());
    assert_eq!(h.active_exception().unwrap(), None);
}
#[test]
fn internal_handler_failures_are_not_turned_into_group_children_or_suppressed() {
    let h = Heap::new();
    let caller = leaf(&h, BuiltinType::KeyError, "caller");
    let _caller = h.enter_exception(caller).unwrap();
    let e = leaf(&h, BuiltinType::ValueError, "v");
    let mut state = h.begin_except_star(h.raise(e).unwrap()).unwrap();
    state.select(selector(&h, BuiltinType::ValueError)).unwrap();
    let error = state
        .record_handler(
            CapturedFlow::new(&h, Err(RuntimeError::Unsupported("native boundary"))).unwrap(),
        )
        .err()
        .unwrap();
    assert!(matches!(
        error,
        RuntimeError::Unsupported("native boundary")
    ));
    drop(state);
    assert_eq!(h.active_exception().unwrap(), Some(caller));
}
#[test]
fn fully_handled_groups_release_all_private_control_roots_and_cycles() {
    let h = Heap::new();
    let e = leaf(&h, BuiltinType::ValueError, "v");
    let g = group(&h, "g", vec![e]);
    h.set_exception_arguments(e, vec![Value::Object(g)])
        .unwrap();
    let mut state = h.begin_except_star(h.raise(g).unwrap()).unwrap();
    let matched = state
        .select(selector(&h, BuiltinType::Exception))
        .unwrap()
        .unwrap();
    assert_eq!(matched.get().unwrap(), Value::Object(g));
    drop(matched);
    state
        .record_handler(CapturedFlow::new(&h, Ok(Flow::Next)).unwrap())
        .unwrap();
    assert!(state.finish().unwrap().is_next());
    h.collect().unwrap();
    assert!(matches!(h.kind(g), Err(RuntimeError::StaleHandle(_))));
    assert!(matches!(h.kind(e), Err(RuntimeError::StaleHandle(_))));
}
