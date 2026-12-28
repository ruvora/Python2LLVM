value = 17
name = '한'
template = t'hello {name!r:>7} / {value + 1=}'
print(type(template).__module__, type(template).__name__)
print(template.strings, template.values)
for interpolation in template.interpolations:
    print(interpolation.expression, interpolation.conversion, interpolation.format_spec)
print(t''.strings, t''.interpolations, t''.values)
print((t'a' + t'b').strings)
print(type(t'{t"{1}"}'.values[0]).__name__)
print(type(t'') is type(t'{1}'))

def outer():
    captured = 5
    return lambda: t'capture {captured}'

print(outer()().values)

text = t'''{ (value # removed only outside string tokens
 + 1) !r }'''
print(repr(text.interpolations[0].expression))
