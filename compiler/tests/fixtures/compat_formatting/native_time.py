import time
import math
import sys
print(time is sys.modules['time'],'time' in sys.builtin_module_names)
print(time.time.__self__ is time,time.sleep.__self__ is time)
print(type(time.time()).__name__,type(time.time_ns()).__name__)
print(type(time.monotonic()).__name__,type(time.monotonic_ns()).__name__)
print(type(time.perf_counter()).__name__,type(time.perf_counter_ns()).__name__)
a=time.time_ns()
b=time.time()
c=time.time_ns()
print(a<=c,a/1000000000-0.01<=b<=c/1000000000+0.01)
start=time.monotonic_ns()
print(time.sleep(0.002))
print(time.monotonic_ns()-start>=2000000)
print(time.sleep(0),time.sleep(False),time.sleep(-0.0))
events=[]
class Index:
 def __index__(self):
  events.append('index')
  return 0
print(time.sleep(Index()),events)
class Integer(int):
 def __index__(self): raise ValueError('ignored index')
 def __float__(self): raise ValueError('ignored float')
print(time.sleep(Integer(0)))
class FloatOnly:
 def __float__(self):
  events.append('float')
  return 0.0
for value in [-1,math.nan,math.inf,'x',10000000000,1000000000000000000000000000000000,FloatOnly()]:
 try:
  time.sleep(value)
 except (TypeError,ValueError,OverflowError) as error:
  print(type(error).__name__,str(error))
for args in [(),(0,0)]:
 try:
  time.sleep(*args)
 except TypeError as error:
  print(str(error))
try:
 time.sleep(secs=0)
except TypeError as error:
 print(str(error))
try:
 time.time(1)
except TypeError as error:
 print(str(error))
