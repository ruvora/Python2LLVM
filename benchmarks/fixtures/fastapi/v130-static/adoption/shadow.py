from pydantic import BaseModel

class AsyncContextManager(BaseModel):
    opened: bool

def accepts_shadow(value: AsyncContextManager) -> bool:
    return value.opened

def b64encode(value: int) -> int:
    return value + 1
