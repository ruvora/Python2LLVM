from typing import Callable, Generator
import asyncio
from pyrustc.concurrent import spawn, Thread
from pyrust_demo import Buffer, hypot, retain_buffer, retained_buffer, clear_retained, checked_sqrt
from models import Box, Resource, AsyncResource
from streams import exchange
from gcd.gcd import gcd

def increase(box: Box[int], buffer: Buffer, delta: int) -> int:
    box.head += delta
    buffer.set(0, float(box.head))
    return box.head

def counter(start: int) -> Callable[[int], int]:
    value: int = start
    def add(delta: int) -> int:
        nonlocal value
        value += delta
        return value
    return add

async def read(box: Box[int]) -> int:
    await asyncio.sleep(0.001)
    return box.head

async def interrupted(events: list[str]) -> None:
    try:
        await asyncio.sleep(60.0)
    finally:
        await asyncio.yield_now()
        events.append("cancel-clean")

async def compute(box: Box[int], events: list[str]) -> list[int]:
    async with AsyncResource(events):
        values: list[int] = await asyncio.gather(read(box), read(box))
        pending: asyncio.Task[None] = asyncio.create_task(interrupted(events))
        await asyncio.yield_now()
        pending.cancel()
        try:
            await pending
        except asyncio.CancelledError:
            events.append("cancel")
        return values
    return []

mode: int = int(input())
events: list[str] = []
box: Box[int] = Box[int].make(4)
alias: list[int] = box.items
buffer: Buffer = Buffer(2)
buffer.set(1, hypot(3.0, 4.0))
retain_buffer(buffer)
retained: Buffer = retained_buffer()
worker: Callable[[int], int] = lambda delta: increase(box, buffer, delta)
job: Thread[int] = spawn(worker, 2)
print("thread", job.join(), alias, buffer is retained)
with Resource(events):
    if mode == 1:
        try:
            print(checked_sqrt(-1.0))
        except ValueError:
            events.append("native-error")
    stream: Generator[int, int, int] = exchange(events)
    print("stream", next(stream), stream.send(7))
    try:
        stream.throw(ValueError("injected"))
    except StopIteration as completion:
        print("return", completion.value)
    stream.close()
increment: Callable[[int], int] = counter(gcd(18, 30))
print("closure", increment(1), increment(2))
print("async", asyncio.run(compute(box, events)), buffer.sum())
print("events", events)
clear_retained()
