from typing import Generator

def exchange(events: list[str]) -> Generator[int, int, int]:
    try:
        received: int = yield 1
        try:
            yield received
        except ValueError:
            events.append("throw")
        return 9
    finally:
        events.append("generator-finally")
