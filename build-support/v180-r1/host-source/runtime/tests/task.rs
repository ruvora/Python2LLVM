use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use pyrustc_runtime::*;

#[test]
fn local_tasks_interleave_without_requiring_send_futures() {
    let started = Rc::new(Cell::new(0));
    let log = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&log);
    let result = run(Coroutine::new(async move {
        let first_started = Rc::clone(&started);
        let first_log = Rc::clone(&log);
        let first = spawn(Coroutine::new(async move {
            first_started.set(first_started.get() + 1);
            first_log.borrow_mut().push("first-start");
            cancellable(sleep(0.005)).await?;
            first_log.borrow_mut().push("first-end");
            Ok(20_i64)
        }))?;
        let second_started = Rc::clone(&started);
        let second_log = Rc::clone(&log);
        let second = spawn(Coroutine::new(async move {
            second_started.set(second_started.get() + 1);
            second_log.borrow_mut().push("second-start");
            cancellable(sleep(0.005)).await?;
            second_log.borrow_mut().push("second-end");
            Ok(22_i64)
        }))?;
        cancellable(yield_now()).await?;
        assert_eq!(started.get(), 2);
        let total = cancellable(first).await? + cancellable(second).await?;
        Ok(total)
    }))
    .unwrap();
    assert_eq!(result, 42);
    assert_eq!(&observed.borrow()[..2], &["first-start", "second-start"]);
}

#[test]
fn a_coroutine_has_one_awaiter_but_task_results_allow_multiple_joins() {
    let coroutine = Coroutine::new(async { Ok(10_i64) });
    let reused = coroutine.clone();
    let result = run(Coroutine::new(async move {
        assert_eq!(cancellable(coroutine).await?, 10);
        cancellable(reused).await
    }));
    assert_eq!(result.unwrap_err().kind, ErrorKind::RuntimeError);

    let result = run(Coroutine::new(async {
        let task = spawn(Coroutine::new(async { Ok(7_i64) }))?;
        let first = cancellable(task.join()).await?;
        let second = cancellable(task.join()).await?;
        assert_eq!(task.result()?, 7);
        Ok(first + second)
    }));
    assert_eq!(result.unwrap(), 14);
}

#[test]
fn cancellation_runs_async_cleanup_and_consumes_one_request() {
    let cleanup = Rc::new(Cell::new(false));
    let observed = Rc::clone(&cleanup);
    let before = Instant::now();
    let result = run(Coroutine::new(async move {
        let task = spawn(Coroutine::new(async move {
            let result = cancellable(sleep(60.0)).await;
            // This models the compiler's explicit finally path.
            cancellable(sleep(0.001)).await?;
            cleanup.set(true);
            result
        }))?;
        cancellable(yield_now()).await?;
        assert!(task.cancel());
        let error = cancellable(task.join()).await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::CancelledError);
        assert!(task.is_done());
        assert!(task.is_cancelled());
        assert!(!task.cancel());
        Ok(())
    }));
    result.unwrap();
    assert!(observed.get());
    assert!(before.elapsed() < Duration::from_secs(2));
}

#[test]
fn task_local_exception_state_survives_await_without_leaking() {
    let outside_error = PyError::new(ErrorKind::KeyError, "outside");
    let outside = enter_exception(Some(outside_error.clone()));
    run(Coroutine::new(async {
        assert!(active_exception().is_none());
        let first = spawn(Coroutine::new(async {
            let error = PyError::new(ErrorKind::ValueError, "first");
            let _handler = enter_exception(Some(error.clone()));
            cancellable(yield_now()).await?;
            assert_eq!(active_exception(), Some(error));
            Ok(())
        }))?;
        let second = spawn(Coroutine::new(async {
            assert!(active_exception().is_none());
            let error = PyError::new(ErrorKind::TypeError, "second");
            let _handler = enter_exception(Some(error.clone()));
            cancellable(yield_now()).await?;
            assert_eq!(active_exception(), Some(error));
            Ok(())
        }))?;
        cancellable(first).await?;
        cancellable(second).await?;
        assert!(active_exception().is_none());
        Ok(())
    }))
    .unwrap();
    assert_eq!(active_exception(), Some(outside_error));
    drop(outside);
    assert!(active_exception().is_none());
}

#[test]
fn cancelling_before_first_poll_does_not_enter_the_coroutine_body() {
    let entered = Rc::new(Cell::new(false));
    let observed = Rc::clone(&entered);
    run(Coroutine::new(async move {
        let task = spawn(Coroutine::new(async move {
            entered.set(true);
            Ok(())
        }))?;
        assert!(task.cancel());
        assert_eq!(
            cancellable(task).await.unwrap_err().kind,
            ErrorKind::CancelledError
        );
        Ok(())
    }))
    .unwrap();
    assert!(!observed.get());
}

#[test]
fn executor_shutdown_cancels_and_drives_pending_task_cleanup() {
    let cleaned = Rc::new(Cell::new(false));
    let observed = Rc::clone(&cleaned);
    run(Coroutine::new(async move {
        spawn(Coroutine::new(async move {
            let result = cancellable(sleep(60.0)).await;
            cancellable(yield_now()).await?;
            cleaned.set(true);
            result
        }))?;
        cancellable(yield_now()).await?;
        Ok(())
    }))
    .unwrap();
    assert!(observed.get());
}

#[test]
fn nested_executor_and_spawn_without_executor_report_language_errors() {
    let error = match spawn(Coroutine::new(async { Ok(()) })) {
        Ok(_) => panic!("spawn succeeded without an executor"),
        Err(error) => error,
    };
    assert_eq!(error.kind, ErrorKind::RuntimeError);
    run(Coroutine::new(async {
        assert_eq!(
            run(Coroutine::new(async { Ok(()) })).unwrap_err().kind,
            ErrorKind::RuntimeError
        );
        Ok(())
    }))
    .unwrap();
}

#[test]
fn sleep_validates_durations_and_zero_sleep_yields() {
    assert_eq!(
        run(sleep(f64::NAN)).unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert_eq!(
        run(sleep(f64::INFINITY)).unwrap_err().kind,
        ErrorKind::OverflowError
    );
    run(sleep(-1.0)).unwrap();
}
