use crate::hir::{IoKind, LocalId};
use crate::mir::{Block, BlockId, Fallible, Function, Op, Term, ValueId, VerifiedMir,
    suspension::{self, Suspension, SuspensionKind}};
use crate::SemanticType as Ty;

enum Continuation<'a> {
    Direct,
    Concat(&'a [u8], &'a [u8]),
}

fn receives(block: &Block, inputs: &[ValueId], next: usize) -> bool {
    matches!(&block.end, Some(Term::Try {
        operation: Fallible::NativeIo(IoKind::AwaitTcpReceive, args),
        success: BlockId(to), ..
    }) if args.as_slice() == inputs && *to == next)
}

fn returns(block: &Block) -> bool {
    matches!((block.params.as_slice(), &block.end),
        ([result], Some(Term::Return(value))) if result == value) && block.ops.is_empty()
}

fn owned_locals(function: &Function) -> Option<Continuation<'_>> {
    let [entry, waiting, resumed, returned] = function.blocks.as_slice() else { return None };
    let [(left, Op::Bytes(first)), (right, Op::Bytes(second))] = entry.ops.as_slice() else { return None };
    let (Some(Term::Try { operation: Fallible::BytesConcat(a, b), success: BlockId(1), .. }), [prefix])
        = (&entry.end, waiting.params.as_slice()) else { return None };
    let [(_, Op::Store(LocalId(3), saved)), (port, Op::Load(LocalId(0))),
        (count, Op::Load(LocalId(1))), (wait, Op::Load(LocalId(2)))] = waiting.ops.as_slice()
        else { return None };
    let ([payload], [(_, Op::Store(LocalId(4), stored)), (l, Op::Load(LocalId(3))),
        (r, Op::Load(LocalId(4)))]) = (resumed.params.as_slice(), resumed.ops.as_slice())
        else { return None };
    let Some(Term::Try { operation: Fallible::BytesConcat(x, y), success: BlockId(3), .. })
        = &resumed.end else { return None };
    (entry.params.is_empty() && function.locals == [Ty::Int, Ty::Int, Ty::Int, Ty::Bytes, Ty::Bytes]
        && a == left && b == right && saved == prefix
        && receives(waiting, &[*port, *count, *wait], 2)
        && stored == payload && x == l && y == r && returns(returned))
        .then_some(Continuation::Concat(first, second))
}

fn direct(function: &Function) -> Option<Continuation<'_>> {
    let [entry, returned] = function.blocks.as_slice() else { return None };
    let [(port, Op::Load(LocalId(0))), (count, Op::Load(LocalId(1))), (wait, Op::Load(LocalId(2)))]
        = entry.ops.as_slice() else { return None };
    (function.locals == [Ty::Int, Ty::Int, Ty::Int] && entry.params.is_empty()
        && receives(entry, &[*port, *count, *wait], 1) && returns(returned)).then_some(Continuation::Direct)
}

struct ReceiveProgram {
    steps: Vec<[usize; 3]>,
    operands: [usize; 2],
}

fn save_child(block: &Block, local: usize) -> Option<&[(ValueId, Op)]> {
    let ([received], [(_, Op::Store(LocalId(slot), value)), remaining @ ..]) =
        (block.params.as_slice(), block.ops.as_slice()) else { return None };
    (*slot == local && value == received).then_some(remaining)
}

fn nested(function: &Function, functions: &[Function], sites: &[Suspension]) -> Option<ReceiveProgram> {
    let count = sites.len();
    let argc = function.params.len();
    if !(2..=32).contains(&count) || !(1..=32).contains(&argc)
        || function.params.iter().any(|ty| *ty != Ty::Int)
        || function.blocks.len() != count + 2 || function.locals.len() != argc + count
        || function.locals[argc..].iter().any(|ty| *ty != Ty::Bytes)
    {
        return None;
    }
    let mut steps = Vec::with_capacity(count);
    for (index, site) in sites.iter().enumerate() {
        let block = &function.blocks[index];
        let Some(Term::Try { operation: Fallible::Call(callee, values), .. }) = &block.end else { return None };
        let child = functions.get(*callee)?;
        if site.kind != SuspensionKind::Call(*callee) || site.waiting != BlockId(index)
            || site.resume != BlockId(index + 1) || site.failure.is_some()
            || child.local_exception_flow || !child.failure_targets.is_empty() || direct(child).is_none()
            || site.bytes_cleanup.iter().map(|slot| slot.0).ne(argc..argc + index)
            || site.live.iter().any(|slot| slot.0 >= argc + index)
        {
            return None;
        }
        let args = if index == 0 && block.params.is_empty() {
            block.ops.as_slice()
        } else {
            save_child(block, argc + index.checked_sub(1)?)?
        };
        let [(port, Op::Load(LocalId(p))), (limit, Op::Load(LocalId(l))), (timeout, Op::Load(LocalId(t)))]
            = args else { return None };
        if values.as_slice() != [*port, *limit, *timeout] || [*p, *l, *t].iter().any(|&arg| arg >= argc) {
            return None;
        }
        steps.push([*p, *l, *t]);
    }
    let finish = &function.blocks[count];
    let [(left, Op::Load(LocalId(l))), (right, Op::Load(LocalId(r)))]
        = save_child(finish, argc + count - 1)? else { return None };
    let Some(Term::Try { operation: Fallible::BytesConcat(a, b), success, .. }) = &finish.end
        else { return None };
    if a != left || b != right || *success != BlockId(count + 1) || !returns(&function.blocks[count + 1]) {
        return None;
    }
    Some(ReceiveProgram { steps, operands: [l.checked_sub(argc)?, r.checked_sub(argc)?] })
}

fn emit_program(function: &Function, program: ReceiveProgram, sites: &[Suspension]) -> String {
    use std::fmt::Write;
    let mut ir = String::from("target triple = \"x86_64-unknown-linux-gnu\"\n");
    for site in sites {
        writeln!(ir, "; verified child {} -> {}, live {:?}, owned bytes {:?}",
            site.waiting.0, site.resume.0, site.live, site.bytes_cleanup).unwrap();
    }
    let mut params = String::from("ptr %out, ptr %reactor");
    for arg in 0..function.params.len() {
        write!(params, ", i64 %arg{arg}").unwrap();
    }
    let step_ty = "{ i64, i64, i64 }";
    let count = program.steps.len();
    let array = format!("[{count} x {step_ty}]");
    writeln!(ir, "declare i32 @pyr_native_bytes_concat(ptr, ptr, i64, ptr, i64)").unwrap();
    writeln!(ir, "declare i32 @pyr_receive_program_start(ptr, ptr, ptr, i64, i64, i64, ptr)").unwrap();
    writeln!(ir, "define i32 @pyr_generated_program_start({params}) {{\nentry:\n  %steps = alloca {array}, align 8").unwrap();
    for (row, args) in program.steps.iter().enumerate() {
        let mut previous = "undef".to_string();
        for (field, arg) in args.iter().enumerate() {
            let dest = format!("%step{row}_{field}");
            writeln!(ir, "  {dest} = insertvalue {step_ty} {previous}, i64 %arg{arg}, {field}").unwrap();
            previous = dest;
        }
        writeln!(ir, "  %slot{row} = getelementptr {array}, ptr %steps, i32 0, i32 {row}").unwrap();
        writeln!(ir, "  store {step_ty} {previous}, ptr %slot{row}, align 8").unwrap();
    }
    let [left, right] = program.operands;
    writeln!(ir, "  %status = call i32 @pyr_receive_program_start(ptr %out, ptr %reactor, ptr %steps, i64 {count}, i64 {left}, i64 {right}, ptr @pyr_native_bytes_concat)\n  ret i32 %status\n}}").unwrap();
    for (name, arguments) in FRAME_OPERATIONS {
        emit_forwarder(&mut ir, "pyr_receive_program", "pyr_generated_program", name, arguments);
    }
    ir
}

const FRAME_OPERATIONS: [(&str, &str); 6] = [
    ("event", "ptr %frame, i64 %generation"),
    ("expire", "ptr %frame"),
    ("info", "ptr %frame, ptr %generation, ptr %deadline"),
    ("cancel", "ptr %frame"),
    ("take", "ptr %frame, ptr %out"),
    ("drop", "ptr %frame"),
];

/// Freeze the data flow on both sides of one await before choosing the frame
/// layout and checked completion. Other error and loop edges are unexported.
pub fn emit(mir: &VerifiedMir, name: &str) -> Result<String, String> {
    let rejected = || format!("E1760 {name}: unsupported external TCP receive continuation");
    let mut matching = mir.functions().iter().filter(|function| function.name == name);
    let function = matching.next().ok_or_else(rejected)?;
    let parameters = [Ty::Int, Ty::Int, Ty::Int];
    if matching.next().is_some() || function.result != Ty::Bytes || function.local_exception_flow
        || !function.failure_targets.is_empty() || !function.loop_latches.is_empty()
    {
        return Err(rejected());
    }
    let may_suspend = suspension::transitive(mir.functions());
    let suspensions = suspension::sites(function, &may_suspend);
    if let Some(program) = nested(function, mir.functions(), &suspensions) {
        return Ok(emit_program(function, program, &suspensions));
    }
    if function.params != parameters {
        return Err(rejected());
    }
    let continuation = direct(function).or_else(|| owned_locals(function)).ok_or_else(rejected)?;
    let [frame] = suspensions.as_slice() else { return Err(rejected()) };
    let expected_local = match continuation {
        Continuation::Direct => None,
        Continuation::Concat(..) => Some(LocalId(3)),
    };
    let expected: std::collections::BTreeSet<_> = expected_local.into_iter().collect();
    if frame.failure.is_some() || frame.live != expected || frame.bytes_cleanup != expected {
        return Err(rejected());
    }
    let mut ir = String::from("target triple = \"x86_64-unknown-linux-gnu\"\n");
    ir.push_str(&format!("; verified suspension {} -> {}, live {:?}, owned bytes {:?}\n",
        frame.waiting.0, frame.resume.0, frame.live, frame.bytes_cleanup));
    let start = "ptr %out, ptr %reactor, i64 %port, i64 %limit, i64 %timeout";
    if let Continuation::Concat(first, second) = continuation {
        use std::fmt::Write;
        for (literal, bytes) in [("first", first), ("second", second)] {
            write!(ir, "@{literal} = private constant [{} x i8] c\"", bytes.len()).unwrap();
            for byte in bytes {
                write!(ir, "\\{byte:02X}").unwrap();
            }
            ir.push_str("\"\n");
        }
        ir.push_str(&format!(
            "declare i32 @pyr_native_bytes_concat(ptr, ptr, i64, ptr, i64)\n\
             declare i32 @pyr_external_receive_start_concat({start}, ptr, i64, ptr, i64, ptr)\n\
             define i32 @pyr_generated_receive_start({start}) {{\n\
             entry:\n  %status = call i32 @pyr_external_receive_start_concat({start}, ptr @first, i64 {}, ptr @second, i64 {}, ptr @pyr_native_bytes_concat)\n\
             \x20 ret i32 %status\n}}\n", first.len(), second.len()));
    } else {
        emit_forwarder(&mut ir, "pyr_external_receive", "pyr_generated_receive", "start", start);
    }
    for (name, arguments) in FRAME_OPERATIONS {
        emit_forwarder(&mut ir, "pyr_external_receive", "pyr_generated_receive", name, arguments);
    }
    Ok(ir)
}

fn emit_forwarder(ir: &mut String, implementation: &str, exported: &str, name: &str, arguments: &str) {
    ir.push_str(&format!(
            "declare i32 @{implementation}_{name}({arguments})\n\
             define i32 @{exported}_{name}({arguments}) {{\n\
             entry:\n  %status = call i32 @{implementation}_{name}({arguments})\n\
             \x20 ret i32 %status\n}}\n"
    ));
}
