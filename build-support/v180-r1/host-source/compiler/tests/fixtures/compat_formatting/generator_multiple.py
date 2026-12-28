events = []
class Source:
    def __init__(self):
        self.position = 0
    def __iter__(self):
        events.append('outer iter')
        return self
    def __next__(self):
        events.append('outer next')
        self.position += 1
        if self.position == 3:
            raise StopIteration
        return self.position
def inside(value):
    events.append('inner ' + str(value))
    return [1, 2, 3]

g = ((left, right) for left in Source() if left for right in inside(left) if right > left)
print(events)
print(g.gi_code.co_argcount, g.gi_code.co_posonlyargcount, g.gi_code.co_varnames)
frame = g.gi_frame
print(next(g), g.gi_frame is frame, frame.f_code is g.gi_code)
frame.f_locals['.0'] = iter([9])
print(list(g), events)
h = ((left, right) for left in Source() for right in inside(left) if right > left)
h.gi_frame.f_locals['.0'] = iter([3])
print(list(h), events)
functions = list((lambda: (left, right)) for left in [1, 2] for right in [3, 4])
print([function() for function in functions])
print(list((a, b, c) for (a, *b) in [(1, 2, 3)] for c in [4, 5]))
nested = ((j for j in [1, 2] for k in [3]) for left in [1, 2] for right in [1])
print([list(child) for child in nested])
