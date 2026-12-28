from pkg import shadow
print('shadow', shadow)
import pkg.child
pkg.child = 73
import pkg.child as overridden
from pkg import child as from_value
print(overridden, from_value)
