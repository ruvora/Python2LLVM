//! LLVM export for verified HTTP timer continuations.
use super::{Block, BlockId, Fallible, Function, IoKind, LocalId, Op, Term, Ty, ValueId, VerifiedMir, suspension};
use crate::hir::Constant;

pub(super) fn emit(mir: &VerifiedMir) -> Result<String, String> {
    let error = || "E1784 unsupported HTTP timer continuation".to_owned();
    let functions = &mir.functions;
    let may_suspend = suspension::transitive(functions);
    let mut live = may_suspend.iter();
    let child_index = *live.next().ok_or_else(error)?;
    let function = functions.get(child_index).ok_or_else(error)?;
    let parent = live.next().map(|&index| &functions[index]);
    if live.next().is_some() || function.params != [Ty::Bytes] || function.result != Ty::Bytes
        || function.locals != [Ty::Bytes, Ty::Bytes] || function.local_exception_flow
        || !function.failure_targets.is_empty() || !function.loop_latches.is_empty()
    {
        return Err(error());
    }
    let [entry, waiting, resumed] = function.blocks.as_slice() else { return Err(error()) };
    let [(input, Op::Load(LocalId(0))), (suffix, Op::Bytes(bytes))] = entry.ops.as_slice()
        else { return Err(error()) };
    let Some(Term::Try { operation: Fallible::BytesConcat(left, right), success: BlockId(1), .. }) = &entry.end
        else { return Err(error()) };
    let ([(save, Op::Store(LocalId(1), saved)), (duration, Op::Const(Constant::Int(micros)))], [owner]) =
        (waiting.ops.as_slice(), waiting.params.as_slice()) else { return Err(error()) };
    let Some(Term::Try { operation: Fallible::NativeIo(IoKind::AwaitHttpSleep, args),
                        success: BlockId(2), .. }) = &waiting.end else { return Err(error()) };
    let [(result, Op::Load(LocalId(1)))] = resumed.ops.as_slice() else { return Err(error()) };
    let sites = suspension::sites(function, &may_suspend);
    let [site] = sites.as_slice() else { return Err(error()) };
    if left != input || right != suffix || saved != owner || save == owner || !entry.params.is_empty()
        || args != &[*duration] || !matches!(resumed.end, Some(Term::Return(id)) if id == *result)
        || site.kind != suspension::SuspensionKind::HttpSleep || site.failure.is_some()
        || site.live.iter().copied().ne([LocalId(1)]) || !site.bytes_cleanup.contains(&LocalId(1))
        || !bytes.is_empty() || !(0..=60_000_000).contains(micros)
    {
        return Err(error());
    }
    let mut ir = format!(r#"target triple = "x86_64-unknown-linux-gnu"
; verified HTTP timer bb{} -> bb{}, owned live local 1
declare i32 @pyr_native_bytes_concat(ptr, ptr, i64, ptr, i64)

define i64 @pyr_http_timer_micros() {{
  ret i64 {micros}
}}

define i32 @pyr_http_timer_save(ptr %slot, ptr %data, i64 %length) {{
  %status = call i32 @pyr_native_bytes_concat(ptr %slot, ptr %data, i64 %length, ptr null, i64 0)
  ret i32 %status
}}

define void @pyr_http_timer_take(ptr %slot, ptr %out) {{
  %saved = load {{ ptr, i64, ptr }}, ptr %slot, align 8
  store {{ ptr, i64, ptr }} zeroinitializer, ptr %slot, align 8
  store {{ ptr, i64, ptr }} %saved, ptr %out, align 8
  ret void
}}
"#, site.waiting.0, site.resume.0);
    if let Some(parent) = parent {
        if !two_calls(parent, child_index, &may_suspend) {
            return Err(error());
        }
        ir.push_str(r#"
; checked parent calls bb0 -> bb1 and bb1 -> bb2, live child result local 2
define i32 @pyr_http_timer_join(ptr %out, ptr %first, i64 %first_len, ptr %second, i64 %second_len) {
  %status = call i32 @pyr_native_bytes_concat(ptr %out, ptr %first, i64 %first_len, ptr %second, i64 %second_len)
  ret i32 %status
}
"#);
    }
    Ok(ir)
}

fn child_call(block: &Block, child: usize, input: ValueId, next: usize) -> bool {
    matches!(&block.end, Some(Term::Try { operation: Fallible::Call(target, args), success: BlockId(to), .. })
             if *target == child && args.as_slice() == [input] && *to == next)
}

fn two_calls(parent: &Function, child: usize, may_suspend: &std::collections::BTreeSet<usize>) -> bool {
    if parent.params != [Ty::Bytes, Ty::Bytes] || parent.result != Ty::Bytes
        || parent.locals != [Ty::Bytes, Ty::Bytes, Ty::Bytes, Ty::Bytes] || parent.local_exception_flow
        || !parent.failure_targets.is_empty() || !parent.loop_latches.is_empty()
    {
        return false;
    }
    let [entry, between, join, finish] = parent.blocks.as_slice() else { return false };
    let [(left, Op::Load(LocalId(0)))] = entry.ops.as_slice() else { return false };
    let ([( _, Op::Store(LocalId(2), saved)), (right, Op::Load(LocalId(1)))], [first]) =
        (between.ops.as_slice(), between.params.as_slice()) else { return false };
    let ([( _, Op::Store(LocalId(3), stored)), (a, Op::Load(LocalId(2))), (b, Op::Load(LocalId(3)))], [second]) =
        (join.ops.as_slice(), join.params.as_slice()) else { return false };
    let [result] = finish.params.as_slice() else { return false };
    let sites = suspension::sites(parent, may_suspend);
    let [first_wait, second_wait] = sites.as_slice() else { return false };
    entry.params.is_empty() && saved == first && stored == second
        && child_call(entry, child, *left, 1) && child_call(between, child, *right, 2)
        && matches!(&join.end, Some(Term::Try { operation: Fallible::BytesConcat(x, y),
                                             success: BlockId(3), .. }) if x == a && y == b)
        && finish.ops.is_empty() && matches!(finish.end, Some(Term::Return(id)) if id == *result)
        && first_wait.failure.is_none() && first_wait.live.iter().copied().eq([LocalId(1)])
        && second_wait.failure.is_none() && second_wait.live.iter().copied().eq([LocalId(2)])
        && second_wait.bytes_cleanup.contains(&LocalId(2))
}
