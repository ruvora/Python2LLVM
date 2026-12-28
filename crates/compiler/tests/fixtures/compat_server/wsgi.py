def chunks():
    try:
        yield b'\xff'
        yield b'\x80'
    finally:
        print('iterable-closed')

def application(environ, start_response):
    assert environ['wsgi.multithread'] is False
    assert environ['wsgi.input'].read() == b'\x00\xff\x80'
    assert environ['HTTP_X_DUP'] == 'a,b'
    assert environ['PATH_INFO'] == '/echo'
    assert environ['QUERY_STRING'] == 'q=%FF'
    write = start_response('201 Created', [('Content-Length', '3'), ('Set-Cookie', 'a=1'), ('Set-Cookie', 'b=2')])
    write(b'\x00')
    print('wsgi', environ['REQUEST_METHOD'])
    return chunks()

if __name__ == '__main__':
    import sys
    from pyrustc_web import serve_wsgi
    print('served', serve_wsgi(application, port=int(sys.argv[1]), host=sys.argv[2] if len(sys.argv) > 2 else '127.0.0.1', max_requests=int(sys.argv[3]) if len(sys.argv) > 3 else 2))
