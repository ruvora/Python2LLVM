import time
import math

for timestamp in (0, 1, 86400, 951782400, 1700000000, 2534023007, 1.75):
    result = time.gmtime(timestamp)
    print(result)
    print(tuple(result), result.tm_zone in ('UTC', 'GMT'), result.tm_gmtoff)
    print(type(result) is time.struct_time, isinstance(result, tuple), len(result))
    print(result[0], result[-1], result[1:4], result == tuple(result))

for n in (9, 10, 11):
    result = time.struct_time(range(n))
    print(result, result.tm_zone, result.tm_gmtoff)
    print(result.n_fields, result.n_sequence_fields, result.n_unnamed_fields)
result = time.struct_time(sequence=range(9), dict={'tm_zone': 'UTC', 'tm_gmtoff': 0})
print(result.tm_zone, result.tm_gmtoff, result.__class__ is time.struct_time)
print(time.struct_time(range(10), {'tm_gmtoff': 42}).tm_gmtoff)
print([result, result][0] == tuple(result))
print({result: 'value'}[tuple(result)])
print(result.count(0), result.index(8), result.__len__())
print(result.__getitem__(2), result.__eq__(tuple(result)))

for fn in (
    lambda: time.struct_time(),
    lambda: time.struct_time(range(8)),
    lambda: time.struct_time(range(12)),
    lambda: time.struct_time(range(9), None),
    lambda: time.struct_time(range(11), 42),
    lambda: time.struct_time(range(9), {}, 1),
    lambda: time.struct_time(range(9), x=1),
    lambda: time.struct_time(range(9), sequence=range(9)),
    lambda: time.struct_time(range(11), {'tm_zone': 'duplicate'}),
    lambda: time.struct_time(range(9), {'unknown': 0}),
    lambda: time.gmtime('x'),
    lambda: time.gmtime(math.nan),
    lambda: time.gmtime(math.inf),
    lambda: time.gmtime(10**100),
    lambda: time.gmtime(1, 2),
    lambda: time.gmtime(seconds=0),
):
    try:
        fn()
    except Exception as e:
        print(type(e).__name__, str(e))

try:
    result.tm_year = 0
except Exception as e:
    print(type(e).__name__, str(e))
try:
    del result.tm_zone
except Exception as e:
    print(type(e).__name__, str(e))
try:
    class Invalid(time.struct_time):
        pass
except Exception as e:
    print(type(e).__name__, str(e))

class I(int):
    def __index__(self):
        raise ValueError('must use integer payload')
print(time.gmtime(I(0)) == time.gmtime(0))
local = time.localtime(0)
print(len(local) == 9, 1 <= local.tm_mon <= 12, isinstance(local.tm_zone, str))
print(len(time.gmtime()) == 9, len(time.gmtime(None)) == 9)
print(time.gmtime.__self__ is time, time.localtime.__self__ is time)
