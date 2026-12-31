"""Bounded PostgreSQL operations for the CPython reference."""

import asyncio
from contextvars import ContextVar
import math
import os
import re
from typing import TypeAlias

import asyncpg


SqlValue: TypeAlias = int | bool | str | bytes | None
_pool = None
_lease = ContextVar("postgres_lease", default=None)


def _budget(timeout):
    if not math.isfinite(timeout) or not 0 < timeout <= 300:
        raise ValueError("invalid PostgreSQL time budget")
    return asyncio.timeout(timeout)


async def open_pool(environment: str, capacity: int, timeout: float) -> None:
    global _pool
    if _pool is not None or not re.fullmatch("[A-Za-z0-9_]{1,128}", environment) or not 1 <= capacity <= 64:
        raise ValueError("invalid PostgreSQL pool configuration")
    async with _budget(timeout):
        _pool = await asyncpg.create_pool(os.environ[environment], min_size=1, max_size=capacity)


async def close_pool(timeout: float) -> None:
    global _pool
    if _pool is not None:
        pool, _pool = _pool, None
        async with _budget(timeout):
            await pool.close()


async def acquire(timeout: float) -> None:
    if _pool is None or _lease.get() is not None:
        raise RuntimeError("no available PostgreSQL pool for this frame")
    async with _budget(timeout):
        _lease.set(await _pool.acquire())


async def release(timeout: float) -> None:
    lease = _connection()
    _lease.set(None)
    await _pool.release(lease, timeout=timeout)


def _connection():
    lease = _lease.get()
    if lease is None:
        raise RuntimeError("PostgreSQL request has no lease")
    return lease


async def _control(sql, timeout):
    async with _budget(timeout):
        await _connection().execute(sql)


async def begin(timeout: float) -> None:
    await _control("BEGIN", timeout)


async def commit(timeout: float) -> None:
    await _control("COMMIT", timeout)


async def rollback(timeout: float) -> None:
    await _control("ROLLBACK", timeout)


async def _statement(sql, timeout, params, *, result):
    if not re.match(r"\s*(SELECT|INSERT|UPDATE|DELETE)\b", sql, flags=re.IGNORECASE | re.ASCII):
        raise ValueError("unsupported PostgreSQL statement")
    if "\x00" in sql or len(sql.encode()) > 65536 or len(params) > 8:
        raise ValueError("invalid PostgreSQL statement bounds")
    if any(isinstance(p, (bytes, str)) and len(p if isinstance(p, bytes) else p.encode()) > 1 << 20 for p in params):
        raise ValueError("PostgreSQL argument exceeds the bound")
    async with _budget(timeout):
        connection = _connection()
        if not result:
            statement = await connection.prepare(sql)
            await statement.fetch(*params)
            tag = statement.get_statusmsg()
            return int(tag.rsplit(" ", 1)[-1])
        statement = await connection.prepare(sql)
        rows = await statement.fetch(*params)
        if len(rows) != 1 or len(rows[0]) != 1:
            raise ValueError("PostgreSQL scalar query requires one row and one column")
        return rows[0][0]


async def execute(sql: str, timeout: float, *params: SqlValue) -> int:
    return await _statement(sql, timeout, params, result=False)


async def _fetch(sql, timeout, params, expected):
    value = await _statement(sql, timeout, params, result=True)
    if type(value) is not expected:
        raise ValueError("unexpected PostgreSQL scalar type")
    if isinstance(value, (bytes, str)) and len(value if isinstance(value, bytes) else value.encode()) > 1 << 20:
        raise ValueError("PostgreSQL scalar exceeds the bound")
    return value


async def fetch_int(sql: str, timeout: float, *params: SqlValue) -> int:
    return await _fetch(sql, timeout, params, int)


async def fetch_bool(sql: str, timeout: float, *params: SqlValue) -> bool:
    return await _fetch(sql, timeout, params, bool)


async def fetch_text(sql: str, timeout: float, *params: SqlValue) -> str:
    return await _fetch(sql, timeout, params, str)


async def fetch_bytes(sql: str, timeout: float, *params: SqlValue) -> bytes:
    return await _fetch(sql, timeout, params, bytes)


async def fetch_is_null(sql: str, timeout: float, *params: SqlValue) -> bool:
    return await _statement(sql, timeout, params, result=True) is None


def reference_app(app):
    """Give each CPython request or lifespan task its own lease and cleanup."""
    async def handle(scope, receive, send):
        token = _lease.set(None)
        try:
            await app(scope, receive, send)
        finally:
            try:
                if _lease.get() is not None:
                    await release(1)
            finally:
                _lease.reset(token)

    return handle
