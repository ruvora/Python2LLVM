from fastapi import Request


async def visit(request: Request) -> int:
    count = getattr(request.state, "visits", 0) + 1
    request.state.visits = count
    return count
