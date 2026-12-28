use super::*;
use std::sync::OnceLock;

fn count_config() -> Option<i32> {
    static CONFIG: OnceLock<Option<i32>> = OnceLock::new();
    *CONFIG.get_or_init(|| {
        std::env::var("PYTHON_CPU_COUNT")
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .filter(|count| *count > 0)
    })
}

pub(crate) fn get_cpu_count_config(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::from(i64::from(count_config().unwrap_or(-1))))
}

pub(super) fn count(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let count = count_config().map(i64::from).unwrap_or_else(system_count);
    Ok(if count > 0 { Value::from(count) } else { Value::None })
}

#[cfg(windows)]
fn system_count() -> i64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetActiveProcessorCount(group_number: u16) -> u32;
    }
    // Windows uses group 0xffff for the total across all processor groups.
    i64::from(unsafe { GetActiveProcessorCount(u16::MAX) })
}

#[cfg(target_os = "linux")]
fn system_count() -> i64 {
    unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) as i64 }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn system_count() -> i64 {
    -1
}

#[cfg(target_os = "linux")]
pub(super) fn affinity(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let pid = crate::os_errors::os_index(heap, call.get("pid").unwrap(), false)?;
    let pid = libc::pid_t::try_from(pid)
        .map_err(|_| RuntimeError::OverflowError("signed integer is greater than maximum".into()))?;
    let word_bytes = size_of::<libc::c_ulong>();
    let mut words = vec![0 as libc::c_ulong; size_of::<libc::cpu_set_t>() / word_bytes];
    loop {
        // Linux writes a native unsigned long array. A larger buffer permits
        // affinity sets for systems with more than CPU_SETSIZE logical CPUs.
        let result = unsafe {
            libc::sched_getaffinity(pid, words.len() * word_bytes, words.as_mut_ptr().cast())
        };
        if result == 0 {
            break;
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINVAL) {
            return failure(heap, error, None);
        }
        words.try_reserve_exact(words.len())
            .map_err(|_| RuntimeError::Unsupported("CPU affinity mask exceeds native memory"))?;
        words.resize(words.len() * 2, 0);
    }
    let word_bits = libc::c_ulong::BITS as usize;
    let mut cpus = Vec::new();
    for (index, mut mask) in words.into_iter().enumerate() {
        while mask != 0 {
            cpus.push(Value::Int((index * word_bits + mask.trailing_zeros() as usize).into()));
            mask &= mask - 1;
        }
    }
    Ok(Value::Object(heap.set_from_values(cpus)?))
}
