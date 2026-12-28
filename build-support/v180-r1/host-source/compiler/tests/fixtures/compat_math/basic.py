import math
print('constants', math.pi, math.e, math.tau, math.inf, math.isnan(math.nan))
print('native module', math.floor.__module__, math.floor.__name__, type(math.modf).__name__)

# These are the exact modf operations used by the locked original _pydatetime.
for days in [1.25, -1.25, 0.0, -0.0, 2.0000001]:
    dayfrac, whole_days = math.modf(days)
    fraction, seconds = math.modf(dayfrac * (24.0 * 3600.0))
    print('date split', whole_days, seconds, format(fraction, '.12g'))
for number in [0.0, -0.0, 5e-324, -5e-324, 1.5, -8.0]:
    mantissa, exponent = math.frexp(number)
    print('frexp roundtrip', mantissa, exponent, math.ldexp(mantissa, exponent), math.copysign(1.0, number))
print('big integers', math.floor(10**1000) == 10**1000, math.ceil(-(10**1000)) == -(10**1000), math.trunc(10**1000) == 10**1000)
print('big logs', math.log2(1 << 10000), format(math.log10(10**1000), '.12g'), format(math.log(10**1000), '.12g'))
print('ldexp', math.ldexp(1.0, -1074), math.ldexp(-1.0, -1075), math.ldexp(.5, 1024), math.ldexp(-0.0, 10**1000))
for name, number in [('fabs', -1.5), ('sqrt', 2.0), ('cbrt', -8.0), ('exp', 1.0), ('exp2', 3.0), ('expm1', .001), ('log1p', .001), ('sin', 1.7976931348623157e308), ('cos', 1.7976931348623157e308), ('tan', .25), ('asin', .25), ('acos', .25), ('atan', .25), ('sinh', .25), ('cosh', .25), ('tanh', .25), ('asinh', .25), ('acosh', 2.0), ('atanh', .25), ('degrees', math.pi), ('radians', 180.0)]:
    print(name, format(getattr(math, name)(number), '.12g'))
print('binary', math.fmod(-5.5, 2), math.copysign(1, -0.0), math.atan2(0.0, -0.0), math.pow(2, 3), math.log(8, 2), math.hypot(3, 4, 12))
print('nonfinite', math.modf(-math.inf), math.frexp(math.inf), math.isfinite(math.inf), math.isinf(-math.inf), math.isnan(math.nan), math.hypot(math.nan, math.inf))

events = []
class Numeric:
    def __init__(self, name, value):
        self.name = name
        self.value = value
    def __float__(self):
        events.append(self.name)
        return self.value
    def __index__(self):
        events.append('index unused')
        return 7
print('conversion', math.fmod(Numeric('left', 5.5), Numeric('right', 2.0)), events)
class Indexed:
    def __index__(self):
        return 9
print('index fallback', math.sqrt(Indexed()))
payload = ['same object']
class Rounded:
    def __floor__(self):
        return payload
    def __ceil__(self):
        return None
    def __trunc__(self):
        return self
rounded = Rounded()
print('round protocols', math.floor(rounded) is payload, math.ceil(rounded), math.trunc(rounded) is rounded)

for name, action in [('sqrt', lambda: math.sqrt(-1.0)), ('exp', lambda: math.exp(1000)), ('floor nan', lambda: math.floor(math.nan)), ('ceil inf', lambda: math.ceil(math.inf)), ('trunc missing', lambda: math.trunc(Numeric('unused', 1.5))), ('large float', lambda: math.isfinite(10**1000)), ('log int', lambda: math.log(-10)), ('log float', lambda: math.log(-1.0)), ('log base', lambda: math.log(2.0, 1.0)), ('fmod zero', lambda: math.fmod(1.0, 0.0)), ('ldexp index', lambda: math.ldexp(1.0, Indexed())), ('pow domain', lambda: math.pow(-2.0, .5)), ('arity', lambda: math.sqrt()), ('keyword', lambda: math.sqrt(x=1))]:
    try:
        action()
    except Exception as error:
        print('error', name, type(error).__name__, str(error))
error = ValueError('original callback')
class Failing:
    def __float__(self):
        raise error
try:
    math.sqrt(Failing())
except ValueError as caught:
    print('exception identity', caught is error)

from annotationlib import Format
def enum_float(self):
    return 16.0
def enum_rounded(self):
    return payload
Format.__float__ = enum_float
Format.__floor__ = enum_rounded
Format.__ceil__ = enum_rounded
Format.__trunc__ = enum_rounded
print('integer subtype', math.sqrt(Format.VALUE), math.floor(Format.VALUE) is payload, math.ceil(Format.VALUE) is payload, math.trunc(Format.VALUE) is payload, math.log2(Format.VALUE), math.ldexp(1.0, Format.VALUE))
