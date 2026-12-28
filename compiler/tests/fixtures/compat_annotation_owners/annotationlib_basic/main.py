from annotationlib import Format, ForwardRef, get_annotations

print(type(Format.VALUE).__name__, type(Format.VALUE).__module__, isinstance(Format.VALUE, int))
print(Format(1) is Format.VALUE, Format.VALUE == 1, {Format.VALUE: 'first', 1: 'second'})

def sample(value: Missing, known: int) -> Later:
    pass

print(get_annotations(sample, format=Format.STRING))
refs = get_annotations(sample, format=Format.FORWARDREF)
print(type(refs['value']).__name__, refs['known'] is int, refs['value'].__forward_arg__)
print(refs['value'].__owner__ is sample, refs['value'].__globals__ is sample.__globals__)
try:
    sample.__annotations__
except NameError as error:
    print(type(error).__name__, error.name)
Missing = str
Later = bytes
evaluated = get_annotations(sample)
print(evaluated['value'] is str, evaluated['known'] is int, evaluated['return'] is bytes)
print(evaluated is sample.__annotations__, get_annotations(sample) is evaluated)
print(refs['value'].evaluate() is str)

reference = ForwardRef('Known')
Known = 41
print(reference.evaluate(globals=globals()), reference.evaluate(format=Format.FORWARDREF) is reference)
print(reference.evaluate(format=Format.STRING))
reference.__globals__ = globals()
print(reference.evaluate())
Known = 42
print(reference.evaluate())
print(ForwardRef('int').evaluate() is int)
try:
    ForwardRef('Unresolved').evaluate()
except NameError as error:
    print(type(error).__name__, error.name)
