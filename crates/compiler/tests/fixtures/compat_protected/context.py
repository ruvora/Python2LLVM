saved = None
try:
    try:
        raise ValueError('first')
    except ValueError as original:
        try:
            raise TypeError('second') from None
        except TypeError as nested:
            print(nested.__cause__ is None, nested.__context__ is original, nested.__suppress_context__)
            saved = nested
            raise
except TypeError as final:
    print(final is saved, final.__context__.args)

try:
    try:
        raise ValueError('cause')
    except ValueError as original:
        raise RuntimeError('outer') from original
except RuntimeError as outer:
    print(outer.__cause__ is outer.__context__, outer.__cause__.args, outer.args)

try:
    raise
except RuntimeError as missing:
    print(str(missing))
