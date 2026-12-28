import sys
f=sys.flags
print(type(f).__name__,type(f).__module__,isinstance(f,tuple),len(f))
print(f.n_fields,f.n_sequence_fields,f.n_unnamed_fields)
print(type(f.dev_mode).__name__,type(f.safe_path).__name__)
print(f[0]==f.debug,f[-1]==f.int_max_str_digits,f[18:]==())
print(tuple(f)==tuple([item for item in f]))
print(repr(f).startswith('sys.flags(debug='),f.context_aware_warnings==0)
print(type(f).__match_args__[0],type(f).__match_args__[-1])
try:
 f.debug=1
except AttributeError as error:
 print(type(error).__name__,str(error))
try:
 del f.debug
except AttributeError as error:
 print(type(error).__name__,str(error))
try:
 type(f)()
except TypeError as error:
 print(type(error).__name__,str(error))
try:
 class Bad(type(f)): pass
except TypeError as error:
 print(type(error).__name__,str(error))
values={f:'flags'}
print(values[tuple(f)])
