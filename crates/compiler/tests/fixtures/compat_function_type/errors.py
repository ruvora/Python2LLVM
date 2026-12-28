from types import FunctionType
def plain(a=1, *, key=2):
    return a, key
def outer():
    x = 1
    def inner():
        return x
    return inner
code = plain.__code__
closed = outer().__code__
def attempt(label, arguments, keywords):
    try:
        result = FunctionType(*arguments, **keywords)
        print(label, "ok", result.__name__, result.__qualname__, result.__closure__, result.__kwdefaults__)
    except (TypeError, ValueError) as error:
        print(label, type(error).__name__, str(error))
attempt("missing", (), {})
attempt("missing globals", (code,), {})
attempt("unknown missing", (), {"bad": None})
attempt("duplicate missing", (code,), {"code": code})
attempt("code type", (1, {}), {})
attempt("globals type", (code, []), {})
attempt("name type", (code, {}, 1), {})
attempt("defaults type", (code, {}, None, []), {})
attempt("closure type", (code, {}, None, None, []), {})
attempt("closure required", (closed, {}), {})
attempt("closure size", (closed, {}, None, None, ()), {})
attempt("closure element", (closed, {}, None, None, (1,)), {})
attempt("kwdefaults type", (code, {}, None, None, None, []), {})
attempt("unknown", (code, {}), {"defaults": ()})
attempt("duplicate", (code, {}), {"code": code})
attempt("too many", (code, {}, None, None, None, None, None), {})
attempt("keywords", (), {"code": code, "globals": {}, "name": "copy", "kwdefaults": {"key": 17}})
