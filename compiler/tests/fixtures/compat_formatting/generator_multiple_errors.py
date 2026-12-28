class Broken:
    def __iter__(self):
        raise ValueError('inner acquisition')
g = (
    left + right
    for left in [1]
    for right in Broken()
)
try:
    next(g)
except ValueError as error:
    print(error, g.gi_frame is None)
    traceback = error.__traceback__
    while traceback is not None:
        print(traceback.tb_frame.f_code.co_name, traceback.tb_lineno)
        traceback = traceback.tb_next

empty = iter([])
g = (next(empty) for left in [1] for right in [1])
caller = KeyError('caller')
try:
    raise caller
except KeyError:
    try:
        next(g)
    except RuntimeError as error:
        print(error, error.__context__ is error.__cause__, error.__cause__.__context__ is caller)
