from original_iso import _IsoCalendarDate

value = _IsoCalendarDate(2026, 50, 5)
print(type(value).__name__, isinstance(value, tuple), value)
print(value.year, value.week, value.weekday, len(value))
print(tuple(value), value[0], value[-1], value[1:], value[::-1])
print(value == (2026, 50, 5), value < (2027, 1, 1))
print(value + (9,), type(value * 1).__name__, value * 1 is value)
print(value.__reduce__())
table = {value: 'original-class'}
print(table[(2026, 50, 5)], table[_IsoCalendarDate(2026, 50, 5)])
value.note = 'real-subclass-dictionary'
print(value.__dict__, value.note)
try:
    value.year = 2027
except AttributeError:
    print('year-readonly')
print('original-isocalendar-ok')
