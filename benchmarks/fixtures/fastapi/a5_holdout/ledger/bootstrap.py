from fastapi import FastAPI as WebApplication

from .endpoints import intake as receiving_router


def open_ledger():
    station = WebApplication(openapi_url=None)
    station.state.manifest = {}
    station.include_router(receiving_router, prefix="/depot")
    return station
