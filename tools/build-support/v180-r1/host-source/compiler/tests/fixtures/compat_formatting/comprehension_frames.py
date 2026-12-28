import sys

item = 'global'
outer = 'module value'

def inspect(label):
    frame = sys._getframe(1)
    local = frame.f_locals
    print(label, frame.f_code.co_name, type(local).__name__, local['item'])
    print('outer visible', 'outer' in local, 'inspect' in local, local is frame.f_globals)
    return local

proxies = [inspect('module') for item in [1]]
print(item, proxies[0] is sys._getframe().f_locals, 'item' in proxies[0], 'outer' in proxies[0])

def previous_proxy():
    print('previous proxy during another comprehension', proxies[0]['item'])
    return 0

again = [previous_proxy() for item in [8]]
print('previous proxy restored', 'item' in proxies[0])

def fn():
    outer = 7
    item = 'saved'
    proxies = [inspect('function') for item in [2]]
    print('restored', item, proxies[0]['item'], proxies[0]['outer'])
    print(fn.__code__.co_varnames, fn.__code__.co_cellvars)
    return proxies[0]

saved = fn()
print(saved['item'])

class Owner:
    item = 'class'
    outer = 8
    proxies = [inspect('class') for item in [3]]
    print(item, 'item' in proxies[0], 'outer' in proxies[0])

def bare():
    result = [item for item in [1]]
    print(bare.__code__.co_varnames, bare.__code__.co_cellvars)

bare()
