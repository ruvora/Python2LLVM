from fastapi import FastAPI

from .reservations import router as reservation_router
from .stock import router as stock_router


def create_app() -> FastAPI:
    app = FastAPI()
    app.state.inventory = {"notebook": 5}
    app.include_router(stock_router)
    app.include_router(reservation_router)
    return app
