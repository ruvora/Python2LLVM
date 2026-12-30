from asyncio import sleep
from fastapi import APIRouter
from codecpack.formatter import matches_encoding, score
from .types import CreateContext
from .shadow import b64encode

router = APIRouter(prefix="/compat")

def describe(context: CreateContext) -> None:
    pass

@router.get("/score")
async def read_score(value: int) -> int:
    await sleep(0)
    return score(value) + b64encode(value)

@router.get("/encoding/{case}")
def encoding(case: int) -> bool:
    return matches_encoding(case)
