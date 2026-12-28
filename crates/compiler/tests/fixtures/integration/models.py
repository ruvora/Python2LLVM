from types import TracebackType

class Box[T]:
    def __init__(self, items: list[T]) -> None:
        self.items: list[T] = items

    @property
    def head(self) -> T:
        return self.items[0]

    @head.setter
    def head(self, value: T) -> None:
        self.items[0] = value

    @classmethod
    def make(cls, value: T) -> Box[T]:
        return cls([value])

class Resource:
    def __init__(self, events: list[str]) -> None:
        self.events: list[str] = events

    def __enter__(self) -> Resource:
        self.events.append("enter")
        return self

    def __exit__(self, kind: type[Exception] | None, error: BaseException | None, trace: TracebackType | None) -> bool:
        self.events.append("exit")
        return False

class AsyncResource:
    def __init__(self, events: list[str]) -> None:
        self.events: list[str] = events

    async def __aenter__(self) -> AsyncResource:
        self.events.append("async-enter")
        return self

    async def __aexit__(self, kind: type[Exception] | None, error: BaseException | None, trace: TracebackType | None) -> bool:
        self.events.append("async-exit")
        return False
