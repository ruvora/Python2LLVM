"""CPython source-callable oracle, distinct from the native HTTP integration.

ASGI uses real asyncio queues/tasks only in this reference process; WSGI uses
BytesIO. The native executable uses neither this driver nor Python at runtime.
"""
import asyncio
import contextlib
import hashlib
import io
import json
from pathlib import Path
import runpy
import sys
import contextvars
from wsgiref.handlers import SimpleHandler

ROOT = Path(__file__).resolve().parent

async def context_asgi(namespace):
    app=namespace['application']
    startup=asyncio.Event()
    ready=asyncio.Event()
    life_queue=asyncio.Queue()
    slow_queue=asyncio.Queue()
    async def life_send(message):
        if message['type']=='lifespan.startup.complete':
            startup.set()
    life=asyncio.create_task(app({'type':'lifespan'},life_queue.get,life_send))
    await life_queue.put({'type':'lifespan.startup'})
    await startup.wait()
    async def slow_send(message):
        if message['type']=='http.response.body':
            assert message['body']==b'slow-is-pending'
            ready.set()
    await slow_queue.put({'type':'http.request'})
    slow=asyncio.create_task(app({'type':'http','path':'/slow'},slow_queue.get,slow_send))
    await ready.wait()
    async def receive():
        return {'type':'http.request'}
    async def fast_send(message):
        if message['type']=='http.response.body':
            assert message['body']==b'ok'
    await asyncio.create_task(app({'type':'http','path':'/fast'},receive,fast_send))
    await slow_queue.put({'type':'http.disconnect'})
    await slow
    await life_queue.put({'type':'lifespan.shutdown'})
    await life
    print('served',2)
    print('outside-context',namespace['current'].get())
    return {'concurrent_requests':2,'slow_disconnect_after_fast_response':True}

def context_wsgi(namespace):
    for path in ['/first','/second']:
        def request():
            output,errors=io.BytesIO(),io.StringIO()
            environ={'REQUEST_METHOD':'GET','PATH_INFO':path,'SERVER_PROTOCOL':'HTTP/1.1'}
            SimpleHandler(io.BytesIO(),output,errors,environ,multithread=False,multiprocess=False).run(namespace['application'])
            assert errors.getvalue()==''
            assert output.getvalue().endswith(b'ok')
        contextvars.copy_context().run(request)
    print('served',2)
    print('outside-context',namespace['current'].get())
    return {'requests':2,'context_restored':True}

async def asgi(namespace):
    app = namespace['application']
    queue = asyncio.Queue()
    started = asyncio.Event()
    stopped = asyncio.Event()
    state = {}
    async def life_send(message):
        if message['type'] == 'lifespan.startup.complete':
            started.set()
        elif message['type'] == 'lifespan.shutdown.complete':
            stopped.set()
        else:
            raise AssertionError(message)
    life = asyncio.create_task(app({'type': 'lifespan', 'state': state}, queue.get, life_send))
    await queue.put({'type': 'lifespan.startup'})
    await started.wait()
    responses = []
    for path, method in [('/echo', 'POST'), ('/head', 'HEAD'), ('/zero', 'GET'), ('/after', 'GET'), ('/disconnect', 'GET')]:
        scope = {'type': 'http', 'state': dict(state), 'path': path, 'raw_path': path.encode(), 'query_string': b'q=%FF' if path == '/echo' else b'', 'method': method, 'headers': [(b'x-dup', b'a'), (b'x-dup', b'b')]}
        first, complete = True, False
        messages = []
        async def receive():
            nonlocal first
            if first:
                first = False
                return {'type': 'http.request', 'body': b'\x00\xff\x80', 'more_body': False}
            return {'type': 'http.disconnect'}
        async def send(message):
            nonlocal complete
            if complete:
                raise RuntimeError('response complete')
            messages.append(message)
            if message['type'] == 'http.response.body' and not message.get('more_body', False):
                complete = True
        await app(scope, receive, send)
        if messages:
            responses.append({'path': path, 'status': messages[0]['status'], 'body_hex': b''.join(event.get('body', b'') for event in messages[1:]).hex(), 'wire_body_hex': '' if method == 'HEAD' else b''.join(event.get('body', b'') for event in messages[1:]).hex(), 'cookies': [v.decode() for k, v in messages[0]['headers'] if k == b'set-cookie']})
    await queue.put({'type': 'lifespan.shutdown'})
    await stopped.wait()
    await life
    print('served', 5)
    return responses

def wsgi(namespace, methods=('POST', 'HEAD')):
    responses = []
    for method in methods:
        environ = {'wsgi.input': io.BytesIO(b'\x00\xff\x80'), 'wsgi.multithread': False, 'HTTP_X_DUP': 'a,b', 'PATH_INFO': '/echo', 'QUERY_STRING': 'q=%FF', 'REQUEST_METHOD': method, 'SERVER_PROTOCOL': 'HTTP/1.1'}
        output, errors = io.BytesIO(), io.StringIO()
        handler = SimpleHandler(environ['wsgi.input'], output, errors, environ, multithread=False, multiprocess=False)
        handler.run(namespace['application'])
        assert errors.getvalue() == '', errors.getvalue()
        head, body = output.getvalue().split(b'\r\n\r\n', 1)
        lines = head.decode('latin1').split('\r\n')
        result = {'status': int(lines[0].split()[1]), 'cookies': [line.split(':', 1)[1].strip() for line in lines[1:] if line.lower().startswith('set-cookie:')]}
        result.update(body_hex=body.hex(), wire_body_hex='' if method == 'HEAD' else body.hex())
        responses.append(result)
    print('served', len(methods))
    return responses

def case(name):
    path = ROOT / (name + '.py')
    source = path.read_bytes().replace(b'\r\n', b'\n')
    namespace = runpy.run_path(str(path), run_name='reference_application')
    output = io.StringIO()
    with contextlib.redirect_stdout(output):
        if name == 'context_asgi':
            responses=asyncio.run(context_asgi(namespace))
        elif name == 'context_wsgi':
            responses=context_wsgi(namespace)
        elif name == 'asgi':
            responses = asyncio.run(asgi(namespace))
        elif name in ('wsgi', 'wsgi_errors'):
            responses = wsgi(namespace, ('POST',) if name == 'wsgi_errors' else ('POST', 'HEAD'))
        else:
            async def receive():
                return {'type': 'http.request', 'body': b'', 'more_body': False}
            messages = []
            async def send(message):
                messages.append(message)
            try:
                asyncio.run(namespace['application']({'type': 'http'}, receive, send))
            except ValueError as error:
                responses = {'started_status': messages[0]['status'], 'error': f'{type(error).__name__}: {error}'}
    return {'name': name, 'source_sha256': hashlib.sha256(source).hexdigest(), 'stdout': output.getvalue(), 'responses': responses}

if __name__ == '__main__':
    assert sys.implementation.name == 'cpython' and sys.version_info[:2] == (3, 14)
    names = sys.argv[1:] or ['asgi', 'wsgi', 'wsgi_errors', 'error', 'context_asgi', 'context_wsgi']
    print(json.dumps({'reference': sys.version, 'execution': 'CPython source callable oracle; native HTTP verified separately', 'cases': [case(name) for name in names]}, indent=2))
