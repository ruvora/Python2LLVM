//! Versioned C interface over the existing compatibility heap. Rust does not
//! unwind across these entry points; the release archive uses panic=abort.
use pyrustc_web_compat_runtime::{Heap, RootGuard, Value};
use std::collections::BTreeMap;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, ThreadId};

type Status = u32;
const OK: Status = 0;
const BAD_ARGUMENT: Status = 1;
const WRONG_CONTEXT: Status = 2;
const STALE_HANDLE: Status = 3;
const INCORRECT_TYPE: Status = 4;
const OUT_OF_RANGE: Status = 5;
const WRONG_THREAD: Status = 6;
const BUSY: Status = 7;
const RUNTIME_ERROR: Status = 8;
const EXHAUSTED: Status = 9;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PyrHandle {
    pub context_id: u64,
    pub token: u64,
}

struct Payload {
    // Roots are dropped before their owning heap.
    roots: BTreeMap<u64, RootGuard>,
    heap: Heap,
    next: u64,
}

pub struct PyrContext {
    owner: ThreadId,
    id: u64,
    // Only the owner may dereference the payload. A wrong-owner check reads
    // just this immutable header, and the C contract excludes concurrent close.
    payload: *mut Payload,
}

static NEXT_CONTEXT: AtomicU64 = AtomicU64::new(1);

fn valid<T>(pointer: *const T) -> bool {
    !pointer.is_null() && pointer.is_aligned()
}

unsafe fn context<'a>(pointer: *mut PyrContext) -> Result<&'a PyrContext, Status> {
    if !valid(pointer) {
        return Err(BAD_ARGUMENT);
    }
    let ctx = unsafe { &*pointer };
    if ctx.owner != thread::current().id() {
        return Err(WRONG_THREAD);
    }
    Ok(ctx)
}

fn token(context: &PyrContext, handle: PyrHandle) -> Result<u64, Status> {
    if context.id != handle.context_id {
        return Err(WRONG_CONTEXT);
    }
    if handle.token == 0 {
        return Err(STALE_HANDLE);
    }
    Ok(handle.token)
}

#[unsafe(no_mangle)]
pub extern "C" fn pyr_v1_abi_version() -> u32 {
    1
}

/// # Safety
/// `out` must be valid writable space for one context pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyr_v1_open(out: *mut *mut PyrContext) -> Status {
    if !valid(out) {
        return BAD_ARGUMENT;
    }
    let Ok(id) =
        NEXT_CONTEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
    else {
        return EXHAUSTED;
    };
    let payload = Box::into_raw(Box::new(Payload {
        roots: BTreeMap::new(),
        heap: Heap::new(),
        next: 1,
    }));
    let ctx = Box::into_raw(Box::new(PyrContext {
        owner: thread::current().id(),
        id,
        payload,
    }));
    unsafe {
        out.write(ctx);
    }
    OK
}

/// # Safety
/// Pointer validity, alignment and exclusive output follow the C header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyr_v1_box_i64(
    ctx: *mut PyrContext,
    value: i64,
    out: *mut PyrHandle,
) -> Status {
    if !valid(out) {
        return BAD_ARGUMENT;
    }
    let ctx = match unsafe { context(ctx) } {
        Ok(ctx) => ctx,
        Err(error) => return error,
    };
    let payload = unsafe { &mut *ctx.payload };
    let slot = payload.next;
    let Some(next) = slot.checked_add(1) else {
        return EXHAUSTED;
    };
    let Ok(root) = payload.heap.root(Value::Int(value.into())) else {
        return RUNTIME_ERROR;
    };
    payload.roots.insert(slot, root);
    payload.next = next;
    unsafe {
        out.write(PyrHandle {
            context_id: ctx.id,
            token: slot,
        });
    }
    OK
}

/// # Safety
/// Pointer validity, alignment and exclusive output follow the C header.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyr_v1_unbox_i64(
    ctx: *mut PyrContext,
    handle: *const PyrHandle,
    out: *mut i64,
) -> Status {
    if !valid(handle) || !valid(out) {
        return BAD_ARGUMENT;
    }
    let ctx = match unsafe { context(ctx) } {
        Ok(ctx) => ctx,
        Err(error) => return error,
    };
    let id = match token(ctx, unsafe { handle.read() }) {
        Ok(id) => id,
        Err(error) => return error,
    };
    let payload = unsafe { &*ctx.payload };
    let Some(root) = payload.roots.get(&id) else {
        return STALE_HANDLE;
    };
    let value = match root.get() {
        Ok(value) => value,
        Err(_) => return RUNTIME_ERROR,
    };
    let Value::Int(value) = value else {
        return INCORRECT_TYPE;
    };
    let Ok(value) = i64::try_from(value) else {
        return OUT_OF_RANGE;
    };
    unsafe {
        out.write(value);
    }
    OK
}

/// # Safety
/// The context and token pointer remain valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyr_v1_release(ctx: *mut PyrContext, handle: *const PyrHandle) -> Status {
    if !valid(handle) {
        return BAD_ARGUMENT;
    }
    let ctx = match unsafe { context(ctx) } {
        Ok(ctx) => ctx,
        Err(error) => return error,
    };
    let id = match token(ctx, unsafe { handle.read() }) {
        Ok(id) => id,
        Err(error) => return error,
    };
    let payload = unsafe { &mut *ctx.payload };
    let Some(root) = payload.roots.get_mut(&id) else {
        return STALE_HANDLE;
    };
    if root.release().is_err() {
        return RUNTIME_ERROR;
    }
    payload.roots.remove(&id);
    OK
}

/// # Safety
/// No other calls may be in flight. The context pointer slot is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyr_v1_close(slot: *mut *mut PyrContext) -> Status {
    if !valid(slot) {
        return BAD_ARGUMENT;
    }
    let pointer = unsafe { slot.read() };
    let ctx = match unsafe { context(pointer) } {
        Ok(ctx) => ctx,
        Err(error) => return error,
    };
    if !unsafe { &*ctx.payload }.roots.is_empty() {
        return BUSY;
    }
    unsafe {
        drop(Box::from_raw(ctx.payload));
        drop(Box::from_raw(pointer));
        slot.write(ptr::null_mut());
    }
    OK
}

/// Private test fixture symbol. The header does not advertise general GC FFI.
/// # Safety
/// The context and token pointer remain valid and owned by the caller.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyr_v1_test_collect(
    ctx: *mut PyrContext,
    handle: *const PyrHandle,
) -> Status {
    if !valid(handle) {
        return BAD_ARGUMENT;
    }
    let ctx = match unsafe { context(ctx) } {
        Ok(ctx) => ctx,
        Err(error) => return error,
    };
    let id = match token(ctx, unsafe { handle.read() }) {
        Ok(id) => id,
        Err(error) => return error,
    };
    let payload = unsafe { &*ctx.payload };
    let Some(root) = payload.roots.get(&id) else {
        return STALE_HANDLE;
    };
    let Ok(value) = root.get() else {
        return RUNTIME_ERROR;
    };
    let Ok(object) = payload.heap.list(vec![value]) else {
        return RUNTIME_ERROR;
    };
    let Ok(mut temporary) = payload.heap.root(Value::Object(object)) else {
        return RUNTIME_ERROR;
    };
    if payload.heap.collect().is_err()
        || !payload
            .heap
            .list_items(object)
            .is_ok_and(|values| values.len() == 1)
        || root.get().is_err()
        || temporary.release().is_err()
        || payload.heap.collect().is_err()
        || payload.heap.validate(&Value::Object(object)).is_ok()
    {
        return RUNTIME_ERROR;
    }
    OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gc_and_owner_lifetime() {
        unsafe {
            let mut a = ptr::null_mut();
            let mut b = ptr::null_mut();
            assert_eq!(pyr_v1_open(&mut a), OK);
            assert_eq!(pyr_v1_open(&mut b), OK);
            let mut handle = PyrHandle {
                context_id: 0,
                token: 0,
            };
            assert_eq!(pyr_v1_box_i64(a, i64::MIN, &mut handle), OK);
            let mut value = 5;
            assert_eq!(pyr_v1_unbox_i64(b, &handle, &mut value), WRONG_CONTEXT);
            assert_eq!(value, 5);
            assert_eq!(pyr_v1_close(&mut a), BUSY);
            assert_eq!(pyr_v1_test_collect(a, &handle), OK);
            assert_eq!(pyr_v1_unbox_i64(a, &handle, &mut value), OK);
            assert_eq!(value, i64::MIN);
            let address = a as usize;
            assert_eq!(
                thread::spawn(move || {
                    let mut value = 7;
                    let status = pyr_v1_unbox_i64(address as *mut PyrContext, &handle, &mut value);
                    (status, value)
                })
                .join()
                .unwrap(),
                (WRONG_THREAD, 7)
            );
            assert_eq!(pyr_v1_release(a, &handle), OK);
            assert_eq!(pyr_v1_release(a, &handle), STALE_HANDLE);
            assert_eq!(pyr_v1_close(&mut a), OK);
            assert_eq!(pyr_v1_close(&mut b), OK);
            assert!(a.is_null() && b.is_null());
        }
    }

    #[test]
    fn failed_conversions_and_exhaustion_leave_output_unchanged() {
        unsafe {
            let mut ctx = ptr::null_mut();
            assert_eq!(pyr_v1_open(&mut ctx), OK);
            let payload = &mut *(*ctx).payload;
            let wide = match Value::Int(i64::MAX.into()) {
                Value::Int(n) => Value::Int(n + 1u32),
                _ => unreachable!(),
            };
            payload.roots.insert(1, payload.heap.root(wide).unwrap());
            payload
                .roots
                .insert(2, payload.heap.root(Value::None).unwrap());
            payload.next = u64::MAX;
            let mut token = PyrHandle {
                context_id: (*ctx).id,
                token: 1,
            };
            let mut value = 42;
            assert_eq!(pyr_v1_unbox_i64(ctx, &token, &mut value), OUT_OF_RANGE);
            assert_eq!(value, 42);
            assert_eq!(pyr_v1_release(ctx, &token), OK);
            token.token = 2;
            assert_eq!(pyr_v1_unbox_i64(ctx, &token, &mut value), INCORRECT_TYPE);
            assert_eq!(value, 42);
            assert_eq!(pyr_v1_box_i64(ctx, 1, &mut token), EXHAUSTED);
            assert_eq!(token.token, 2);
            assert_eq!(pyr_v1_release(ctx, &token), OK);
            assert_eq!(pyr_v1_close(&mut ctx), OK);
        }
    }

    #[cfg(unix)]
    #[test]
    fn panic_does_not_return_across_c_abi() {
        use std::os::unix::process::ExitStatusExt;

        extern "C" fn panic_at_entry() {
            panic!("intentional ABI panic probe");
        }
        if std::env::var_os("PYRUSTC_V160_TEST_ABI_PANIC").is_some() {
            panic_at_entry();
            return;
        }
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::panic_does_not_return_across_c_abi",
                "--nocapture",
            ])
            .env("PYRUSTC_V160_TEST_ABI_PANIC", "1")
            .current_dir(std::env::temp_dir())
            .output()
            .unwrap();
        assert_eq!(child.status.signal(), Some(6));
        assert!(String::from_utf8_lossy(&child.stderr).contains("intentional ABI panic probe"));
    }
}
