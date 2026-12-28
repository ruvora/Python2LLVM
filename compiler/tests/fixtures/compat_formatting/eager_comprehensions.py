item = 'global'
print([item * 2 for item in [1, 2, 3] if item != 2], item)
print({item: item * 10 for item in [1, 2, 1]})
print({item % 2 for item in [1, 2, 3]} == {0, 1})
print([[inner + outer for inner in [1, 2]] for outer in [10, 20]])
print([left + right for left, right in [(1, 2), (3, 4)]])

def values(outer):
    print('inner iterable', outer)
    return [1, 2]

def keep(value):
    print('filter', value)
    return value == 2

print([outer + inner for outer in [10, 20] for inner in values(outer) if keep(inner)])

def key(value):
    print('key', value)
    return value

def value(item):
    print('value', item)
    return item * 2

print({key(item): value(item) for item in [1, 2]})

def scopes():
    item = 'saved'
    result = [item for item in [3, 4]]
    print(result, item)
    print([item for item in [5, 6]], item)
    print([other for other in []])
    try:
        print(other)
    except NameError as error:
        print(type(error).__name__, error.name)

scopes()

def globals_scope():
    global item
    print([item for item in [7, 8]], item)

globals_scope()
base = 10
class Owner:
    base = 100
    source = [1, 2]
    result = [base + item for item in source]

print(Owner.result, item)

def fail(value):
    if value == 2:
        raise ValueError('item failure')
    return value

def failure_scope():
    item = 'restored'
    try:
        result = [fail(item) for item in [1, 2, 3]]
    except ValueError as error:
        print(error, item, error.__traceback__.tb_frame.f_code.co_name)
    print(item)

failure_scope()
