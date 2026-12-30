from fastapi import FastAPI
from .routes import router

app = FastAPI(openapi_url=None)
app.include_router(router)
