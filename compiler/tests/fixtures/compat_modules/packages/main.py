print('main', __name__, __package__)
import pkg.child
import pkg.child as alias
from pkg import child, value, other
print(pkg.__name__, pkg.__package__, pkg.child is alias, child is alias, value)
print(alias.add(4), alias.Counter(3).read(), alias.add.__module__, alias.Counter.__module__)
print(alias.printer is print, other.printer is print)
def fake(value):
    return value + 1
saved = print
print = fake
saved(other.call(3), print(3))
__name__ = 'custom.entry'
def renamed():
    return 0
class Renamed:
    pass
saved(renamed.__module__, Renamed.__module__, Renamed.__name__)
