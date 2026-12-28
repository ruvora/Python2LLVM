"""Opt-in endpoint adapter for the native reference-app input projection."""
import json

from fastapi import Request
from fastapi.responses import JSONResponse
from pydantic import TypeAdapter, ValidationError

from .app import Item, PublicItem, create_app


EXTENSION = "pyrustc.fastapi.item.v1"


def create_native_app(static_dispatch=False, trace_dispatch=False, request_plan=None, native_proof=None):
    app = create_app()
    if request_plan is None:
        operation, method, template, parameter = "create_item", "POST", "/v1/items/{item_id}", "item_id"
    else:
        operation, method, template, parameter, registrations, endpoint_name = request_plan
    selected = []
    observed = []
    for registration in app.routes:
        contexts = getattr(registration, "effective_route_contexts", None)
        if contexts is None:
            observed.append((getattr(registration, "path", ""), tuple(sorted(getattr(registration, "methods", ()) or ()))))
            continue
        for context in contexts():
            observed.append((context.path, tuple(sorted(context.methods))))
            if (context.operation_id == operation
                    and context.path == template
                    and context.methods == {method}
                    and context.response_model is PublicItem
                    and not context.dependant.dependencies):
                selected.append(context.original_route)
    if (len(selected) != 1 or (request_plan is not None
            and (tuple(observed) != registrations or selected[0].endpoint.__qualname__ != endpoint_name))):
        return app

    dispatch = None
    if static_dispatch and len(app.user_middleware) == 1 and not app.dependency_overrides and not app.debug:
        registered = app.user_middleware[0]
        if (registered.cls.__module__ == "starlette.middleware.base"
                and registered.cls.__name__ == "BaseHTTPMiddleware" and not registered.args):
            middleware = registered.kwargs.get("dispatch")
            if (getattr(middleware, "__module__", None) == create_app.__module__
                    and getattr(middleware, "__qualname__", None) == "create_app.<locals>.request_middleware"):
                dispatch = middleware
    if native_proof is not None:
        if request_plan is None or dispatch is None:
            return app

        async def original_application(scope, receive, send):
            if trace_dispatch and scope.get("type") == "http":
                print("pyrustc_reference_dispatch fallback")
            await app(scope, receive, send)

        original_application.__pyrustc_request_proof__ = native_proof
        return original_application

    route = selected[0]
    original_handle = route.handle
    original_endpoint = route.endpoint
    identifier = None

    def prepare(extension, raw_id):
        nonlocal identifier
        if identifier is None:
            identifier = TypeAdapter(int)
        fields = dict(extension)
        fields["price"] = json.loads(fields.pop("price_token"))
        return identifier.validate_python(raw_id), Item.model_validate(fields)

    async def response(request, item_id, item):
        result = await original_endpoint(item_id=item_id, item=item, q=request.query_params.get("q"))
        payload = PublicItem.model_validate(result).model_dump(mode="json", by_alias=True)
        return JSONResponse(payload)

    async def handle(scope, receive, send):
        extension = scope.get("extensions", {}).get(EXTENSION)
        if extension is None or scope.get("method") != method or scope.get("route") is not route:
            await original_handle(scope, receive, send)
            return

        try:
            item_id, item = prepare(extension, scope["path_params"][parameter])
        except (ValueError, TypeError, KeyError, ValidationError):
            # Let FastAPI construct its original ordered validation errors.
            # No endpoint call or receive operation has occurred on this path.
            await original_handle(scope, receive, send)
            return

        reply = await response(Request(scope), item_id, item)
        await reply(scope, receive, send)

    route.handle = handle
    if not static_dispatch:
        return app

    # The build-time planner has proven a single final, standard segment.
    prefix, separator, tail = template.rpartition("{")
    if not separator or tail != parameter + "}" or not prefix.endswith("/"):
        return app

    async def request_app(scope, receive, send):
        if scope.get("type") != "http":
            await app(scope, receive, send)
            return
        extensions = scope.get("extensions", {})
        extension = extensions.get(EXTENSION)
        path = scope.get("path", "")
        if (dispatch is not None and extension is not None and scope.get("method") == method
                and not scope.get("root_path") and path.startswith(prefix)
                and path[len(prefix):] and "/" not in path[len(prefix):]):
            try:
                item_id, item = prepare(extension, path[len(prefix):])
            except (ValueError, TypeError, KeyError, ValidationError):
                # FastAPI preserves its original ordered validation errors.
                extensions.pop(EXTENSION, None)
            else:
                if trace_dispatch:
                    print("pyrustc_reference_dispatch direct")

                async def call_next(request):
                    return await response(request, item_id, item)

                reply = await dispatch(Request(scope, receive), call_next)
                await reply(scope, receive, send)
                return
        if trace_dispatch:
            print("pyrustc_reference_dispatch fallback")
        await app(scope, receive, send)

    return request_app
