print(type(str.__dict__['maketrans']).__name__,type(str.maketrans).__name__,str.maketrans is ''.maketrans)
print(str.maketrans.__self__,str.maketrans.__module__,str.maketrans.__qualname__)
print(type(str.translate).__name__,str.translate is str.__dict__['translate'])
print(str.maketrans.__doc__.startswith('Return a translation table'))
print(str.translate.__doc__.startswith('Replace each character'))
for arguments in [({},),({'a':None,97:'x',True:'y'},),('a','b'),('aa','bc','a'),('🚀한','ab','한')]:
    table=str.maketrans(*arguments)
    print(table,type(table).__name__)
for text in ['', 'aba', 'a한a', '🚀a🚀']:
    for table in [{}, {97:None}, {97:98}, {97:'XY'}, {97:''}, {97:'한'}, {97:0x1f680}]:
        print(text.translate(table),str.translate(text,table))
for arguments in [(),(42,),({'aa':1},),({1.0:'x'},),('a',''),(42,'a'),('a',None),('a','b',None),('a','b','c','d')]:
    try:print(str.maketrans(*arguments))
    except (TypeError,ValueError) as error:print(type(error).__name__,str(error))
class D(dict):pass
try:str.maketrans(D(a='b'))
except TypeError as error:print(type(error).__name__,str(error))
class I(int):pass
key=I(97)
table=str.maketrans({key:'z'})
print(next(iter(table)) is key,table[97])
for table in [None,42,[],(),b'abc','abc',{97:1.5},{97:-1},{97:0x110000},{97:10**100}]:
    try:print('a'.translate(table))
    except (TypeError,ValueError) as error:print(type(error).__name__,str(error))
try:str.maketrans(x={})
except TypeError as error:print(type(error).__name__,str(error))
try:'a'.translate(table={})
except TypeError as error:print(type(error).__name__,str(error))
