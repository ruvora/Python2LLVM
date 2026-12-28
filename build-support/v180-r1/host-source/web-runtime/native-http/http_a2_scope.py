# Typed compiler witness for acquired resources and the separate HTTP exits.
# The event inputs in this program are injected by the verifier, not a socket.


class Resource:
    kind: int
    active: bool

    def __init__(self, kind: int) -> None:
        self.kind = kind
        self.active = True


def acquire(kind: int, scenario: int) -> Resource:
    if kind == 0:
        if scenario == 6:
            raise MemoryError()
        print("lifespan:acquire")
    elif kind == 1:
        if scenario == 7:
            print("request:acquire-failed")
            raise MemoryError()
        print("request:acquire")
    else:
        if scenario == 2:
            print("function:acquire-failed")
            raise MemoryError()
        print("function:acquire")
    return Resource(kind)


def release(resource: Resource, scenario: int) -> None:
    if not resource.active:
        raise OverflowError()
    resource.active = False
    if resource.kind == 0:
        print("lifespan:release")
    elif resource.kind == 1:
        print("request:release")
        if scenario == 5:
            raise ZeroDivisionError()
    else:
        print("function:release")
        if scenario == 3 or scenario == 5:
            raise IndexError()


def endpoint(scenario: int) -> None:
    print("endpoint")
    if scenario == 1 or scenario == 3 or scenario == 5:
        raise ValueError()


def request(scenario: int) -> None:
    request_owner = acquire(1, scenario)
    try:
        function_owner = acquire(2, scenario)
        try:
            endpoint(scenario)
        finally:
            release(function_owner, scenario)
        print("response:publish-200")
        print("response:body-accepted")
        if scenario == 4:
            print("transport:cancelled")
            raise TypeError()
        print("response:asgi-final")
    finally:
        release(request_owner, scenario)
    print("transport:socket-finished")


def handle(scenario: int) -> None:
    try:
        request(scenario)
    except ValueError:
        print("response:publish-409")
    except MemoryError:
        print("response:publish-503")
    except IndexError:
        print("response:publish-418")
    except TypeError:
        print("request:cancelled")
    except ZeroDivisionError:
        print("response:publish-502")


def run(scenario: int) -> None:
    app_owner = acquire(0, scenario)
    try:
        print("app:start")
        handle(scenario)
        if scenario == 0:
            handle(0)
        print("app:shutdown")
    finally:
        release(app_owner, scenario)


try:
    run(int(input()))
except MemoryError:
    print("app:startup-failed")
