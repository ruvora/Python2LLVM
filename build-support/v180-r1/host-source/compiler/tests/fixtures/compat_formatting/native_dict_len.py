mapping = {}
size = mapping.__len__
print(type(dict.__len__).__name__, type(size).__name__, size())
mapping['key'] = 10
print(size(), dict.__len__(mapping), len(mapping))
del mapping['key']
print(size())


class DictSubclass(dict):
    def __len__(self):
        return 71


subclass = DictSubclass(a=1, b=2, c=3)
print(subclass.__len__(), dict.__len__(subclass))
