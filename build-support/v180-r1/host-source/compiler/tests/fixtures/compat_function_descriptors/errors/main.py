def f(self, value=1):
    return self, value

slot = type(f).__dict__['__get__']
wrapper = f.__get__

def attempt(label, callable, arguments, keywords):
    try:
        callable(*arguments, **keywords)
        print(label, 'unexpected success')
    except TypeError as error:
        print(label, type(error).__name__, str(error))

attempt('zero', wrapper, (), {})
attempt('one-none', wrapper, (None,), {})
attempt('both-none', wrapper, (None, None), {})
attempt('three', wrapper, (None, None, None), {})
attempt('keyword', wrapper, (None,), {'owner': int})
attempt('keywords-only', wrapper, (), {'instance': None, 'owner': int})
attempt('many-keywords', wrapper, (1, 2, 3), {'extra': 4})
attempt('unbound-zero', slot, (), {})
attempt('unbound-wrong', slot, (17, None), {})
attempt('unbound-builtin', slot, (print, None), {})
attempt('unbound-none', slot, (f, None), {})
print(wrapper(None, int) is f, wrapper(None, 17) is f)
print(wrapper(17, None)(9))
