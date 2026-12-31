"""A portable, typed PostgreSQL service used for the a3 runtime qualification."""

from contextlib import asynccontextmanager
from typing import AsyncIterator

from fastapi import FastAPI
from pydantic import BaseModel
from pyrustc_pg import (
    acquire, begin, close_pool, commit, execute, fetch_bool, fetch_bytes,
    fetch_int, fetch_is_null, fetch_text, open_pool, release, rollback,
)


@asynccontextmanager
async def lifespan(app: FastAPI) -> AsyncIterator[None]:
    await open_pool("P140_POSTGRES", 2, 3.0)
    try:
        yield
    finally:
        await close_pool(3.0)


app = FastAPI(openapi_url=None, lifespan=lifespan)


class Item(BaseModel):
    label: str
    active: bool
    size: int
    first: int
    null: bool


@app.get("/health")
async def health() -> int:
    return 1


@app.post("/put/{item}")
async def put(item: int, label: str, active: bool = True) -> int:
    await acquire(2.0)
    changed = await execute(
        "INSERT INTO a3_items VALUES ($1,$2,$3,$4,$5)", 2.0,
        item, label, active, b"\x00\xff\x80", None,
    )
    await release(2.0)
    return changed


@app.get("/items/{item}")
async def read(item: int) -> Item:
    await acquire(2.0)
    label = await fetch_text("SELECT label FROM a3_items WHERE id=$1", 2.0, item)
    active = await fetch_bool("SELECT active FROM a3_items WHERE id=$1", 2.0, item)
    payload = await fetch_bytes("SELECT payload FROM a3_items WHERE id=$1", 2.0, item)
    missing = await fetch_is_null("SELECT opt FROM a3_items WHERE id=$1", 2.0, item)
    return Item(label=label, active=active, size=len(payload), first=payload[1], null=missing)


@app.post("/update/{item}")
async def update(item: int, label: str, opt: int | None = None) -> int:
    await acquire(2.0)
    return await execute("UPDATE a3_items SET label=$2,opt=$3 WHERE id=$1", 2.0, item, label, opt)


@app.delete("/items/{item}")
async def delete(item: int) -> int:
    await acquire(2.0)
    return await execute("DELETE FROM a3_items WHERE id=$1", 2.0, item)


@app.get("/count")
async def count() -> int:
    await acquire(2.0)
    return await fetch_int("SELECT count(*) FROM a3_items", 2.0)


@app.post("/tx/{item}")
async def transaction(item: int, keep: bool = True) -> int:
    await acquire(2.0)
    await begin(2.0)
    await execute("INSERT INTO a3_items VALUES ($1,'transaction',true,'x'::bytea,7)", 2.0, item)
    if keep:
        await commit(2.0)
    else:
        await rollback(2.0)
    return 1


@app.post("/bad/{item}")
async def bad(item: int, constraint: bool = False) -> int:
    await acquire(2.0)
    await begin(2.0)
    await execute("INSERT INTO a3_items VALUES ($1,'pending',true,'x'::bytea,7)", 2.0, item)
    if constraint:
        await execute("INSERT INTO a3_items VALUES ($1,'duplicate',true,'x'::bytea,7)", 2.0, item)
    else:
        await execute("INSERT INTO a3_missing VALUES ($1)", 2.0, item)
    await commit(2.0)
    return 1


@app.post("/increment")
async def increment() -> int:
    await acquire(5.0)
    await begin(2.0)
    total = await fetch_int("UPDATE a3_total SET total=total+1 RETURNING total", 3.0)
    await commit(2.0)
    return total


@app.get("/hold/{key}")
async def hold(key: int) -> int:
    await acquire(3.0)
    return await fetch_int("SELECT $1::bigint FROM pg_advisory_xact_lock(74140) /* a3 hold */", 20.0, key)


@app.post("/cancel-write/{item}")
async def cancel_write(item: int) -> int:
    await acquire(3.0)
    await begin(2.0)
    await execute("INSERT INTO a3_items VALUES ($1,'cancelled',true,'x'::bytea,7)", 2.0, item)
    await fetch_int("SELECT $1::bigint FROM pg_advisory_xact_lock(74140) /* a3 write */", 20.0, item)
    await commit(2.0)
    return 1


@app.get("/deadline")
async def deadline() -> int:
    await acquire(2.0)
    return await fetch_int("SELECT 1 FROM pg_sleep(2) /* a3 deadline */", 0.05)


@app.get("/short-acquire")
async def short_acquire() -> int:
    await acquire(0.08)
    return 1
