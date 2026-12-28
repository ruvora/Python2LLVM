print('b start')
from a import before
import a
seen = a.before
print('b saw', before, seen)
