events = []

class Manager:
    def __init__(self, name):
        self.name = name
    def __enter__(self):
        events.append('enter ' + self.name)
        return self.name
    def __exit__(self, kind, value, traceback):
        events.append('exit ' + self.name)
        print('exit args', self.name, kind is None, value is None, traceback is None)
        return True

def nested():
    with Manager('outer') as outer, Manager('inner') as inner:
        yield outer + inner
    return 'finished'

generator = nested()
print(next(generator))
print(events)
try:
    next(generator)
except StopIteration as stopped:
    print(stopped.value)
print(events)

def saved_exit():
    with Manager('saved'):
        yield 'entered'
    return 7

def replacement_exit(self, kind, value, traceback):
    print('replacement must not run')

old_exit = Manager.__exit__
generator = saved_exit()
print(next(generator))
Manager.__exit__ = replacement_exit
try:
    next(generator)
except StopIteration as stopped:
    print('saved result', stopped.value)
Manager.__exit__ = old_exit

def close_inside_with():
    with Manager('close'):
        yield 'body'
    yield 'after suppressed GeneratorExit'

generator = close_inside_with()
print(next(generator))
try:
    generator.close()
except RuntimeError as error:
    print(error)
print('frame retained', generator.gi_frame is not None)
print('final close', generator.close())
