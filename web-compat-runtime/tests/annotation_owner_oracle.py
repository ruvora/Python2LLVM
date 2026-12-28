"""Developer-only CPython 3.14 oracle; never linked or executed by native apps."""
import argparse
import json
import pathlib
import sys
import types

FIELDS = ('__annotations__', '__annotations_cache__', '__annotate__', '__annotate_func__')

def tag(value):
    if callable(value):
        return 'callable:' + getattr(value, '__name__', type(value).__name__)
    if isinstance(value, dict):
        return {'dict': {str(key): tag(item) for key, item in value.items()}}
    return value

def snapshot(owner):
    return {name: tag(owner.__dict__[name]) for name in FIELDS if name in owner.__dict__}

def custom(format):
    return {'custom': format}

def main():
    assert sys.implementation.name == 'cpython' and sys.version_info[:2] == (3, 14)
    parser = argparse.ArgumentParser()
    parser.add_argument('--output', default='target/web-compat/annotation-owner-cpython314.json')
    options = parser.parse_args()
    sources = [('generated', 'x:int'),
               ('raw_annotations', "x:int\n__annotations__={'raw':1}"),
               ('raw_annotate', "x:int\n__annotate__=lambda format:{'raw_callable':format}"),
               ('both', "x:int\n__annotations__={'raw':1}\n__annotate__=lambda format:{'raw_callable':format}"),
               ('raw_invalid', 'x:int\n__annotate__=42')]
    operations = [('set_annotations_dict', {'set': 2}), ('set_annotations_none', None),
                  ('set_annotations_int', 42), ('set_annotate_callable', custom),
                  ('set_annotate_none', None), ('del_annotations', None), ('del_annotate', None)]
    results = []
    for source_name, body in sources:
        for operation, value in operations:
            for kind in ('module', 'class'):
                if kind == 'module':
                    owner = types.ModuleType('owner')
                    exec(body, owner.__dict__)
                else:
                    namespace = {}
                    exec('class Owner:\n' + ''.join('    ' + line + '\n' for line in body.splitlines()), namespace)
                    owner = namespace['Owner']
                row = dict(kind=kind, source=source_name, body=body, operation=operation, before=snapshot(owner))
                try:
                    if operation.startswith('set_annotations'):
                        setattr(owner, '__annotations__', value)
                    elif operation.startswith('set_annotate'):
                        setattr(owner, '__annotate__', value)
                    elif operation == 'del_annotations':
                        delattr(owner, '__annotations__')
                    else:
                        delattr(owner, '__annotate__')
                except Exception as error:
                    row['operation_error'] = [type(error).__name__, str(error)]
                row['after_operation'] = snapshot(owner)
                for name in ('__annotate__', '__annotations__'):
                    try:
                        row['get' + name] = tag(getattr(owner, name))
                    except Exception as error:
                        row['get' + name] = ['error', type(error).__name__, str(error)]
                row['after_get'] = snapshot(owner)
                results.append(row)
    output = pathlib.Path(options.output)
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(json.dumps(dict(reference_version=sys.version, cases=results), ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    print(f'{len(results)} CPython cases written to {output}')

if __name__ == '__main__':
    main()
