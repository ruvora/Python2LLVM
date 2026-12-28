import builtins
import other
print(__builtins__ is builtins, other.namespace is builtins.__dict__, builtins.print is print, type(1) is builtins.int)
builtins.flag = 7
print(flag, other.read(), builtins.__dict__['flag'])
builtins.__dict__['second'] = 8
print(builtins.second, second)
