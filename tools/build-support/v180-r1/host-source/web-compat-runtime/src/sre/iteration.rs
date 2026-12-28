//! Lazy Pattern.finditer over the original subject and the native regex plan.
use super::scan::{MatchCursor, SearchText};
use super::*;
use crate::heap::NativeInstancePayload;
use std::{cell::RefCell, rc::Rc};

#[derive(Debug)]
pub(crate) struct RegexIteration {
    pattern: ObjectHandle,
    plan: Arc<RegexPlan>,
    text: SearchText,
    position: usize,
    endpos: usize,
    cursor: RefCell<MatchCursor>,
}

impl RegexIteration {
    pub(crate) fn edges(&self) -> Vec<Value> {
        vec![Value::Object(self.pattern), self.text.subject().clone()]
    }
}

pub(super) fn finditer(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let pattern = receiver(heap, environment)?;
    let arguments = arguments(&call, &["string", "pos", "endpos"], 1, "finditer")?;
    let (position, endpos) = search_bounds(heap, &arguments)?;
    let subject = arguments[0].as_ref().expect("required regex subject");
    let _roots = [
        heap.root(Value::Object(pattern))?,
        heap.root(subject.clone())?,
    ];
    let info = heap.regex_pattern_info(pattern)?;
    let text = SearchText::new(heap, &info, subject)?;
    let position = (position.max(0) as usize).min(text.len());
    let endpos = (endpos.max(0) as usize).min(text.len());
    let class = heap.builtin_type(BuiltinType::Object)?;
    let scanner = heap.allocate_instance_payload(
        class,
        Some(NativeInstancePayload::RegexIteration(Rc::new(
            RegexIteration {
                pattern,
                plan: info.plan,
                text,
                position,
                endpos,
                cursor: RefCell::new(MatchCursor::new(position, endpos)),
            },
        ))),
    )?;
    let _scanner = heap.root(Value::Object(scanner))?;
    let callable = heap.builtin_function(NativeFunction {
        code: search,
        environment: Some(scanner),
        metadata: FunctionMetadata {
            name: "search".into(),
            qualname: "SRE_Scanner.search".into(),
            module: "re".into(),
            ..Default::default()
        },
    })?;
    heap.callable_iterator(Value::Object(callable), Value::None)?
        .get()
}

fn search(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let environment = environment.expect("native regex iterator environment");
    let Some(NativeInstancePayload::RegexIteration(iteration)) =
        heap.native_instance_payload(environment)?
    else {
        return Err(RuntimeError::Unsupported(
            "native regex iterator is missing its search state",
        ));
    };
    let result = iteration
        .cursor
        .try_borrow_mut()
        .map_err(|_| RuntimeError::BorrowConflict)?
        .next(&iteration.plan, iteration.text.units())?;
    let Some(result) = result else {
        return Ok(Value::None);
    };
    let matched = heap.allocate_regex_match(NativeRegexMatchInfo {
        pattern: iteration.pattern,
        string: iteration.text.subject().clone(),
        position: iteration.position,
        endpos: iteration.endpos,
        result,
        regs_cache: None,
    })?;
    Ok(Value::Object(matched))
}
