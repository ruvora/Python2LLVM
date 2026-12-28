events = []

async def application(scope, receive, send):
    if scope['type'] == 'lifespan':
        first = await receive()
        assert first['type'] == 'lifespan.startup'
        scope['state']['shared'] = events
        print('startup')
        await send({'type': 'lifespan.startup.complete'})
        last = await receive()
        assert last['type'] == 'lifespan.shutdown'
        print('shutdown', len(events))
        await send({'type': 'lifespan.shutdown.complete'})
        return
    assert scope['state']['shared'] is events
    assert 'private' not in scope['state']
    scope['state']['private'] = True
    events.append(scope['path'])
    first = await receive()
    assert first['type'] == 'http.request'
    assert first['more_body'] is False
    if scope['path'] == '/disconnect':
        last = await receive()
        print('disconnected', last['type'])
        return
    if scope['path'] == '/echo':
        assert first['body'] == b'\x00\xff\x80'
        assert scope['raw_path'] == b'/echo'
        assert scope['query_string'] == b'q=%FF'
        assert scope['headers'].count((b'x-dup', b'a')) == 1
        assert scope['headers'].count((b'x-dup', b'b')) == 1
    empty = scope['path'] == '/zero'
    length = b'0' if empty else b'3'
    await send({'type': 'http.response.start', 'status': 201, 'headers': [(b'content-length', length), (b'set-cookie', b'a=1'), (b'set-cookie', b'b=2')]})
    await send({'type': 'http.response.body', 'body': b'' if empty else b'\x00\xff\x80', 'more_body': True})
    await send({'type': 'http.response.body'})
    if scope['path'] == '/after':
        last = await receive()
        assert last['type'] == 'http.disconnect'
        try:
            await send({'type': 'http.response.body'})
        except RuntimeError:
            print('extra-send-rejected')
    print('http', scope['path'], scope['method'])

if __name__ == '__main__':
    import sys
    from pyrustc_web import serve_asgi
    print('served', serve_asgi(application, port=int(sys.argv[1]), host=sys.argv[2] if len(sys.argv) > 2 else '127.0.0.1', max_requests=int(sys.argv[3]) if len(sys.argv) > 3 else 5))
