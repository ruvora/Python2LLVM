events = []
class Truth:
    def __bool__(self):
        events.append('bool')
        return True
class Subject:
    def __eq__(self, other):
        events.append(('equal', other))
        return Truth()
class Constants:
    first = 10
    second = 20
value = Subject()
match value:
    case Constants.first | Constants.second as selected if events.append('guard'):
        raise AssertionError('false guard')
    case Constants.second as last:
        print(selected is value, last is value, events)
events.clear()
for item in [True, 1, False, 0, None, 'x', 5]:
    match item:
        case True: result = 'true'
        case False: result = 'false'
        case None: result = 'none'
        case 'x' | 5: result = 'value'
        case captured: result = ('capture', captured)
    print(result)
def choose(value):
    match value:
        case 2 as named:
            def child():
                return named
            return child
        case _:
            try:
                return named
            except UnboundLocalError:
                return 'unset'
print(choose(2)(), choose(3))
def outer():
    target = 1
    def inner(value):
        nonlocal target
        match value:
            case target if False:
                pass
        return target
    return inner(8), target
print(outer())
for item in [1, 2, 3]:
    match item:
        case 1: continue
        case 2: print('two')
        case _: break
else:
    raise AssertionError('loop else')
class Cases:
    match 3:
        case key:
            value = key + 1
print(Cases.key, Cases.value)
class Annotated:
    match 1:
        case 0:
            skipped: str
        case __private:
            selected: int
    def captured(self):
        return self.__private
print(list(Annotated.__annotations__), Annotated.__annotations__['selected'] is int, Annotated().captured())
problem = KeyError('same')
class Broken:
    def __eq__(self, other):
        raise problem
try:
    match Broken():
        case 1: pass
except KeyError as error:
    print('same error', error is problem)
