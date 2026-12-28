def factory(start):
    value = start
    def read():
        return value
    def update(amount=1):
        nonlocal value
        value += amount
        return read()
    return read, update
a, increment = factory(10)
b, other = factory(90)
print(a(), increment(), increment(amount=4), a(), b(), other())
print(a.__closure__[0] is increment.__closure__[1])
print(type(a.__closure__[0]).__name__)
a.__closure__[0].cell_contents = 500
print(increment(), a(), b())

def recursive_factory():
    def factorial(n):
        if n < 2:
            return 1
        return n * factorial(n - 1)
    return factorial
factorial = recursive_factory()
print(factorial(6), factorial.__closure__[0].cell_contents is factorial)
