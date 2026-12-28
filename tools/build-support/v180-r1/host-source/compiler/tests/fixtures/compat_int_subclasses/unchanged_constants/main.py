# The module below is an unchanged byte-for-byte CP3.14.8 re/_constants.py copy.
# The standalone import alias avoids claiming full original re-package startup.
import original_constants as c

print(c.MAGIC, len(c.OPCODES), len(c.ATCODES), len(c.CHCODES))
print(c.LITERAL, repr(c.LITERAL), int(c.LITERAL), isinstance(c.LITERAL, int))
print(c.OPCODES[16] is c.LITERAL, c.LITERAL.name, c.MAXREPEAT.name)
print(c.LITERAL + 1, c.LITERAL == 16, c.MAXREPEAT == 4294967295)
print(c.OP_IGNORE[c.LITERAL] is c.LITERAL_IGNORE)
print(c.AT_UNICODE[c.AT_BOUNDARY] is c.AT_UNI_BOUNDARY)
print(c.CH_UNICODE[c.CATEGORY_DIGIT] is c.CATEGORY_UNI_DIGIT)
print(c.CH_NEGATE[c.CATEGORY_DIGIT] is c.CATEGORY_NOT_DIGIT)
print(c.CH_NEGATE[c.CATEGORY_NOT_DIGIT] is c.CATEGORY_DIGIT)
for value in c.OPCODES[:5]:
    print(value.name, int(value), repr(value), str(value))
error = c.PatternError('broken', 'ab\ncd', 4)
print(type(error).__name__, str(error), error.msg, error.pos, error.lineno, error.colno)

print('error alias', c.error is c.PatternError)
for name, value in c.__dict__.items():
    if isinstance(value, int):
        print('constant', name, int(value), repr(value), str(value))
for name in ('OP_IGNORE', 'OP_LOCALE_IGNORE', 'OP_UNICODE_IGNORE', 'AT_MULTILINE', 'AT_LOCALE', 'AT_UNICODE', 'CH_LOCALE', 'CH_UNICODE', 'CH_NEGATE'):
    for key, value in getattr(c, name).items():
        print('lookup', name, key.name, int(key), value.name, int(value), getattr(c, key.name) is key, getattr(c, value.name) is value)

