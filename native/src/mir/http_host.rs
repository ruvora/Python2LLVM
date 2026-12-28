//! Lower the bounded HTTP await subset of VerifiedMir to host-owned futures.
//! Each function remains a separate frame. Fallible host operations return
//! through Rust's owned locals so cancellation and errors use the same drops.
use super::{BlockId, Fallible, Function, IoKind, Op, Term, Ty, VerifiedMir, suspension};
use std::fmt::Write;

pub(super) fn emit(mir: &VerifiedMir) -> Result<String, String> {
    let functions = mir.functions();
    let may_suspend = suspension::transitive(functions);
    if !mir.has_http_host_await() {
        return Err("E1772 missing HTTP host await".into());
    }
    let mut pending = may_suspend.clone();
    while !pending.is_empty() {
        let previous = pending.len();
        let deferred = pending.clone();
        pending.retain(|index| functions[*index].blocks.iter().any(|block| matches!(
            &block.end,
            Some(Term::Try { operation: Fallible::Call(callee, _), .. }) if deferred.contains(callee)
        )));
        if previous == pending.len() {
            return Err("E1772 recursive HTTP host continuations are unsupported".into());
        }
    }
    let mut code = String::from("// Generated from VerifiedMir HTTP suspension sites.\n");
    for &index in &may_suspend {
        lower(&mut code, &functions[index], functions, &may_suspend)?;
    }
    Ok(code)
}

fn lower(
    code: &mut String,
    function: &Function,
    functions: &[Function],
    may_suspend: &std::collections::BTreeSet<usize>,
) -> Result<(), String> {
    let reject = || format!("E1772 {}: unsupported HTTP continuation", function.name);
    if !function.name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || function.result != Ty::Bytes
        || function.locals.iter().any(|ty| *ty != Ty::Bytes)
        || function.params.iter().any(|ty| *ty != Ty::Bytes)
        || function.local_exception_flow
        || !function.failure_targets.is_empty()
        || !function.loop_latches.is_empty()
    {
        return Err(reject());
    }
    let sites = suspension::sites(function, may_suspend);
    for site in &sites {
        if site.failure.is_some() || !site.live.is_subset(&site.bytes_cleanup) {
            return Err(reject());
        }
        writeln!(code, "// {} {:?} {} -> {} | live {:?} | cleanup {:?}",
            function.name, site.kind, site.waiting.0, site.resume.0, site.live, site.bytes_cleanup).unwrap();
    }
    write!(code, "pub async fn generated_{}(host: &mut impl pyrustc_web_runtime::NativeHttpHost",
        function.name).unwrap();
    for slot in 0..function.params.len() {
        write!(code, ", arg{slot}: pyrustc_runtime::Bytes").unwrap();
    }
    writeln!(code, ") -> pyrustc_web_runtime::TransportResult<pyrustc_runtime::Bytes> {{").unwrap();
    for slot in 0..function.locals.len() {
        let parameter = slot < function.params.len();
        let stores = function.blocks.iter().flat_map(|block| &block.ops)
            .filter(|(_, op)| matches!(op, Op::Store(local, _) if local.0 == slot)).count();
        let mutable = if stores + usize::from(parameter) > 1 { "mut " } else { "" };
        let initial = if parameter { format!(" = arg{slot}") } else { String::new() };
        writeln!(code, "    let {mutable}local{slot}: pyrustc_runtime::Bytes{initial};").unwrap();
    }
    if !function.blocks[0].params.is_empty() {
        return Err(reject());
    }
    let mut visited = 0;
    for (index, block) in function.blocks.iter().enumerate() {
        for (id, operation) in &block.ops {
            let id = id.0;
            match operation {
                Op::Bytes(bytes) => writeln!(code, "    let _v{id} = host.bytes(&{bytes:?})?;").unwrap(),
                Op::Load(local) => writeln!(code, "    let _v{id} = local{}.clone();", local.0).unwrap(),
                Op::Store(local, value) => writeln!(code, "    local{} = _v{}.clone();", local.0, value.0).unwrap(),
                _ => return Err(reject()),
            }
        }
        match block.end.as_ref() {
            Some(Term::Try { operation, success, .. }) if *success == BlockId(index + 1) => {
                let [result] = function.blocks[success.0].params.as_slice() else { return Err(reject()); };
                if sites.get(visited).is_none_or(|site| site.waiting != BlockId(index) || site.resume != *success) {
                    return Err(reject());
                }
                visited += 1;
                write!(code, "    let _v{} = ", result.0).unwrap();
                match operation {
                    Fallible::NativeIo(IoKind::AwaitHttpRead, args) if args.is_empty() =>
                        writeln!(code, "host.read().await?;").unwrap(),
                    Fallible::NativeIo(IoKind::AwaitHttpWrite, args) => {
                        let [value] = args.as_slice() else { return Err(reject()); };
                        writeln!(code, "host.write(_v{}.clone()).await?;", value.0).unwrap();
                    }
                    Fallible::Call(callee, args) if may_suspend.contains(callee) && functions[*callee].name != function.name => {
                        write!(code, "generated_{}(host", functions[*callee].name).unwrap();
                        for value in args {
                            write!(code, ", _v{}.clone()", value.0).unwrap();
                        }
                        writeln!(code, ").await?;").unwrap();
                    }
                    _ => return Err(reject()),
                }
            }
            Some(Term::Return(value)) if index + 1 == function.blocks.len() =>
                writeln!(code, "    Ok(_v{})", value.0).unwrap(),
            _ => return Err(reject()),
        }
    }
    if visited != sites.len() {
        return Err(reject());
    }
    writeln!(code, "}}").unwrap();
    Ok(())
}
