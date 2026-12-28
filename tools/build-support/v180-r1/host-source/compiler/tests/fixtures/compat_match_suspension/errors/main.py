events=[]
original=ValueError('original')

def raising_subject():
    events.append('subject raises')
    raise original

def subject_error():
    try:
        match raising_subject():
            case _:
                yield 'unexpected'
    except ValueError as error:
        yield ('subject caught',error is original)
print(list(subject_error()),events)

class Comparator:
    def __eq__(self,other):
        events.append(('compare',other))
        raise original

def compare_error():
    try:
        match Comparator():
            case 1:
                yield 'unexpected'
    except ValueError as error:
        yield ('compare caught',error is original)
events.clear()
print(list(compare_error()),events)

class Record:
    __match_args__=('value',)
    @property
    def value(self):
        events.append('property')
        raise AttributeError('missing')

def missing_property():
    match Record():
        case Record(value):
            yield 'unexpected'
        case _:
            yield 'fallback'
events.clear()
print(list(missing_property()),events)

class Broken:
    __match_args__=('value',)
    @property
    def value(self): raise original

def class_error():
    try:
        match Broken():
            case Broken(value):
                yield 'unexpected'
    except ValueError as error:
        yield ('class caught',error is original)
print(list(class_error()))

def bad_guard(value):
    events.append(('guard',value))
    raise original

def guard_error():
    try:
        match 17:
            case captured if bad_guard(captured):
                yield 'unexpected'
    except ValueError as error:
        yield ('guard caught',captured,error is original)
events.clear()
print(list(guard_error()),events)

def handling():
    try:
        match 1:
            case 1:
                try:
                    yield 'body'
                except ValueError as error:
                    yield ('injected',error is original)
                finally:
                    events.append('body finally')
            case _:
                yield 'unexpected'
    finally:
        events.append('outer finally')
events.clear()
g=handling()
print(next(g),g.throw(original),list(g),events)
events.clear()
g=handling()
print(next(g),g.close(),events,g.gi_frame is None)
