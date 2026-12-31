"""CPython reference for the bounded Native service I/O interface."""

import asyncio
import ipaddress
import math


_MAX_SECONDS = 300
_MAX_BYTES = 1 << 20


def _seconds(value, *, delay=False):
    if not math.isfinite(value) or value > _MAX_SECONDS or (value < 0 and not delay):
        raise ValueError("invalid service I/O duration")
    return max(value, 0)


async def sleep(delay: float, timeout: float) -> None:
    """Wait for a timer subject to a monotonic timeout in seconds."""
    delay, timeout = _seconds(delay, delay=True), _seconds(timeout)
    if timeout == 0 or delay > timeout:
        await asyncio.sleep(timeout)
        raise TimeoutError
    await asyncio.sleep(delay)


async def tcp_exchange(host: bytes, port: int, payload: bytes,
                       max_reply: int, timeout: float) -> bytes:
    """Connect to numeric IPv4, write and half-close, then read through EOF."""
    address = str(ipaddress.IPv4Address(host.decode("ascii")))
    timeout = _seconds(timeout)
    if not 0 < port <= 65535 or len(payload) > _MAX_BYTES or not 0 <= max_reply <= _MAX_BYTES:
        raise ValueError("invalid service TCP bounds")
    if timeout == 0:
        raise TimeoutError
    async with asyncio.timeout(timeout):
        reader, writer = await asyncio.open_connection(address, port)
        try:
            writer.write(payload)
            await writer.drain()
            writer.write_eof()
            reply = bytearray()
            while chunk := await reader.read(8192):
                if len(chunk) > max_reply - len(reply):
                    raise ValueError("service TCP reply exceeds its limit")
                reply.extend(chunk)
            return bytes(reply)
        finally:
            writer.close()
            try:
                await writer.wait_closed()
            except OSError:
                pass
