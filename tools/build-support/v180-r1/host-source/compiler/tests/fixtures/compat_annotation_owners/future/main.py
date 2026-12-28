"""Future strings use parsed syntax and never evaluate annotation names."""
from __future__ import annotations
import __future__
import regular
import future_child

print(annotations is __future__.annotations)
print(annotations.compiler_flag, annotations.getOptionalRelease(), annotations.getMandatoryRelease())
print(type(annotations).__name__, repr(annotations))
print('__annotations__' in __import__('__main__').__dict__, '__annotate__' in __import__('__main__').__dict__)
missing: Undefined
if False:
    skipped: AlsoUndefined
print(__annotations__, len(__conditional_annotations__))

def outer():
    local = 17
    def f(x: list[Missing | int], /, *items: 'Quoted', enabled: tuple[str, ...] = True, **options: local) -> None:
        return x
    return f

f = outer()
print(f.__annotations__)
print(f.__annotate__.__code__.co_freevars, f.__annotate__.__closure__, f.__code__.co_flags & annotations.compiler_flag)
print(f.__annotate__(2) == f.__annotations__)
try:
    f.__annotate__(4)
except NotImplementedError:
    print('direct string rejected')

class C:
    print('class setup', len(__annotations__) == 0)
    __private: list[Unknown]
    if False:
        skipped: Nope
    def method(self, x: __private) -> 'C':
        return x

print(C.__annotations__, C.__annotate__)
print(C.method.__annotations__, C.method.__annotate__.__closure__)
print(regular.f.__annotations__['x'] is int, regular.f.__code__.co_flags & annotations.compiler_flag)
print(future_child.f.__annotations__)
print(future_child.precision.__annotations__)
