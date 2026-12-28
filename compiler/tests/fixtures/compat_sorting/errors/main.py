def attempt(label, action):
    try:
        print(label, 'ok', action())
    except Exception as error:
        print(label, type(error).__name__, str(error))

attempt('arity0', lambda: sorted())
attempt('arity2', lambda: sorted([], []))
attempt('iterable-keyword', lambda: sorted(iterable=[]))
attempt('unknown', lambda: sorted([1], unknown=1))
attempt('noniterable', lambda: sorted(17, unknown=1))
attempt('noncallable-key', lambda: sorted([1], key=17))
attempt('empty-key', lambda: sorted([], key=17))

class BadReverse:
    def __bool__(self):
        raise RuntimeError('reverse failure')

class WrongReverse:
    def __bool__(self):
        return 17

attempt('reverse-failure', lambda: sorted([], reverse=BadReverse()))
attempt('reverse-return', lambda: sorted([], reverse=WrongReverse()))
