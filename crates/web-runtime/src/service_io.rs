//! Owned external operations on the HTTP host's existing Tokio reactor.
use crate::RequestLife;
use std::{future::{Future, poll_fn}, io, net::SocketAddrV4, pin::Pin, time::Duration};
use tokio::{io::AsyncWrite, net::TcpStream, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationError {
    Cancelled,
    Timeout,
    Io,
    Limit,
    Memory,
}

/// The future owns its resources. On cancellation or timeout it is dropped
/// before the executor can consume the outcome or resume a Native frame.
/// Operations with independently running work must join that work first.
pub async fn run_owned<T>(
    life: &RequestLife,
    budget: Duration,
    operation: impl Future<Output = Result<T, OperationError>>,
) -> Result<T, OperationError> {
    if life.is_disconnected() { return Err(OperationError::Cancelled); }
    if budget.is_zero() { return Err(OperationError::Timeout); }
    let deadline = Instant::now().checked_add(budget).ok_or(OperationError::Limit)?;
    tokio::select! {
        biased;
        _ = life.disconnected() => Err(OperationError::Cancelled),
        _ = tokio::time::sleep_until(deadline) => Err(OperationError::Timeout),
        outcome = operation => {
            if life.is_disconnected() { Err(OperationError::Cancelled) } else { outcome }
        },
    }
}

pub async fn timer(
    life: &RequestLife, delay: Duration, budget: Duration,
) -> Result<(), OperationError> {
    if delay == budget && !delay.is_zero() {
        // Equal deadlines complete the timer. A disconnect still wins.
        return tokio::select! {
            biased;
            _ = life.disconnected() => Err(OperationError::Cancelled),
            _ = tokio::time::sleep(delay) => Ok(()),
        };
    }
    run_owned(life, budget, async move {
        if delay.is_zero() {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(delay).await;
        }
        Ok(())
    }).await
}

/// Write the full request, half-close, and read the response through EOF.
/// Readiness can be spurious and either direction can make partial progress.
pub async fn tcp_exchange(
    life: &RequestLife,
    budget: Duration,
    address: SocketAddrV4,
    input: Vec<u8>,
    max_reply: usize,
) -> Result<Vec<u8>, OperationError> {
    run_owned(life, budget, async move {
        let mut socket = TcpStream::connect(address).await.map_err(|_| OperationError::Io)?;
        let mut remaining = input.as_slice();
        while !remaining.is_empty() {
            socket.writable().await.map_err(|_| OperationError::Io)?;
            match socket.try_write(&remaining[..remaining.len().min(8192)]) {
                Ok(0) => return Err(OperationError::Io),
                Ok(used) => remaining = &remaining[used..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Err(_) => return Err(OperationError::Io),
            }
        }
        poll_fn(|context| Pin::new(&mut socket).poll_shutdown(context)).await.map_err(|_| OperationError::Io)?;
        let mut reply = Vec::new();
        let mut chunk = [0; 8192];
        loop {
            socket.readable().await.map_err(|_| OperationError::Io)?;
            match socket.try_read(&mut chunk) {
                Ok(0) => return Ok(reply),
                Ok(count) => {
                    if count > max_reply - reply.len() {
                        return Err(OperationError::Limit);
                    }
                    reply.try_reserve(count).map_err(|_| OperationError::Memory)?;
                    reply.extend_from_slice(&chunk[..count]);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Err(_) => return Err(OperationError::Io),
            }
        }
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::ConnectionLife;
    use std::cell::Cell;

    struct Buffer<'a>(&'a Cell<bool>);

    impl Drop for Buffer<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn disconnect_wins_over_a_simultaneously_ready_operation() {
        let connection = ConnectionLife::new();
        let life = RequestLife::new(connection.clone());
        let released = Cell::new(false);
        let input = Buffer(&released);
        let result = run_owned(&life, Duration::from_secs(1), async move {
            drop(input);
            connection.close();
            Ok(42)
        }).await;
        assert_eq!(result, Err(OperationError::Cancelled));
        assert!(released.get());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn timers_make_independent_progress() {
        let life = RequestLife::new(ConnectionLife::new());
        let long = timer(&life, Duration::from_millis(100), Duration::from_secs(1));
        tokio::pin!(long);
        tokio::select! {
            biased;
            result = timer(&life, Duration::from_millis(1), Duration::from_secs(1)) => assert_eq!(result, Ok(())),
            _ = &mut long => panic!("the longer timer completed first"),
        }
        assert_eq!(long.await, Ok(()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cancellation_drops_pending_io_before_returning() {
        let connection = ConnectionLife::new();
        let life = RequestLife::new(connection.clone());
        let released = Cell::new(false);
        let input = Buffer(&released);
        let (result, ()) = tokio::join!(
            run_owned(&life, Duration::from_secs(1), async move {
                std::future::pending::<()>().await;
                drop(input);
                Ok(42)
            }),
            async {
                tokio::task::yield_now().await;
                connection.close();
            },
        );
        assert_eq!(result, Err(OperationError::Cancelled));
        assert!(released.get());
    }
}
