next_model, *more_models = [('app', 'first'), ('app', 'second')]
print(next_model, more_models)
first, *middle, last = [1, 2, 3, 4]
print(first, middle, last)
*everything, = '한🙂'
print(everything, type(everything).__name__)
(first, *inner), *outer = [[1, 2, 3], 4, 5]
print(first, inner, outer)
for first, *rest in [[1, 2], [3]]:
    print(first, rest)

events = []
class Values:
    def __init__(self):
        self.position = 0
    def __iter__(self):
        events.append('iter')
        return self
    def __length_hint__(self):
        events.append('hint')
        return 3
    def __next__(self):
        events.append('next')
        if self.position == 4:
            raise StopIteration
        self.position += 1
        return self.position

first, *middle, last = Values()
print(events, first, middle, last)
class Changing:
    def __init__(self):
        self.calls = 0
    def __iter__(self):
        self.calls += 1
        if self.calls == 1:
            return self
        return iter([8, 9])
    def __next__(self):
        return 1
first, *middle, last = Changing()
print(first, middle, last)
for source in [[], [1], 3]:
    try:
        first, *middle, last = source
    except (ValueError, TypeError) as error:
        print(error)
class Broken:
    def __iter__(self):
        raise TypeError('original iterator error')
try:
    first, *middle = Broken()
except TypeError as error:
    print(error)
