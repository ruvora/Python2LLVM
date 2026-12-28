"""Developer-only CPython oracle for native call expansion; never an app dependency."""
import json
import sys

def observations():
    assert sys.implementation.name == 'cpython' and sys.version_info[:2] == (3, 14)
    out = {}
    log = []
    def f(*args, **kwargs):
        log.append('call')
        return [list(args), kwargs]
    f.__qualname__ = 'f'
    f.__module__ = '__main__'
    class Mapping:
        def __init__(self, keys, error=None, where='getitem'):
            self.key_list, self.error, self.where = keys, error, where
        def keys(self):
            log.append('keys')
            if self.where == 'keys' and self.error is not None:
                raise self.error
            return self.key_list
        def __getitem__(self, key):
            log.append('get:' + str(key))
            if self.where == 'replace' and key == 'a':
                self.key_list[1] = 'c'
            if self.where == 'append' and key == 'a':
                self.key_list.append('c')
            if self.where == 'remove' and key == 'a':
                self.key_list.pop()
            if self.where == 'getitem' and self.error is not None:
                raise self.error
            return str(key) + '!'
    Mapping.__name__ = Mapping.__qualname__ = 'Mapping'
    class BadKeys:
        keys = 42
    class StarIterator:
        def __init__(self): self.index = 0
        def __iter__(self): log.append('iterator.iter'); return self
        def __length_hint__(self): log.append('iterator.hint'); return 2
        def __next__(self):
            if self.index == 2:
                log.append('stop'); raise StopIteration
            log.append('next:' + str(self.index))
            self.index += 1
            return self.index
    class Star:
        def __iter__(self): log.append('star.iter'); return StarIterator()
        def __len__(self): log.append('star.len'); return 2
    def kw(): log.append('keyword'); return 9
    def observe(name, code):
        log.clear()
        try: out[name] = {'result': code(), 'trace': list(log)}
        except Exception as e:
            out[name] = {'error': [type(e).__name__, str(e)], 'trace': list(log)}
    observe('single', lambda: f(*Star(), tail=kw()))
    observe('mixed', lambda: f(0, *Star(), tail=kw()))
    observe('mapping_order', lambda: f(*Star(), **Mapping(['b', 'a']), tail=kw()))
    observe('keys_collect', lambda: f(**Mapping(Star()), tail=kw()))
    observe('nonstr_late', lambda: f(**{1: 2}, tail=kw()))
    observe('duplicate', lambda: f(**Mapping(['a', 'a']), tail=kw()))
    observe('explicit_duplicate', lambda: f(a=1, **Mapping(['a', 'b']), tail=kw()))
    observe('keys_live_replace', lambda: f(**Mapping(['a','b'], where='replace')))
    observe('keys_live_append', lambda: f(**Mapping(['a','b'], where='append')))
    observe('keys_live_remove', lambda: f(**Mapping(['a','b'], where='remove')))
    observe('primitive_mapping', lambda: f(**None))
    observe('bad_keys_attribute', lambda: f(**BadKeys()))
    observe('bad_keys_result', lambda: f(**Mapping(42)))
    for where in ['keys', 'getitem']:
        for cls, args in [(AttributeError, ('body',)), (KeyError, ('body',)),
                          (KeyError, ()), (KeyError, ('one', 'two'))]:
            name = where + '_' + cls.__name__ + '_' + str(len(args))
            observe(name, lambda cls=cls, args=args, where=where: f(**Mapping(['x'], cls(*args), where)))
    observe('single_noiter', lambda: f(*42, tail=kw()))
    observe('mixed_noiter', lambda: f(0, *42, tail=kw()))
    class BrokenIterable:
        def __iter__(self):
            log.append('broken.iter')
            raise TypeError('user iter error')
    observe('single_itererror', lambda: f(*BrokenIterable(), tail=kw()))
    observe('mixed_itererror', lambda: f(0, *BrokenIterable(), tail=kw()))
    class BlockedIterable:
        __iter__ = None
    BlockedIterable.__name__ = BlockedIterable.__qualname__ = 'BlockedIterable'
    observe('single_blockediter', lambda: f(*BlockedIterable(), tail=kw()))
    for module in [42, None, '', 'builtins']:
        f.__module__ = module
        observe('module_' + str(module), lambda: f(a=1, **{'a': 2}))
    return out

if __name__ == '__main__':
    print(json.dumps(observations(), ensure_ascii=False, indent=2))
