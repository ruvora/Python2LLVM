class Owner:
    @property
    def missing(self):
        raise AttributeError('inside getter')
    @property
    def broken(self):
        raise ValueError('preserved')
    def __getattr__(self, name):
        print('fallback', name)
        if name == 'dynamic':
            return 7
        raise AttributeError(name)

owner = Owner()
setattr(owner, 'value', 3)
print(hasattr(owner, 'value'), getattr(owner, 'value'))
delattr(owner, 'value')
print(hasattr(owner, 'value'))
print(hasattr(owner, 'dynamic'), getattr(owner, 'dynamic'))
print(hasattr(owner, 'missing'))
try:
    hasattr(owner, 'broken')
except ValueError as error:
    print(error)
try:
    hasattr(owner, 1)
except TypeError as error:
    print(error)
try:
    delattr(owner, 1)
except TypeError as error:
    print(error)
