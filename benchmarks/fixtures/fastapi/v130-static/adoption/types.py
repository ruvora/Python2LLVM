from contextlib import AbstractAsyncContextManager as Context
from typing import AsyncContextManager as LegacyContext, Callable
import typing as pt

LegacyAlias = LegacyContext
CreateContext = Callable[[int], LegacyAlias[int]]
ExitContext = Context[int, bool]
QualifiedContext = pt.AsyncContextManager[int]

def declarations(first: CreateContext, second: ExitContext, third: QualifiedContext) -> None:
    pass
