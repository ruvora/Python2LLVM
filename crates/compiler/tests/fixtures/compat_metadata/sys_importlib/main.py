import sys
import importlib
import pkg.child
print(sys.maxsize == 9223372036854775807, len(sys.version_info) == 5)
print(sys.version_info[0] == 3, sys.version_info[1] == 14)
print(sys.__spec__.origin, sys.__spec__.has_location)
print(sys.modules['sys'] is sys, sys.modules['importlib'] is importlib)
print(importlib.import_module('pkg.child') is pkg.child)
print(importlib.import_module('.child', 'pkg') is pkg.child)
print(importlib.import_module(name='.child', package='pkg') is pkg.child)
print(importlib.import_module.__globals__ is importlib.__dict__)
print(importlib.import_module('pkg.child').value)
