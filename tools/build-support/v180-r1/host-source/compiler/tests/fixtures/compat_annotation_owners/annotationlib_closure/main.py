from annotationlib import Format, get_annotations, call_annotate_function

def build():
    class Present:
        pass
    def sample(value: Present, later: Later):
        pass
    def change(value):
        nonlocal Later
        Later = value
    return sample, change, Present
    Later = None

sample, change, Present = build()
print(get_annotations(sample, format=Format.STRING))
annotations = get_annotations(sample, format=Format.FORWARDREF)
ref = annotations['later']
print(annotations['value'] is Present, type(ref).__name__, ref.__forward_arg__)
print(ref.evaluate(format=Format.FORWARDREF) is ref)
change(int)
print(ref.evaluate() is int)
change(str)
print(ref.evaluate() is str, get_annotations(sample)['later'] is str)

class Owner:
    present = int
    value: present
    absent: Unknown

print(get_annotations(Owner, format=Format.STRING))
annotations = get_annotations(Owner, format=Format.FORWARDREF)
print(annotations['value'] is int, type(annotations['absent']).__name__)
print(annotations['absent'].__owner__ is Owner)

def annotate(format, expected=Format.VALUE_WITH_FAKE_GLOBALS):
    if format is expected:
        return {'value': Unknown}
    if format == 4 or format == 3:
        raise NotImplementedError
    return {'wrong_format_identity': False}

print(call_annotate_function(annotate, Format.STRING))
annotations = call_annotate_function(annotate, Format.FORWARDREF)
print(type(annotations['value']).__name__, annotations['value'].__forward_arg__)
