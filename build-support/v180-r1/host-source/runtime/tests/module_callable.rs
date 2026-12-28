#![feature(coroutines)]

use pyrustc_runtime::*;

#[test]
fn callable_calls_restore_defining_epoch_and_reject_failed_exports() {
    let good = ModuleState::new();
    let mut factory = None;
    initialize_module(
        &good,
        || {
            factory = Some(Callable::new(|()| Ok(Callable::new(|()| Ok(7_i64)))));
            Ok(())
        },
        || Ok(()),
    )
    .unwrap();
    let bad = ModuleState::new();
    let mut good_child = None;
    let mut failed_child = None;
    let failure = initialize_module(
        &bad,
        || {
            good_child = Some(factory.as_ref().unwrap().call(())?);
            failed_child = Some(Callable::with_thread(|()| Ok(9_i64), |()| Ok(9_i64)));
            Err(PyError::new(ErrorKind::ValueError, "failed"))
        },
        || Ok(()),
    )
    .unwrap_err();
    assert_eq!(failure.kind, ErrorKind::ValueError);
    assert_eq!(good_child.unwrap().call(()).unwrap(), 7);
    let failed = failed_child.unwrap();
    assert_eq!(failed.call(()).unwrap_err().kind, ErrorKind::ImportError);
    assert_eq!(
        failed.thread_callable().err().unwrap().kind,
        ErrorKind::ImportError
    );
    initialize_module(&bad, || Ok(()), || Ok(())).unwrap();
    assert_eq!(failed.call(()).unwrap_err().kind, ErrorKind::ImportError);
}

#[test]
fn coroutine_and_generator_resume_under_their_own_module_epoch() {
    let good = ModuleState::new();
    let mut future = None;
    let mut stream = None;
    initialize_module(
        &good,
        || {
            future = Some(Coroutine::new(async { Ok(Callable::new(|()| Ok(3_i64))) }));
            stream = Some(Generator::<Callable<(), i64>, (), ()>::new(
                #[coroutine]
                move |_input: ResumeArg<()>| {
                    yield Ok(Callable::new(|()| Ok(5_i64)));
                    Ok(())
                },
            ));
            Ok(())
        },
        || Ok(()),
    )
    .unwrap();
    let bad = ModuleState::new();
    let mut from_future = None;
    let mut from_generator = None;
    initialize_module(
        &bad,
        || {
            from_future = Some(run(future.take().unwrap())?);
            from_generator = Some(stream.as_ref().unwrap().next()?);
            Err(PyError::new(ErrorKind::ValueError, "failed"))
        },
        || Ok(()),
    )
    .unwrap_err();
    assert_eq!(from_future.unwrap().call(()).unwrap(), 3);
    assert_eq!(from_generator.unwrap().call(()).unwrap(), 5);
}
