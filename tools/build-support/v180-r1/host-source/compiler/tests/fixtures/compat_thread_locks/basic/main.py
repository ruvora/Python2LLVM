import _thread
import sys

print(_thread.__name__, _thread.__spec__.origin, _thread.error is RuntimeError)
print('_thread' in sys.builtin_module_names, sys.modules['_thread'] is _thread)
print(_thread.LockType.__name__, _thread.LockType.__module__, _thread.RLock.__name__, _thread.RLock.__module__)
lock = _thread.allocate_lock()
print(type(lock) is _thread.LockType, lock.locked(), lock.acquire(False), lock.locked(), lock.acquire(False))
print(lock.release(), lock.locked(), lock.acquire(timeout=0), lock.release())
print(lock.acquire_lock(False), lock.locked_lock(), lock.release_lock())
with lock as acquired:
    print('lock context', acquired, lock.locked())
print('lock end', lock.locked())
other = _thread.LockType()
print(type(other) is type(lock), other.locked())
rlock = _thread.RLock()
print(type(rlock) is _thread.RLock, rlock.locked(), rlock._is_owned(), rlock._recursion_count())
with rlock as acquired:
    print('rlock first', acquired, rlock.locked(), rlock._is_owned(), rlock._recursion_count())
    with rlock:
        print('rlock second', rlock._recursion_count(), rlock.acquire(False), rlock._recursion_count())
        rlock.release()
    print('rlock outer', rlock._recursion_count())
print('rlock end', rlock.locked(), rlock._is_owned(), rlock._recursion_count())
rlock.acquire()
rlock.acquire()
state = rlock._release_save()
print('saved', state[0], state[1] == _thread.get_ident(), rlock.locked(), rlock._recursion_count())
print('restored', rlock._acquire_restore(state), rlock._recursion_count())
rlock.release()
rlock.release()
print(type(_thread.get_ident()) is int, _thread.get_ident() > 0, _thread.get_ident() == _thread._get_main_thread_ident())
print(type(_thread.get_native_id()) is int, _thread.get_native_id() > 0)
print(type(_thread.LockType.__dict__['acquire']).__name__, lock.acquire.__self__ is lock)

