"""Generate independent CPython 3.14 binary64/integer round reference data."""
import hashlib
import json
from pathlib import Path
import random
import struct
import sys

def encode(value):
    if type(value) is bool:return {'bool':value}
    if type(value) is int:return {'int':str(value)}
    if type(value) is float:return {'float':struct.pack('>d',value).hex()}
    if type(value) is str:return {'str':value}
    return {'none':True}

def main():
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    rng=random.Random(3148007)
    numbers=[0.,-0.,.5,-.5,1.5,2.5,-2.5,2.675,1.005,1.7976931348623157e308,
             2.2250738585072014e-308,5e-324,float('inf'),-float('inf'),float('nan')]
    numbers += [struct.unpack('>d',rng.randbytes(8))[0]for _ in range(180)]
    numbers += [0,True,False,1,-1,15,25,-15,-25,10**1000+15,-(10**1000+15)]
    numbers += [rng.randrange(-(10**80),10**80)for _ in range(60)]
    digits=[None,-10**1000,-324,-309,-308,-307,-100,-24,-3,-2,-1,0,1,2,3,22,23,100,307,308,323,324,10**1000,'bad',1.5]
    cases=[]
    for number in numbers:
        for digit in digits:
            # CPython integer rounding constructs the decimal scale for very
            # negative ndigits. Keep this independent oracle bounded; floats
            # still exercise its clipped thousand-digit ndigits values.
            if type(number) in (int,bool) and digit == -10**1000:continue
            row={'number':encode(number),'ndigits':encode(digit)}
            try:row['output']=encode(round(number,digit))
            except Exception as error:row.update(error=type(error).__name__,message=str(error))
            cases.append(row)
    root=Path(__file__).resolve().parents[1]
    result={'reference_version':sys.version,'generator_sha256':hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),'cases':cases}
    out=root/'web-compat-runtime/tests/fixtures/rounding-python314.json'
    out.write_text(json.dumps(result,indent=2)+'\n',encoding='utf-8')
    print(len(cases))

if __name__=='__main__':main()
