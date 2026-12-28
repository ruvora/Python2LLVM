"""Developer-only CPython reference extraction. Never used by native programs."""
import argparse, ast, hashlib, json, pathlib, sys, types

assert sys.version_info[:3] == (3, 14, 8), sys.version
arguments=argparse.ArgumentParser()
arguments.add_argument('--metadata-only',action='store_true')
arguments=arguments.parse_args()
directory=pathlib.Path(__file__).resolve().parent
workspace=directory.parents[2]
runtime=workspace/'web-compat-runtime'
digest=lambda data:hashlib.sha256(data).hexdigest()
lf=lambda data:data.replace(b'\r\n',b'\n')
original=pathlib.Path(types.__file__)
data=original.read_bytes()
source=lf(data).decode('utf-8')
assert digest(source.encode())=='8c54d3d5ffc1d1204237e6c69b25c27c7b05b483128f185eeed9ba7ef2229ac2'
tree=ast.parse(source)
node=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=='DynamicClassAttribute')
values=[('NoneType',type(None)),('NotImplementedType',type(NotImplemented)),('Bool',bool),('Int',int),('Float',float),('Str',str),('Bytes',bytes),('Tuple',tuple),('FrozenSet',frozenset)]
rust=['//! Canonical documentation extracted from CPython 3.14.8; PSF Python-2.0.',
      'use crate::BuiltinType;',"pub(crate) fn canonical_builtin_doc(kind: BuiltinType) -> Option<&'static str> {",'    Some(match kind {']
docs={}
for name,cls in values:
    docs[name]=cls.__doc__
    literal=json.dumps(cls.__doc__,ensure_ascii=False)
    line='        BuiltinType::'+name+' => '+literal+','
    if len(line)>100:
        rust+=['        BuiltinType::'+name+' => {','            '+literal,'        }']
    else:rust.append(line)
rust+=['        _ => return None,','    })','}','']
generated='\n'.join(rust).encode()
if not arguments.metadata_only:
    (directory/'types_3_14_8.py').write_bytes(data)
    (runtime/'src/builtin_docs.rs').write_bytes(generated)
    (directory/'LICENSE.txt').write_bytes((pathlib.Path(sys.base_prefix)/'LICENSE.txt').read_bytes())
assert lf((directory/'types_3_14_8.py').read_bytes())==source.encode()
assert lf((runtime/'src/builtin_docs.rs').read_bytes())==generated
files={}
for name,path in [('source',directory/'types_3_14_8.py'),('generator',pathlib.Path(__file__)),('builtin_docs',runtime/'src/builtin_docs.rs'),('license',directory/'LICENSE.txt')]:
    raw=path.read_bytes()
    files[name]={'path':str(path.relative_to(workspace)).replace('\\','/'),'sha256':digest(raw),'lf_sha256':digest(lf(raw))}
metadata={
    'schema_version':1,'developer_only':True,'runtime_python_dependency':False,
    'reference':sys.version,'version':'3.14.8','origin':'selected-interpreter-installed-stdlib',
    'upstream_archive_verified':False,
    'source_url':'https://github.com/python/cpython/blob/v3.14.8/Lib/types.py',
    'builtin_docs_source_url':'https://github.com/python/cpython/tree/v3.14.8/Objects',
    'license_url':'https://docs.python.org/3.14/license.html','license':'Python-2.0','files':files,
    'selection':{'class':node.name,'line':node.lineno,'end_line':node.end_lineno,
                 'text_lf_sha256':digest(ast.get_source_segment(source,node).encode())},
    'builtin_doc_types':list(docs),'builtin_docs_values_sha256':digest(json.dumps(docs,sort_keys=True).encode()),
}
(directory/'TYPES_REFERENCE.json').write_text(json.dumps(metadata,indent=2)+'\n',encoding='utf-8')
print(json.dumps(metadata,indent=2))
