from original_django_lists import Choice, Group, NonCapture

choice = Choice(['a', 'b'])
group = Group([('name', 'value')])
noncapture = NonCapture(['prefix', choice, group])
print(type(choice).__name__, type(group).__name__, type(noncapture).__name__)
print(isinstance(choice, list), isinstance(group, list), isinstance(noncapture, list))
choice.append('c')
choice[1:2] = ['x', 'y']
del choice[-1]
group += [('extra', 7)]
noncapture.note = 'actual-Django-class-dictionary'
print(choice, group, noncapture)
print(choice[0], group[-1], noncapture.note, noncapture.__dict__)
print(type(choice[:]).__name__, type(group + []).__name__, type(noncapture * 1).__name__)
print('original-Django-list-classes-ok')
