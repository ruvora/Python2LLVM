print(range(5),range(1,5),range(8,-3,-2))
for values in [(0,),(-3,),(1,8,2),(8,-1,-2),(8,1,2),(0,6,-1)]:
 r=range(*values)
 print(r.start,r.stop,r.step,len(r),bool(r),list(r),list(r.__reversed__()))
 print(type(r).__name__,type(iter(r)).__name__,iter(iter(r)) is not r)
r=range(-8,9,3)
for key in [0,1,-1,-5,5,1.5]:
 try:
  print('item',key,r[key])
 except (IndexError,TypeError) as error:
  print(type(error).__name__,str(error))
print(r[1:-1],r[::-1],r[::2],r[4:0:-2],range(0)[::-1])
for value in [-8,-7,1,True,1.0,'1',None]:
 print('find',value,value in r,r.count(value))
 try:
  print('index',r.index(value))
 except ValueError as error:
  print(str(error))
print(range(0)==range(2,2),range(2,3)==range(2,9,10),range(1,8,2)==range(1,9,2))
print(range(3)==[0,1,2],range(3)!=[0,1,2])
big=range(100000000000000000000,100000000000000000010,2)
print(list(big),big[-1],list(big[::-1]),list(big.__reversed__()))
huge=range(100000000000000000000)
print(bool(huge),huge[-1],99999999999999999999 in huge)
try:
 print(len(huge))
except OverflowError as error:
 print(type(error).__name__,str(error))
events=[]
class Index:
 def __init__(self,n): self.n=n
 def __index__(self):
  events.append(self.n)
  return self.n
print(list(range(Index(1),Index(8),Index(2))))
print(range(5)[Index(2)])
print(range(10)[Index(1):Index(9):Index(3)])
print(events)
class Equal:
 def __eq__(self,other):
  events.append(other)
  return True
events=[]
print(range(4).count(Equal()),range(4).index(Equal()),Equal() in range(4))
print(events)
for args in [(),(1,2,3,4),(1,2,0),(1.5,)]:
 try:
  range(*args)
 except (TypeError,ValueError) as error:
  print(type(error).__name__,str(error))
try:
 range(stop=3)
except TypeError as error:
 print(type(error).__name__,str(error))
try:
 range(3).start=2
except AttributeError as error:
 print(type(error).__name__,str(error))
try:
 class Bad(range): pass
except TypeError as error:
 print(type(error).__name__,str(error))
