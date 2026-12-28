import _contextvars as cv
import sys

print('provider', cv.__spec__.origin, '_contextvars' in sys.builtin_module_names)
value = cv.ContextVar('value', default='default')
other = cv.ContextVar('other')
print('type', type(value).__name__, type(value).__module__, value.name)
print('defaults', value.get(), value.get(None))
try:
    other.get()
except LookupError as error:
    print('missing', error.args[0] is other)
first = value.set('one')
saved = cv.copy_context()
second = value.set('two')
print('old', first.old_value is cv.Token.MISSING, second.old_value)
print('mapping', saved[value], saved.get(other), saved.get(other, 42), value in saved, other in saved, len(saved))
print('iterators', type(saved.keys()).__name__, type(saved.values()).__name__, type(saved.items()).__name__)
iterator = iter(saved)
print('iterator', iter(iterator) is iterator, next(iterator) is value)
print('values', next(saved.values()), next(saved.items())[0] is value)
def child(prefix, *, suffix):
    print('child-before', value.get(), prefix, suffix)
    value.set('child')
    return value.get()
print('run', saved.run(child, 'left', suffix='right'))
print('after', value.get(), saved[value])
copy = saved.copy()
print('equal', copy == saved, copy == {}, copy is saved)
copy.run(value.set, 'copy')
print('copy', saved[value], copy[value], copy == saved)
try:
    copy.run(value.reset, second)
except ValueError:
    print('foreign-context')
try:
    other.reset(second)
except ValueError:
    print('foreign-variable')
value.reset(first)
print('out-of-order', value.get(), value in cv.copy_context())
value.reset(second)
print('restored', value.get())
try:
    other.reset(second)
except RuntimeError:
    print('used-first')
with value.set('inside') as token:
    print('token-enter', token.var is value, token.old_value, value.get())
print('token-exit', value.get(), token.__enter__() is token)
def fail():
    value.set('failed-child')
    raise ValueError('original')
try:
    saved.run(fail)
except ValueError as error:
    print('error', str(error), value.get(), saved[value])
def reenter():
    try:
        saved.run()
    except TypeError:
        print('missing-callable-first')
    try:
        saved.run(value.get)
    except RuntimeError:
        print('already-entered')
saved.run(reenter)
async def lazy():
    return value.get()
lazy_coro = saved.run(lazy)
try:
    lazy_coro.send(None)
except StopIteration as stop:
    print('coroutine-executor', stop.value)
def generator():
    yield value.get()
lazy_gen = saved.run(generator)
print('generator-executor', next(lazy_gen))
lazy_gen.close()
print('missing-type', type(cv.Token.MISSING).__name__, type(cv.Token.MISSING).__module__, str(cv.Token.MISSING))
print('generic', cv.ContextVar[int].__origin__ is cv.ContextVar, cv.Token[int].__origin__ is cv.Token)
for obj, attr in [(value, 'name'), (token, 'var'), (token, 'old_value')]:
    try:
        setattr(obj, attr, None)
    except AttributeError:
        print('readonly', attr)
try:
    class Invalid(cv.Context):
        pass
except TypeError:
    print('closed-layout')
try:
    cv.Token()
except RuntimeError as error:
    print('token-constructor', str(error))
print('empty', bool(cv.Context()), bool(saved), cv.Context().get(value))
