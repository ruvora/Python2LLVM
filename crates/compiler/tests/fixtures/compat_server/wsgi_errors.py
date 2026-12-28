import sys

def application(environ, start_response):
    try:
        start_response('202 Accepted', [('Content-Length', '3')])
        try:
            raise ValueError('replaceable')
        except ValueError:
            start_response('201 Created', [('Content-Length', '3'), ('Set-Cookie', 'a=1'), ('Set-Cookie', 'b=2')], sys.exc_info())
            print('replaced-uncommitted-head')
        yield b''
        yield b'abc'
        try:
            raise LookupError('already committed')
        except LookupError:
            try:
                start_response('500 Internal Server Error', [], sys.exc_info())
            except LookupError as original:
                assert str(original) == 'already committed'
                print('original-error-reraised')
    finally:
        print('iterable-finally')

if __name__ == '__main__':
    from pyrustc_web import serve_wsgi
    print('served', serve_wsgi(application, port=int(sys.argv[1]), max_requests=1))
