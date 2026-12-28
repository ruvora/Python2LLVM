events=[]
def first(value):
    events.append(('first',value))
    return [10,20]
def body(left,right):
    events.append(('body',left,right))
    return left+right
pending=[(body(i,j)for j in first(i))for i in [1,2]]
print(events)
print([list(g)for g in pending],events)
print(pending[0].gi_code.co_freevars,pending[0].gi_code.co_qualname)

def renamed(old_name,new_name,groups):
    return [tuple(new_name if n==old_name else n for n in together)for together in groups]
print(renamed('old','new',[('old','keep'),('keep','old')]))
print(renamed.__code__.co_cellvars)

def escaped():
    amount=17
    output=[(lambda:amount+i)for i in [1,2]]
    def update(value):
        nonlocal amount
        amount=value
    return output,update
functions,update=escaped()
print([f()for f in functions])
update(100)
print([f()for f in functions])

nested=[((i+j+k for j in [10,20]for k in [100,200]))for i in [1,2]]
print([list(g)for g in nested])
print([list((lambda: (i+j for j in [3,4]))())for i in [1,2]])
print([list(g)for g in [(lambda i=i:(i+j for j in [3,4]))()for i in [1,2]]])
