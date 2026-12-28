import pkg.child
import sys
print(pkg.__spec__.name, pkg.__spec__.parent, pkg.__spec__._initializing)
print(pkg.__spec__.has_location, pkg.__spec__.submodule_search_locations is pkg.__path__)
print(pkg.__spec__.origin == pkg.__file__, pkg.__spec__.loader is pkg.__loader__)
print(pkg.child.__spec__.name, pkg.child.__spec__.parent, pkg.child.__spec__._initializing)
print(pkg.child.__spec__.origin == pkg.child.__file__, pkg.child.__spec__.loader is pkg.child.__loader__)
print(pkg.child.__spec__.submodule_search_locations is None)
print(__spec__, __package__, sys.modules['pkg.child'] is pkg.child)
