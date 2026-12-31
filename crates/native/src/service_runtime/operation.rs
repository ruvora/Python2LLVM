//! Decode a publication from a parked Native frame into independently owned work.
use crate::hir::{Fault, ServiceOperation};
use crate::mir::service::handoff::{NativeBody, OperationInput, OperationSlot};
use pyrustc_web_runtime::{RequestLife, service_io};
use std::{net::{Ipv4Addr, SocketAddrV4}, ptr, slice, str, time::Duration};

pub(super) enum Operation {
    Timer { delay: Duration, budget: Duration },
    Tcp { address: SocketAddrV4, input: Vec<u8>, max_reply: usize, budget: Duration },
}

fn duration(bits: u64, nonpositive_yields: bool) -> Result<Duration, Fault> {
    let seconds = f64::from_bits(bits);
    if !seconds.is_finite() || seconds > ServiceOperation::MAX_SECONDS
        || (!nonpositive_yields && seconds < 0.0)
    {
        return Err(Fault::Value);
    }
    Ok(Duration::from_secs_f64(seconds.max(0.0)))
}

/// Only called while the producing frame is parked and its argument owners
/// are live. No borrowed pointer leaves this call.
unsafe fn view(input: &OperationInput, limit: usize) -> Result<&[u8], Fault> {
    if input.length > limit { return Err(Fault::Value); }
    if input.length == 0 { return Ok(&[]); }
    if input.data.is_null() { return Err(Fault::Value); }
    Ok(unsafe { slice::from_raw_parts(input.data, input.length) })
}

impl Operation {
    pub(super) unsafe fn decode(slot: &OperationSlot) -> Result<Self, Fault> {
        let [first, second, third] = slot.scalars;
        match slot.kind {
            value if value == ServiceOperation::Timer as u32 => Ok(Self::Timer {
                delay: duration(first, true)?, budget: duration(second, false)?,
            }),
            value if value == ServiceOperation::TcpExchange as u32 => {
                let [host, payload] = &slot.inputs;
                let host = str::from_utf8(unsafe { view(host, 15)? }).map_err(|_| Fault::Value)?;
                let address = host.parse::<Ipv4Addr>().map_err(|_| Fault::Value)?;
                let port = u16::try_from(first).ok().filter(|port| *port != 0).ok_or(Fault::Value)?;
                let maximum = ServiceOperation::MAX_BYTES;
                let max_reply = usize::try_from(second).ok().filter(|n| *n <= maximum).ok_or(Fault::Value)?;
                let budget = duration(third, false)?;
                let bytes = unsafe { view(payload, maximum)? };
                let mut input = Vec::new();
                input.try_reserve_exact(bytes.len()).map_err(|_| Fault::Memory)?;
                input.extend_from_slice(bytes);
                Ok(Self::Tcp { address: SocketAddrV4::new(address, port), input, max_reply, budget })
            }
            _ => Err(Fault::Value),
        }
    }

    pub(super) async fn run(self, life: &RequestLife) -> Result<Option<Vec<u8>>, Fault> {
        match self {
            Self::Timer { delay, budget } => service_io::timer(life, delay, budget).await.map(|()| None),
            Self::Tcp { address, input, max_reply, budget } => {
                service_io::tcp_exchange(life, budget, address, input, max_reply).await.map(Some)
            }
        }.map_err(|error| match error {
            service_io::OperationError::Cancelled => Fault::ServiceCancelled,
            service_io::OperationError::Timeout => Fault::ServiceTimeout,
            service_io::OperationError::Io => Fault::Io,
            service_io::OperationError::Limit => Fault::Value,
            service_io::OperationError::Memory => Fault::Memory,
        })
    }
}

pub(super) fn body(bytes: Vec<u8>) -> Result<NativeBody, Fault> {
    if bytes.is_empty() { return Ok(NativeBody::default()); }
    // VerifiedMir's existing owned bytes representation releases with free.
    let length = bytes.len();
    let owner = unsafe { libc::malloc(length) };
    if owner.is_null() { return Err(Fault::Memory); }
    let data = owner.cast::<u8>();
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), data, length) };
    Ok(NativeBody { data, length, owner })
}
