import sys
a=''.join(['dynamic',' identifier',' é🙂'])
b=''.join(['dynamic',' identifier',' é🙂'])
c=sys.intern(a)
d=sys.intern(b)
print(c is d,c==a,d==b)
print(sys.intern(c) is c,sys.intern(d) is c)
print(sys.intern('') is sys.intern(''))
print(sys.intern('a\x00b') is sys.intern(''.join(['a','\x00b'])))
print(sys.intern.__self__ is sys,sys._getframe.__self__ is sys)
for args in [(),(1,),('a','b')]:
 try:
  sys.intern(*args)
 except TypeError as error:
  print(str(error))
try:
 sys.intern(string='a')
except TypeError as error:
 print(str(error))
