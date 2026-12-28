import _thread

def report(callback):
    try:
        callback()
    except (TypeError, ValueError, OverflowError, RuntimeError) as error:
        print(type(error).__name__, str(error))

lock = _thread.allocate_lock()
rlock = _thread.RLock()
report(lambda: lock.release())
report(lambda: rlock.release())
report(lambda: rlock._release_save())
report(lambda: _thread.LockType(1))
report(lambda: _thread.LockType(x=1))
report(lambda: lock.acquire(False, 0))
report(lambda: lock.acquire(True, -2))
report(lambda: lock.acquire(timeout='bad'))
report(lambda: lock.acquire(timeout=1e30))
report(lambda: lock.acquire(timeout=_thread.TIMEOUT_MAX + 1))
report(lambda: lock.acquire(1, 0, 2))
report(lambda: lock.acquire(1, blocking=1))
report(lambda: lock.acquire(unknown=1))
report(lambda: rlock._acquire_restore(()))
report(lambda: rlock._acquire_restore(1))
try:
    class CannotSubclass(_thread.LockType):
        pass
except TypeError as error:
    print(type(error).__name__, str(error))

