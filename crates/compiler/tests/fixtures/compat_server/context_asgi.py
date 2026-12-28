from _contextvars import ContextVar

current = ContextVar('request', default='outside')
current.set('baseline')
fast_done = False

async def application(scope, receive, send):
    global fast_done
    assert current.get() == 'baseline'
    if scope['type'] == 'lifespan':
        await receive()
        print('startup-context', current.get())
        current.set('lifespan')
        await send({'type': 'lifespan.startup.complete'})
        await receive()
        print('shutdown-context', current.get())
        assert current.get() == 'lifespan'
        await send({'type': 'lifespan.shutdown.complete'})
        return
    await receive()
    token = current.set(scope['path'])
    try:
        await send({'type': 'http.response.start', 'status': 200, 'headers': []})
        if scope['path'] == '/slow':
            await send({'type': 'http.response.body', 'body': b'slow-is-pending', 'more_body': True})
            last = await receive()
            assert last['type'] == 'http.disconnect'
            assert fast_done
            assert current.get() == '/slow'
            print('slow-context', current.get(), fast_done)
        else:
            assert scope['path'] == '/fast'
            assert current.get() == '/fast'
            print('fast-context', current.get())
            fast_done = True
            await send({'type': 'http.response.body', 'body': b'ok'})
    finally:
        current.reset(token)
        assert current.get() == 'baseline'

if __name__ == '__main__':
    import sys
    from pyrustc_web import serve_asgi
    print('served', serve_asgi(application, port=int(sys.argv[1]), max_requests=2))
    print('outside-context', current.get())
