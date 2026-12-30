from asyncio import sleep
from contextlib import asynccontextmanager
from typing import AsyncIterator

from fastapi import Depends, FastAPI
from codecpack.formatter import score

from .routes import router
from .types import QualifiedContext


counts = {"started": 0, "request": 0, "function": 0}


def typing_boundary(context: QualifiedContext) -> None:
    pass


@asynccontextmanager
async def lifespan(app: FastAPI) -> AsyncIterator[None]:
    counts["started"] = 1
    try:
        yield
    finally:
        counts["started"] = 0


app = FastAPI(openapi_url=None, lifespan=lifespan)
app.include_router(router)


async def request_lease() -> AsyncIterator[int]:
    try:
        yield 3
    finally:
        counts["request"] = counts["request"] + 1


async def function_lease() -> AsyncIterator[int]:
    try:
        yield 5
    finally:
        counts["function"] = counts["function"] + 1


async def calculate(value: int) -> int:
    saved = score(value)
    await sleep(0)
    return saved


@app.get("/combined")
async def combined(
    value: int,
    request_token: int = Depends(request_lease, scope="request"),
    function_token: int = Depends(function_lease, scope="function"),
) -> int:
    first = value + request_token
    await sleep(0)
    second = await calculate(value)
    await sleep(0)
    return first + second + function_token


@app.get("/lifetime/{key}")
async def resource_state(key: str) -> int:
    return counts[key]
