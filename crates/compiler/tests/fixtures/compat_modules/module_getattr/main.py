import pkg
from pkg import virtual
print(virtual, pkg.virtual)
from pkg import *
print(known, virtual)
from pkg import cached
print(cached, pkg.cached)
