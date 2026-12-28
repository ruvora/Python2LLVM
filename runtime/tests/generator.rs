#![feature(coroutines)]

use std::cell::RefCell;
use std::rc::Rc;

use pyrustc_runtime::{
    ErrorKind, Generator, GeneratorStep, ProgramGuard, PyError, PyResult, ResumeArg,
    active_exception, enter_exception, resume_discard, resume_value,
};

#[test]
fn initial_send_is_rejected_without_starting_the_body() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let captured = Rc::clone(&seen);
    let generator = Generator::new(
        #[coroutine]
        move |_: ResumeArg<i64>| -> PyResult<()> {
            captured.borrow_mut().push(1);
            let input = yield Ok(2_i64);
            resume_discard(input)?;
            Ok(())
        },
    );
    assert_eq!(generator.send(9).unwrap_err().kind, ErrorKind::TypeError);
    assert!(seen.borrow().is_empty());
    assert_eq!(generator.next().unwrap(), 2);
    assert_eq!(*seen.borrow(), [1]);
    generator.close().unwrap();
}

#[test]
fn typed_return_is_available_to_delegation_without_string_conversion() {
    let generator = Generator::new(
        #[coroutine]
        |_: ResumeArg<String>| -> PyResult<(i64, i64)> {
            let input = yield Ok(1_i64);
            assert_eq!(resume_value(input)?.unwrap(), "answer");
            Ok((40, 2))
        },
    );
    assert_eq!(generator.next().unwrap(), 1);
    match generator
        .delegate(ResumeArg::Send("answer".to_owned()))
        .unwrap()
    {
        GeneratorStep::Complete(value) => assert_eq!(value, (40, 2)),
        GeneratorStep::Yielded(_) => panic!("expected typed completion"),
    }
    assert_eq!(generator.next().unwrap_err().kind, ErrorKind::StopIteration);
}

#[test]
fn fresh_throw_and_close_do_not_enter_the_body() {
    let seen = Rc::new(RefCell::new(0));
    let captured = Rc::clone(&seen);
    let generator = Generator::new(
        #[coroutine]
        move |_: ResumeArg<()>| -> PyResult<()> {
            *captured.borrow_mut() += 1;
            let input = yield Ok(1_i64);
            resume_discard(input)?;
            Ok(())
        },
    );
    let error = PyError::new(ErrorKind::ValueError, "fresh");
    assert_eq!(generator.throw(error.clone()).unwrap_err(), error);
    assert_eq!(*seen.borrow(), 0);
    generator.close().unwrap();
    assert_eq!(*seen.borrow(), 0);
}

#[test]
fn dropping_last_alias_injects_generator_exit() {
    let closed = Rc::new(RefCell::new(false));
    let captured = Rc::clone(&closed);
    let generator = Generator::new(
        #[coroutine]
        move |_: ResumeArg<()>| -> PyResult<()> {
            let input = yield Ok(1_i64);
            let result = resume_discard(input);
            *captured.borrow_mut() = true;
            result?;
            Ok(())
        },
    );
    let alias = generator.clone();
    generator.next().unwrap();
    drop(generator);
    assert!(!*closed.borrow());
    drop(alias);
    assert!(*closed.borrow());
}

#[test]
fn program_guard_closes_still_referenced_generators() {
    let closed = Rc::new(RefCell::new(false));
    let guard = ProgramGuard::new();
    let captured = Rc::clone(&closed);
    let generator = Generator::new(
        #[coroutine]
        move |_: ResumeArg<()>| -> PyResult<()> {
            let input = yield Ok(1_i64);
            let result = resume_discard(input);
            *captured.borrow_mut() = true;
            result?;
            Ok(())
        },
    );
    generator.next().unwrap();
    drop(guard);
    assert!(*closed.borrow());
    assert_eq!(generator.next().unwrap_err().kind, ErrorKind::StopIteration);
}

#[test]
fn generator_exception_context_is_saved_and_restored() {
    let generator = Generator::new(
        #[coroutine]
        |_: ResumeArg<()>| -> PyResult<()> {
            let error = PyError::new(ErrorKind::ValueError, "generator");
            let _handler = enter_exception(Some(error.clone()));
            let input = yield Ok(1_i64);
            resume_discard(input)?;
            assert_eq!(active_exception(), Some(error));
            Ok(())
        },
    );
    let caller = PyError::new(ErrorKind::TypeError, "caller");
    let _handler = enter_exception(Some(caller.clone()));
    assert_eq!(generator.next().unwrap(), 1);
    assert_eq!(active_exception(), Some(caller.clone()));
    assert_eq!(generator.next().unwrap_err().kind, ErrorKind::StopIteration);
    assert_eq!(active_exception(), Some(caller));
}

#[test]
fn body_stop_iteration_becomes_runtime_error_with_original_cause() {
    let generator = Generator::new(
        #[coroutine]
        |_: ResumeArg<()>| -> PyResult<()> {
            let input = yield Ok(1_i64);
            resume_discard(input)?;
            Err(PyError::new(ErrorKind::StopIteration, "body"))
        },
    );
    generator.next().unwrap();
    let error = generator.next().unwrap_err();
    assert_eq!(error.kind, ErrorKind::RuntimeError);
    assert_eq!(error.cause().unwrap().kind, ErrorKind::StopIteration);
}

#[test]
fn yielding_during_close_is_reported_and_second_close_can_finish() {
    let generator = Generator::new(
        #[coroutine]
        |_: ResumeArg<()>| -> PyResult<()> {
            let input = yield Ok(1_i64);
            if resume_discard(input).is_err() {
                let input = yield Ok(2_i64);
                resume_discard(input)?;
            }
            Ok(())
        },
    );
    generator.next().unwrap();
    assert_eq!(
        generator.close().unwrap_err().message().unwrap(),
        "generator ignored GeneratorExit"
    );
    generator.close().unwrap();
}

#[test]
fn handler_free_generator_inherits_current_resumers_active_exception() {
    let generator = Generator::new(
        #[coroutine]
        |_: ResumeArg<()>| -> PyResult<()> {
            assert_eq!(active_exception().unwrap().message().unwrap(), "first");
            let input = yield Ok(1_i64);
            resume_discard(input)?;
            assert_eq!(active_exception().unwrap().message().unwrap(), "second");
            Ok(())
        },
    );
    {
        let _handler = enter_exception(Some(PyError::new(ErrorKind::TypeError, "first")));
        generator.next().unwrap();
    }
    let _handler = enter_exception(Some(PyError::new(ErrorKind::ValueError, "second")));
    assert_eq!(generator.next().unwrap_err().kind, ErrorKind::StopIteration);
}
