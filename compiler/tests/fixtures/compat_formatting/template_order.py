class Value:
    def __repr__(self):
        print('repr-called')
        return 'value-repr'
    def __str__(self):
        print('str-called')
        return 'value-str'
    def __format__(self, spec):
        print('format-called', spec)
        return 'value-format'

def take(value):
    print('take')
    return value

def specification():
    print('specification')
    return '.2f'

value = Value()
template = t'{take(value)!r:{specification()}}'
print('constructed')
print(template.interpolations[0].expression, template.interpolations[0].conversion, template.interpolations[0].format_spec)
print(template.values[0] is value, template.interpolations[0].value is value)
print('render', repr(template))
