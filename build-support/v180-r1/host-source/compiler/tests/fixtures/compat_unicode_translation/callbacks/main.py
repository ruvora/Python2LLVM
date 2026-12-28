events=[]
class Mapping:
    def __init__(self,table):self.table=table
    def __getitem__(self,key):
        events.append(key)
        return self.table[key]
for text in ['aba','ababa','a한a','한ab','🚀a🚀']:
    for table in [{},{97:None},{97:'Z'},{97:'XY'},{97:''},{97:'한'}]:
        events.clear();print(text.translate(Mapping(table)),events)
class Changing:
    def __getitem__(self,key):
        events.append(key)
        if len(events)==1:return 'XY'
        return 'Z'
events.clear();print('aba'.translate(Changing()),events)
class Delete:
    def __getitem__(self,key):
        events.append(key)
        if key==97:return None
        return 'Z'
events.clear();print('한ab'.translate(Delete()),events)
class Index:
    def __getitem__(self,key):events.append(key);raise IndexError('missing')
events.clear();print('aba'.translate(Index()),events)
class Missing(LookupError):pass
class Lookup:
    def __getitem__(self,key):events.append(key);raise Missing('missing')
events.clear();print('a한a'.translate(Lookup()),events)
marker=ValueError('same exception')
class Wrong:
    def __getitem__(self,key):events.append(key);raise marker
events.clear()
try:'abc'.translate(Wrong())
except ValueError as error:print(error is marker,str(error),events)
class Attribute:
    def __getitem__(self,key):events.append(key);raise AttributeError('callback')
events.clear()
try:'abc'.translate(Attribute())
except AttributeError as error:print(str(error),events)
class NoIndex:
    def __index__(self):events.append('index');return 65
class Invalid:
    def __getitem__(self,key):return NoIndex()
events.clear()
try:'a'.translate(Invalid())
except TypeError as error:print(str(error),events)
