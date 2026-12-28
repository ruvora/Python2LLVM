known = 3
__all__ = ['known', 'virtual']
def __getattr__(name):
    print('dynamic', name)
    if name == 'cached':
        import pkg
        pkg.__dict__[name] = 'cached export'
        return 'cached export'
    return 'provided:' + name
