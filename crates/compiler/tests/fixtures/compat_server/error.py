async def application(scope, receive, send):
    await send({'type': 'http.response.start', 'status': 202})
    raise ValueError('original failure before first body')

if __name__ == '__main__':
    import sys
    from pyrustc_web import serve_asgi
    serve_asgi(application, port=int(sys.argv[1]), max_requests=1, lifespan=False)
