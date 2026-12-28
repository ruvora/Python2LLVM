"""Independent CPython 3.14.8 oracle, never imported by a native application."""
import enum,json,sys
from annotationlib import Format
def observations():
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    out={}
    out['metadata']=[Format.__name__,Format.__module__,type(Format).__name__,issubclass(Format,int),isinstance(Format.VALUE,int),[c.__name__ for c in Format.__mro__]]
    out['members']=[[v.name,v.value,str(v),repr(v),format(v,'04d'),type(v).__name__] for v in [Format.VALUE,Format.VALUE_WITH_FAKE_GLOBALS,Format.FORWARDREF,Format.STRING]]
    v=Format.FORWARDREF
    out['arithmetic']=[v+2,2+v,v-2,2-v,v*2,2*v,v/2,2/v,v//2,2//v,v%2,2%v,v**2,2**v,v<<2,2<<v,v>>2,16>>v,v|4,4|v,v&2,2&v,v^1,1^v,+v,-v,~v,bool(v),int(v),float(v),hash(v)]
    out['comparison']=[v==3,3==v,v==3.0,True==Format.VALUE,v!=None,v<4,2<v,v<=3,3>=v,v>1,v>=3,v=='3']
    out['constructor']=[Format(1) is Format.VALUE,Format(1.0) is Format.VALUE,Format(True) is Format.VALUE,Format(Format.VALUE) is Format.VALUE,Format(value=4) is Format.STRING,Format['VALUE'] is Format.VALUE]
    d={Format.VALUE:'enum',1:'int',True:'bool',1.0:'float'}
    first=next(iter(d))
    out['dictionary']=[len(d),type(first).__name__,first is Format.VALUE,d[Format.VALUE],d[1],d[True],d[1.0]]
    d={1:0};d[Format.VALUE]=4
    out['first_int_key']=[len(d),type(next(iter(d))).__name__,d[1]]
    out['set_alias']=[len({Format.VALUE,1,True,1.0}),Format.VALUE in {1},1 in {Format.VALUE}]
    out['descriptor']=[type(int.__add__).__name__,type(Format.VALUE.__add__).__name__,Format.VALUE.__add__.__self__ is Format.VALUE,Format.VALUE.__add__.__objclass__ is int,Format.VALUE.__add__(9),Format.__dict__['__format__'] is int.__format__ if '__format__' in Format.__dict__ else enum.IntEnum.__dict__['__format__'] is int.__format__]
    out['members_proxy']=[type(Format.__members__).__name__,list(Format.__members__),Format.__members__['STRING'] is Format.STRING]
    Alias=enum.IntEnum('Alias',[('FIRST',1),('SAME',1),('NEXT',2)],module='test')
    out['alias']=[Alias.FIRST is Alias.SAME,Alias.SAME.name,list(Alias._member_names_),list(Alias.__members__),repr(Alias.SAME)]
    out['member_dict']=[list(Format.VALUE.__dict__),Format.VALUE.__dict__['_name_'],Format.VALUE.__dict__['_value_'],Format.VALUE.__dict__['__objclass__'] is Format,Format.VALUE.__dict__['_sort_order_']]
    out['invalid']={}
    for value in [0,5,'1',None]:
        try:Format(value)
        except Exception as error:out['invalid'][repr(value)]=[type(error).__name__,str(error)]
    return out
if __name__=='__main__':
    text=json.dumps(observations(),ensure_ascii=False,indent=2)+'\n'
    if len(sys.argv)>1:
        from pathlib import Path
        Path(sys.argv[1]).write_text(text,encoding='utf-8')
    else:print(text,end='')
