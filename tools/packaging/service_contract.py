import ast
import re


class ServiceUnsupported(Exception):
    def __init__(self, message, *, node=None, path=None, source=None):
        super().__init__(message)
        self.node = node
        self.path = path
        self.source = source

    def located(self, path, source):
        path = self.path or path
        source = self.source if self.source is not None else source
        if self.node is None or source is None:
            return f"{path}: {self}"
        line = self.node.lineno
        before = source.split("\n")[line - 1].encode("utf-8")[:self.node.col_offset]
        return f"{path}:{line}:{len(before.decode('utf-8')) + 1}: {self}"


ROLES = frozenset({
    "health", "context", "create_item", "lookup", "dependencies", "lifetime",
    "lifetime_error", "protected", "background", "stream", "headers", "upload",
})


def factory(tree):
    return next((node for node in tree.body if isinstance(node, ast.FunctionDef)
                 and node.name == "create_app"), None)


def composed_shape(text):
    """Compare only the shell that the prebuilt HTTP host implements."""
    tree = ast.parse(text)
    app = factory(tree)
    if app is None:
        raise ServiceUnsupported("expected a statically declared FastAPI factory")
    names = [node.name for node in app.body if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef))]
    if len(names) != len(set(names)):
        raise ServiceUnsupported("duplicate factory function binding", node=app)
    used_names = {node.id for node in ast.walk(app) if isinstance(node, ast.Name)}
    prefix = ""
    routes = []
    for stmt in app.body:
        if (isinstance(stmt, ast.Assign) and len(stmt.targets) == 1
                and isinstance(stmt.targets[0], ast.Name) and stmt.targets[0].id == "router"
                and isinstance(stmt.value, ast.Call)):
            for item in stmt.value.keywords:
                if item.arg == "prefix" and isinstance(item.value, ast.Constant):
                    prefix = item.value.value
                    if not isinstance(prefix, str) or not re.fullmatch(r"/[A-Za-z0-9/_-]+", prefix):
                        raise ServiceUnsupported("expected a static router prefix", node=item.value)
                    item.value = ast.Constant("<router-prefix>")
        if not isinstance(stmt, (ast.AsyncFunctionDef, ast.FunctionDef)):
            continue
        for deco in stmt.decorator_list:
            if not isinstance(deco, ast.Call) or not isinstance(deco.func, ast.Attribute):
                continue
            if not isinstance(deco.func.value, ast.Name) or deco.func.value.id not in {"app", "router"}:
                continue
            role = next((kw.value.value for kw in deco.keywords
                         if kw.arg == "operation_id" and isinstance(kw.value, ast.Constant)), None)
            if deco.func.attr != "websocket" and role not in ROLES:
                continue
            endpoint = deco.args[0] if len(deco.args) == 1 else None
            path = endpoint.value if isinstance(endpoint, ast.Constant) else None
            if not isinstance(path, str) or not re.fullmatch(r"/[A-Za-z0-9/_-]+(?:/\{item_id\})?", path):
                raise ServiceUnsupported("expected a supported static route path", node=endpoint or deco)
            if path.endswith("/{item_id}") and role not in {"lookup", "create_item"}:
                raise ServiceUnsupported("route does not have a verified path argument", node=endpoint)
            routes.append((prefix + path if deco.func.value.id == "router" else path, deco))
            deco.args[0] = ast.Constant("<route-path>")
            if role in {"health", "context", "create_item"}:
                # These lowerers validate and compile the complete handler body.
                if stmt.name != role and stmt.name in used_names:
                    raise ServiceUnsupported("renamed handler shadows a binding", node=stmt)
                stmt.name = role
                stmt.body = [ast.Pass()]
    for path in ("/openapi.json", "/docs", "/docs/oauth2-redirect", "/redoc"):
        routes.append((path, None))
    for index, (path, node) in enumerate(routes):
        for other, earlier in routes[:index]:
            if overlap(path, other):
                raise ServiceUnsupported(f"overlapping Native service route {path}", node=node or earlier)
    return tree


def overlap(first, second):
    if first == second:
        return True
    for dynamic, static in ((first, second), (second, first)):
        if dynamic.endswith("/{item_id}"):
            tail = static.removeprefix(dynamic.removesuffix("{item_id}"))
            if tail != static and tail and "/" not in tail:
                return True
    return False


def differing_node(actual, expected):
    for node, reference in zip(actual, expected):
        if ast.dump(node) != ast.dump(reference):
            return node, reference
    if len(actual) > len(expected):
        return actual[len(expected)], None
    if len(actual) < len(expected):
        return None, expected[len(actual)]
    return None, None


def verify_composed(source, shell):
    actual, allowed = composed_shape(source), composed_shape(shell)
    part, expected = differing_node(actual.body, allowed.body)
    if part is not None:
        if part is factory(actual) and expected is factory(allowed):
            stmt, reference = differing_node(part.body, expected.body)
            if stmt is not None or reference is not None:
                raise ServiceUnsupported("unsupported FastAPI factory statement", node=stmt or part)
        raise ServiceUnsupported("unsupported Native HTTP declaration", node=part)
    if expected is not None:
        raise ServiceUnsupported("unsupported module-level statements in Native HTTP service")
