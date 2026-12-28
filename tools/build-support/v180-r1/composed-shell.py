"""Exercise actual FastAPI/Pydantic/Starlette public APIs without a replacement facade."""
from contextlib import asynccontextmanager
from contextvars import ContextVar
from decimal import Decimal
import hashlib
from typing import Annotated

import anyio
from fastapi import APIRouter, BackgroundTasks, Depends, FastAPI, File, HTTPException, Query, Request, Security, UploadFile, WebSocket, WebSocketDisconnect, WebSocketException
from fastapi.responses import StreamingResponse
from fastapi.security import OAuth2PasswordBearer, SecurityScopes
from pydantic import BaseModel, ConfigDict, Field, field_serializer, field_validator

request_context = ContextVar("web_reference_request", default="")


class Details(BaseModel):
    model_config = ConfigDict(extra="forbid")
    labels: list[str] = Field(default_factory=list)
    note: str | None = None


class Item(BaseModel):
    model_config = ConfigDict(extra="forbid", populate_by_name=True)
    name: str = Field(min_length=1, validation_alias="title")
    price: Decimal = Field(ge=0)
    quantity: int = Field(default=1, ge=1)
    details: Details = Field(default_factory=Details)

    @field_validator("name")
    @classmethod
    def strip_name(cls, value: str) -> str:
        value = value.strip()
        if not value:
            raise ValueError("name cannot be blank")
        return value


class PublicItem(BaseModel):
    name: str
    price: Decimal
    quantity: int
    labels: list[str]

    @field_serializer("price")
    def format_price(self, value: Decimal) -> str:
        return format(value, ".2f")


def create_app() -> FastAPI:
    state = {"startup": 0, "shutdown": 0, "resource_startup": 0, "resource_shutdown": 0,
             "events": [], "websocket_active": 0}

    @asynccontextmanager
    async def lifespan(app: FastAPI):
        state["startup"] += 1
        state["events"].append("app:startup")
        yield
        state["events"].append("app:shutdown")
        state["shutdown"] += 1

    app = FastAPI(title="pyrustc original FastAPI reference", version="1.0.0", lifespan=lifespan)
    app.state.reference = state

    async def shared_resource():
        state["resource_startup"] += 1
        state["events"].append("resource:startup")
        yield {"generation": state["resource_startup"]}
        state["events"].append("resource:shutdown")
        state["resource_shutdown"] += 1

    @app.middleware("http")
    async def request_middleware(request: Request, call_next):
        token = request_context.set(request.headers.get("x-request-id", ""))
        try:
            response = await call_next(request)
            response.headers["x-reference-framework"] = "fastapi"
            return response
        finally:
            request_context.reset(token)

    @app.get("/health", operation_id="health")
    async def health():
        return {"ok": True, "framework": "fastapi"}

    router = APIRouter(prefix="/v1")

    @router.post("/items/{item_id}", response_model=PublicItem, operation_id="create_item")
    async def create_item(item_id: int, item: Item, q: str | None = None):
        return {"name": item.name, "price": item.price, "quantity": item.quantity,
                "labels": item.details.labels, "private_secret": "must-not-leak", "item_id": item_id, "q": q}

    @router.get("/lookup/{item_id}", operation_id="lookup")
    async def lookup(item_id: int, request: Request, count: Annotated[int, Query(ge=1)] = 1):
        return {"item_id": item_id, "count": count, "cookie": request.cookies.get("session"),
                "header": request.headers.get("x-example")}

    app.include_router(router)

    def cached_dependency(request: Request):
        request.state.dependency_calls = getattr(request.state, "dependency_calls", 0)+1
        return request.state.dependency_calls

    app.state.cached_dependency = cached_dependency

    @app.get("/dependencies", operation_id="dependencies")
    async def dependencies(first: Annotated[int, Depends(cached_dependency)],
                           second: Annotated[int, Depends(cached_dependency)],
                           third: Annotated[int, Depends(cached_dependency, use_cache=False)]):
        return {"first": first, "second": second, "third": third}

    async def request_dependency():
        state["events"].append("request:enter")
        try:
            yield "request-resource"
        finally:
            state["events"].append("request:exit")

    async def function_dependency():
        state["events"].append("function:enter")
        try:
            yield "function-resource"
        finally:
            state["events"].append("function:exit")

    @app.get("/lifetime", operation_id="lifetime")
    async def lifetime(request_value: Annotated[str, Depends(request_dependency)],
                       function_value: Annotated[str, Depends(function_dependency, scope="function")],
                       resource: Annotated[dict, Depends(shared_resource, scope="lifespan")]):
        state["events"].append("handler")
        return {"request": request_value, "function": function_value, **resource}

    @app.get("/lifetime-error", operation_id="lifetime_error")
    async def lifetime_error(resource: Annotated[str, Depends(request_dependency)]):
        raise HTTPException(status_code=409, detail="reference failure")

    oauth2 = OAuth2PasswordBearer(tokenUrl="/token", scopes={"items:read": "Read reference items"})

    async def authorize(scopes: SecurityScopes, token: Annotated[str, Depends(oauth2)]):
        granted = {"reader-token": {"items:read"}, "guest-token": set()}.get(token)
        if granted is None:
            raise HTTPException(status_code=401, detail="invalid reference token", headers={"WWW-Authenticate": "Bearer"})
        if not set(scopes.scopes).issubset(granted):
            raise HTTPException(status_code=403, detail="insufficient reference scope")
        return {"subject": "reference-user", "scopes": sorted(granted)}

    @app.get("/protected", operation_id="protected")
    async def protected(user: Annotated[dict, Security(authorize, scopes=["items:read"])]):
        return user

    @app.post("/background", status_code=202, operation_id="background")
    async def background(tasks: BackgroundTasks):
        async def record(name):
            state["events"].append("background:"+name)
        tasks.add_task(record, "first")
        tasks.add_task(record, "second")
        return {"accepted": True}

    @app.post("/upload", operation_id="upload")
    async def upload(file: Annotated[UploadFile, File()]):
        content = await file.read()
        return {"filename": file.filename, "content_type": file.content_type, "size": len(content),
                "sha256": hashlib.sha256(content).hexdigest()}

    @app.get("/stream", operation_id="stream")
    async def stream():
        async def chunks():
            try:
                for chunk in (b"first\n", b"second\n", b"third\n"):
                    state["events"].append("stream:chunk")
                    yield chunk
                    await anyio.sleep(0)
            finally:
                state["events"].append("stream:closed")
        return StreamingResponse(chunks(), media_type="text/plain")

    @app.get("/context", operation_id="context")
    async def context():
        before = request_context.get()
        await anyio.sleep(0.001)
        return {"before": before, "after": request_context.get()}

    @app.get("/headers", operation_id="headers")
    async def headers():
        from fastapi import Response
        response = Response(content=b"\x00\xff", media_type="application/octet-stream")
        response.set_cookie("first", "one")
        response.set_cookie("second", "two")
        return response

    async def websocket_token(websocket: WebSocket):
        if websocket.query_params.get("token") != "socket-token":
            raise WebSocketException(code=1008)
        return "reference-socket"

    @app.websocket("/ws/echo")
    async def websocket_echo(websocket: WebSocket, token: Annotated[str, Depends(websocket_token)]):
        await websocket.accept(subprotocol="reference")
        state["websocket_active"] += 1
        try:
            while True:
                message = await websocket.receive()
                if message["type"] == "websocket.disconnect":
                    break
                if message.get("text") is not None:
                    await websocket.send_text(message["text"].upper())
                else:
                    await websocket.send_bytes(message["bytes"][::-1])
        except WebSocketDisconnect:
            pass
        finally:
            state["websocket_active"] -= 1
            state["events"].append("websocket:closed")

    return app


app = create_app()
