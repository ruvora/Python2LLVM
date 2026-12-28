from abc import ABC, ABCMeta, abstractmethod
class Empty(ABC):
    __slots__ = ()
e = Empty()
try:
    print(e.__dict__)
except AttributeError:
    print('empty no dict')
try:
    e.x = 1
except AttributeError:
    print('empty no new attributes')
class StillEmpty(Empty):
    __slots__ = ()
try:
    StillEmpty().x = 1
except AttributeError:
    print('inherited empty')
class Normal(Empty):
    pass
n = Normal()
n.x = 12
print('normal', n.x, n.__dict__)
class Abstract(ABC):
    __slots__ = ()
    @abstractmethod
    def value(self):
        pass
try:
    Abstract()
except TypeError:
    print('abstract enforced')
class Concrete(Abstract):
    __slots__ = ()
    def value(self):
        return 17
print('original abc', Concrete().value(), isinstance(Empty, ABCMeta))
Empty.__slots__ = ('later',)
try:
    e.later = 1
except AttributeError:
    print('layout immutable')
