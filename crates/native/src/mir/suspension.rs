//! Compute local frame requirements on frozen control flow before choosing an
//! external continuation ABI. A may-own slot stays guarded by its ownership
//! token even when the value is dead on the normal continuation.
use super::{BlockId, Fallible, Function, IoKind, LocalId, Op, Term, Ty};
use std::collections::BTreeSet;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SuspensionKind {
    TcpReceive,
    HttpRead,
    HttpWrite,
    HttpSleep,
    ServiceCheckpoint,
    ServiceOperation(super::hir::ServiceOperation),
    Call(usize),
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Suspension {
    pub kind: SuspensionKind,
    pub waiting: BlockId,
    pub resume: BlockId,
    pub failure: Option<BlockId>,
    pub live: BTreeSet<LocalId>,
    pub bytes_cleanup: BTreeSet<LocalId>,
}

pub(crate) fn transitive(functions: &[Function]) -> BTreeSet<usize> {
    let mut suspending = BTreeSet::new();
    loop {
        let count = suspending.len();
        for (index, function) in functions.iter().enumerate() {
            if function.blocks.iter().any(|block| site_kind(block.end.as_ref(), &suspending).is_some()) {
                suspending.insert(index);
            }
        }
        if suspending.len() == count {
            return suspending;
        }
    }
}

fn site_kind(end: Option<&Term>, may_suspend: &BTreeSet<usize>) -> Option<SuspensionKind> {
    let Some(Term::Try { operation, .. }) = end else { return None };
    match operation {
        Fallible::NativeIo(IoKind::AwaitTcpReceive, _) => Some(SuspensionKind::TcpReceive),
        Fallible::NativeIo(IoKind::AwaitHttpRead, _) => Some(SuspensionKind::HttpRead),
        Fallible::NativeIo(IoKind::AwaitHttpWrite, _) => Some(SuspensionKind::HttpWrite),
        Fallible::NativeIo(IoKind::AwaitHttpSleep, _) => Some(SuspensionKind::HttpSleep),
        Fallible::ServiceCheckpoint => Some(SuspensionKind::ServiceCheckpoint),
        Fallible::ServiceAwait(operation, _) => Some(SuspensionKind::ServiceOperation(*operation)),
        Fallible::Call(function, _) if may_suspend.contains(function) => Some(SuspensionKind::Call(*function)),
        _ => None,
    }
}

pub(crate) fn sites(function: &Function, may_suspend: &BTreeSet<usize>) -> Vec<Suspension> {
    let successors: Vec<Vec<BlockId>> = function.blocks.iter().enumerate().map(|(i, block)| {
        let mut edges = match block.end.as_ref() {
            Some(Term::Jump(edge)) => vec![edge.target],
            Some(Term::If(_, first, second)) => vec![first.target, second.target],
            Some(Term::Try { success, .. }) => vec![*success],
            _ => vec![],
        };
        edges.extend(function.failure_targets.get(&BlockId(i)).copied());
        edges
    }).collect();
    let mut live_in = vec![BTreeSet::new(); successors.len()];
    loop {
        let mut changed = false;
        for (i, block) in function.blocks.iter().enumerate().rev() {
            let mut before: BTreeSet<_> = successors[i].iter().flat_map(|b| live_in[b.0].iter().copied()).collect();
            for (_, op) in block.ops.iter().rev() {
                match op {
                    Op::Store(local, _) => { before.remove(local); }
                    Op::Load(local) => { before.insert(*local); }
                    _ => {}
                }
            }
            changed |= before != live_in[i];
            live_in[i] = before;
        }
        if !changed {
            break;
        }
    }

    let mut initialized = vec![None::<BTreeSet<LocalId>>; successors.len()];
    initialized[0] = Some((0..function.params.len()).map(LocalId).collect());
    let mut initialized_after = vec![None; successors.len()];
    loop {
        let mut changed = false;
        for (i, block) in function.blocks.iter().enumerate() {
            let Some(mut after) = initialized[i].clone() else { continue };
            after.extend(block.ops.iter().filter_map(|(_, op)| match op {
                Op::Store(local, _) => Some(*local),
                _ => None,
            }));
            for edge in &successors[i] {
                let incoming = &mut initialized[edge.0];
                let previous = incoming.as_ref().map(BTreeSet::len);
                let target = incoming.get_or_insert_with(BTreeSet::new);
                target.extend(after.iter().copied());
                changed |= previous != Some(target.len());
            }
            initialized_after[i] = Some(after);
        }
        if !changed {
            break;
        }
    }

    function.blocks.iter().enumerate().filter_map(|(i, block)| {
        let kind = site_kind(block.end.as_ref(), may_suspend)?;
        let Some(Term::Try { success, .. }) = block.end.as_ref() else { return None };
        let after = initialized_after[i].as_ref()?;
        let waiting = BlockId(i);
        let failure = function.failure_targets.get(&waiting).copied();
        let mut live = live_in[success.0].clone();
        if let Some(error) = failure {
            live.extend(live_in[error.0].iter().copied());
        }
        let bytes_cleanup = after.iter().copied().filter(|id| function.locals[id.0] == Ty::Bytes).collect();
        Some(Suspension { kind, waiting, resume: *success, failure, live, bytes_cleanup })
    }).collect()
}
