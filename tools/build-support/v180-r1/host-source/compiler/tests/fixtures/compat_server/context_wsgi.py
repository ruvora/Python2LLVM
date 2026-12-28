from _contextvars import ContextVar

current = ContextVar('request', default='outside')
current.set('baseline')

def application(environ, start_response):
    assert current.get() == 'baseline'
    current.set(environ['PATH_INFO'])
    start_response('200 OK', [('Content-Length', '2')])
    try:
        yield b'ok'
        assert current.get() == environ['PATH_INFO']
        print('wsgi-context', current.get())
    finally:
        assert current.get() == environ['PATH_INFO']
        print('wsgi-close', current.get())

if __name__ == '__main__':
    import sys
    from pyrustc_web import serve_wsgi
    print('served', serve_wsgi(application, port=int(sys.argv[1]), max_requests=2))
    print('outside-context', current.get())
