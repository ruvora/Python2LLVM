from fastapi import FastAPI

from routes import router


def create_catalog() -> FastAPI:
    app = FastAPI(openapi_url=None)
    app.state.cards = {}
    app.include_router(router, prefix="/api/v1")
    return app
