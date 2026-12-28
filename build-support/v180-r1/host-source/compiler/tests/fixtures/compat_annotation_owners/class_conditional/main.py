class Plain:
    a: int
print(Plain.__annotate__.__code__.co_freevars)

class Conditional:
    a: int
    if True:
        b: str
    if False:
        c: Missing
print(Conditional.__annotate__.__code__.co_freevars)
state = Conditional.__annotate__.__closure__[1]
print(len(state.cell_contents), 0 in state.cell_contents, 1 in state.cell_contents)
print(list(Conditional.__annotate__(1)))
state.cell_contents = set()
print(list(Conditional.__annotate__(1)))
state.cell_contents = [0]
print(list(Conditional.__annotate__(1)))

class Reserved:
    dictionary: __classdict__
    conditional: __conditional_annotations__
    def read(self):
        return __classdict__, __conditional_annotations__
    def method(self, arg: __conditional_annotations__):
        return arg

annotations = Reserved.__annotations__
print(type(annotations['dictionary']) is dict, len(annotations['conditional']))
result = Reserved().read()
print(result[0] is annotations['dictionary'], result[1] is annotations['conditional'])
print(Reserved.method.__annotations__['arg'] is result[1])
