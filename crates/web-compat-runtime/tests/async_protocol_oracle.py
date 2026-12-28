"""CPython 3.14 oracle for immediate AsyncFor/AsyncWith protocols.

The suspension row checks only the first yielded boundary, not a scheduler.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from datetime import datetime, timezone

sys.stdout.reconfigure(encoding='utf8')
ROOT = Path(__file__).resolve().parents[2]


def describe(error, original=None):
    return dict(type_info(error), cause=type(error.__cause__).__name__ if error.__cause__ else None,
                context=type(error.__context__).__name__ if error.__context__ else None,
                suppressed=error.__suppress_context__, same=error is original)


def type_info(error):
    return {'class': type(error).__name__, 'message': str(error)}


def drive(coroutine):
    try:
        coroutine.send(None)
    except StopIteration as error:
        return error.value
    finally:
        coroutine.close()
    raise AssertionError('unexpected real suspension')


def failed(call, original=None):
    try:
        call()
    except BaseException as error:
        return describe(error, original)
    raise AssertionError('expected error')


def iterator_fixture(mode='normal'):
    log = []
    original = (StopAsyncIteration if mode == 'awaitstop' else TypeError if mode == 'next_error' else ValueError)('original')
    class AwaitIterator:
        def __iter__(self):
            raise AssertionError('must not call __iter__')
        def __next__(self):
            log.append('next')
            if mode == 'yield':
                return 99
            raise original
    class Bad:
        def __await__(self):
            log.append('__await__')
            if mode in ('awaiterror', 'awaitstop'):
                raise original
            if mode in ('next_error', 'yield'):
                return AwaitIterator()
            return 7
    class Iterator:
        count = 0
        def __aiter__(self):
            log.append('aiter')
            return self.aiter_return if hasattr(self, 'aiter_return') else self
        async def body(self):
            log.append('await anext')
            self.count += 1
            if self.count > 1:
                raise StopAsyncIteration
            return 7
        def __anext__(self):
            log.append('anext')
            if mode == 'syncstop':
                raise StopAsyncIteration
            if mode == 'syncerror':
                raise original
            if mode == 'int':
                return 7
            if mode in ('awaitbad', 'awaiterror', 'awaitstop', 'next_error', 'yield'):
                return Bad()
            return self.body()
    for cls in (Iterator, Bad, AwaitIterator):
        cls.__qualname__ = cls.__name__
    return Iterator(), log, original


async def consume(value):
    values = []
    async for item in value:
        values.append(item)
    return values


def manager_fixture(enter_mode='normal', exit_mode='normal'):
    log, state = [], {}
    class Bad:
        def __await__(self):
            log.append('__await__')
            return 7
    class Truth:
        def __bool__(self):
            log.append('truth')
            return True
    class Descriptor:
        def __init__(self, name, function):
            self.name, self.function = name, function
        def __get__(self, instance, owner):
            log.append('bind ' + self.name)
            return self.function.__get__(instance, owner)
    async def enter_body(self):
        log.append('await enter')
        return 11
    def enter(self):
        log.append('call enter')
        return 7 if enter_mode == 'int' else Bad() if enter_mode == 'bad' else enter_body(self)
    async def exit_body(self, kind, value, tb):
        log.append('await exit')
        state['active'] = sys.exception()
        return state.get('result', False)
    def exit(self, kind, value, tb):
        log.append('call exit')
        state['args'] = (kind, value, tb)
        return 7 if exit_mode == 'int' else exit_body(self, kind, value, tb)
    class Manager:
        __aenter__ = Descriptor('enter', enter)
        __aexit__ = Descriptor('exit', exit)
    for cls in (Bad, Truth, Manager):
        cls.__qualname__ = cls.__name__
    return Manager(), log, state, Truth


def oracle():
    rows = {}
    value, log, _ = iterator_fixture()
    identity = value.__aiter__() is value
    first = drive(value.__anext__())
    exhausted = False
    try:
        drive(value.__anext__())
    except StopAsyncIteration:
        exhausted = True
    rows['normal_iteration'] = dict(identity=identity, first=first == 7, exhausted=exhausted, log=list(log))
    value, _, _ = iterator_fixture()
    rows['removed_anext'] = failed(lambda: drive(remove_after_acquisition(value)))
    value, log, _ = iterator_fixture('syncstop')
    result = drive(consume(value))
    rows['sync_stop'] = dict(exhausted=result == [], log=log)
    rows['iteration_errors'] = {}
    for mode in ('int', 'awaitbad', 'awaiterror', 'awaitstop', 'syncerror', 'next_error'):
        value, log, original = iterator_fixture(mode)
        rows['iteration_errors'][mode] = failed(lambda: drive(consume(value)), original)
    rows['missing_aiter'] = failed(lambda: drive(consume(1)))
    value, _, _ = iterator_fixture()
    value.aiter_return = 1
    rows['invalid_aiter'] = failed(lambda: drive(consume(value)))
    del value.aiter_return
    type(value).__anext__ = None
    rows['none_anext'] = failed(lambda: drive(consume(value)))
    value, log, _ = iterator_fixture('yield')
    c = consume(value)
    yielded = c.send(None)
    c.close()
    rows['suspension_boundary'] = dict(first_yield_boundary=yielded == 99, next_calls=log.count('next'))

    manager, log, state, Truth = manager_fixture()
    async def saved_exit():
        async with manager as entered:
            state['entered'] = entered
            type(manager).__aexit__ = None
            state['result'] = Truth()
            log.append('body')
            return 5
    result = drive(saved_exit())
    rows['context_order_saved_exit'] = dict(entered=state['entered'] == 11, returned=result == 5,
                                           none_arguments=state['args'] == (None, None, None), log=log)
    rows['enter_errors'] = {}
    for mode in ('int', 'bad'):
        manager, log, _, _ = manager_fixture(enter_mode=mode)
        rows['enter_errors'][mode] = dict(error=failed(lambda: drive(use_manager(manager))), log=log)
    manager, _, _, _ = manager_fixture(exit_mode='int')
    rows['exit_invalid_await'] = failed(lambda: drive(use_manager(manager)))
    manager, log, state, _ = manager_fixture()
    original = ValueError('body')
    state['result'] = True
    async def suppressed():
        async with manager:
            raise original
    drive(suppressed())
    rows['context_exception'] = dict(active=state['active'] is original, traceback=original.__traceback__ is not None,
                                     cleared=sys.exception() is None, log=log)
    class Missing:
        pass
    class Sync:
        def __enter__(self):
            pass
        def __exit__(self, *args):
            pass
    rows['missing_context'] = {}
    for cls in (Missing, Sync):
        cls.__qualname__ = cls.__name__
        rows['missing_context'][cls.__name__] = failed(lambda: drive(use_manager(cls())))
    return rows


async def remove_after_acquisition(value):
    # Mutate the type after acquisition/first item, not before GET_AITER.
    async for _ in value:
        del type(value).__anext__


async def use_manager(manager):
    async with manager:
        pass


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--native-exe', type=Path, required=True)
    p.add_argument('--output', type=Path, default=ROOT/'target/web-compat/async-protocol-interim.json')
    args = p.parse_args()
    assert sys.implementation.name == 'cpython' and sys.version_info[:2] == (3, 14)
    expected = oracle()
    native = json.loads(subprocess.run([str(args.native_exe.resolve())], env=dict(os.environ, PATH=''),
                                      capture_output=True, text=True, encoding='utf8', check=True, timeout=60).stdout)
    differences = [k for k, v in expected.items() if native['observed'].get(k) != v]
    sources = sorted((ROOT/'web-compat-runtime/src').rglob('*.rs')) + [Path(__file__),
              ROOT/'web-compat-runtime/tests/async_protocol.rs', ROOT/'web-compat-runtime/examples/async_protocol_corpus.rs', ROOT/'Cargo.lock']
    result = dict(SchemaVersion=1, GeneratedAtUtc=datetime.now(timezone.utc).isoformat(), Python=sys.version,
                  NativeBinarySha256=sha(args.native_exe), NativeEmptyPath=True, ABI=native['abi_fingerprint'],
                  Passed=len(expected)-len(differences), Failed=len(differences), Differences=differences,
                  CPython=expected, Native=native['observed'],
                  SourceSha256={str(p.relative_to(ROOT)).replace('\\', '/'): sha(p) for p in sources},
                  NativeFrameworkExecutionDemonstrated=False,
                  Scope='Immediate-completion AsyncFor/AsyncWith; one first-yield boundary comparison is not scheduling success',
                  Pending=['scheduler/CPS suspension', 'async generators', 'full original FastAPI/Django native execution'])
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2)+'\n', encoding='utf8')
    print(f"Async protocols differential: {result['Passed']} passed, {result['Failed']} failed")
    if differences:
        print(json.dumps({k: dict(expected=expected[k], native=native['observed'].get(k)) for k in differences}, ensure_ascii=False, indent=2))
    raise SystemExit(bool(differences))


if __name__ == '__main__':
    main()
