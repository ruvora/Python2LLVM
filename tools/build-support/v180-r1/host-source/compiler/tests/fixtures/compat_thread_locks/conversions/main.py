import _thread

events = []
class Blocking:
    def __bool__(self):
        events.append('bool')
        return False
class Timeout:
    def __index__(self):
        events.append('index')
        return -1
class FloatOnly:
    def __float__(self):
        events.append('float')
        return 0.0
class BadBlocking:
    def __bool__(self):
        events.append('bool-error')
        raise sentinel
sentinel = ValueError('same exception')
lock = _thread.allocate_lock()
print(lock.acquire(Blocking(), Timeout()), events)
lock.release()
events.clear()
try:
    lock.acquire(timeout=FloatOnly())
except TypeError as error:
    print(type(error).__name__, str(error), events, lock.locked())
try:
    lock.acquire(BadBlocking(), Timeout())
except ValueError as error:
    print(error is sentinel, events, lock.locked())
events.clear()
try:
    with lock:
        print('inside exceptional context', lock.locked())
        raise sentinel
except ValueError as error:
    print(error is sentinel, lock.locked())
try:
    with _thread.RLock() as acquired:
        print('inside rlock exceptional context', acquired)
        raise sentinel
except ValueError as error:
    print(error is sentinel)

