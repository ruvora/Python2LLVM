events = []

class Stream:
    def __init__(self, mode=0):
        self.values = [3, 1, 2]
        self.index = 0
        self.mode = mode
    def __iter__(self):
        events.append('iter')
        return self
    def __len__(self):
        events.append('len')
        if self.mode == 1:
            raise TypeError('len unavailable')
        if self.mode == 2:
            raise ValueError('len failure')
        if self.mode == 3:
            return -1
        return len(self.values)
    def __length_hint__(self):
        events.append('hint')
        return 5
    def __next__(self):
        events.append('next:' + str(self.index))
        if self.mode == 4 and self.index == 1:
            raise RuntimeError('next failure')
        if self.index == len(self.values):
            raise StopIteration('done')
        value = self.values[self.index]
        self.index += 1
        return value

class Reverse:
    def __bool__(self):
        events.append('reverse')
        return True

def key(value):
    events.append('key:' + str(value))
    return -value

def bad_key(value):
    events.append('key:' + str(value))
    if value == 1:
        raise ValueError('key failure')
    return value

for mode in [0, 1, 2, 3, 4]:
    events = []
    stream = Stream(mode)
    try:
        print('result', mode, sorted(stream, key=key, reverse=Reverse()))
    except Exception as error:
        print('error', mode, type(error).__name__, str(error))
    print('events', events, stream.index)

events = []
try:
    sorted(Stream(), reverse=Reverse(), unavailable=1)
except Exception as error:
    print('keyword', type(error).__name__, str(error), events)

events = []
try:
    sorted(Stream(), key=bad_key, reverse=Reverse())
except Exception as error:
    print('key-failure', type(error).__name__, str(error), events)

class ActualList(list):
    def __iter__(self):
        events.append('subtype.iter')
        return super().__iter__()
    def __len__(self):
        events.append('subtype.len')
        return super().__len__()

events = []
source = ActualList([3, 1, 2])
answer = sorted(source, key=key)
print('subtype', answer, type(answer) is list, source, events)
