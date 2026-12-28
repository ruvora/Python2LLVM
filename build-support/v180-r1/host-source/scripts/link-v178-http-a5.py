"""Link the verified A7-A route objects into one native HTTP executable."""

import argparse
import ast
from hashlib import sha256
import json
from pathlib import Path
import re
import subprocess


def identity(path):
    return sha256(path.read_bytes()).hexdigest()


def exports(path):
    lines = subprocess.check_output(["nm", "-g", "--defined-only", "--format=posix", path], text=True).splitlines()
    return {line.split()[0] for line in lines if line.strip()}


def unsupported_routes(source, out):
    tree = ast.parse(source.read_bytes())
    factory, = [fn for fn in tree.body if isinstance(fn, ast.FunctionDef) and fn.name == "create_app"]
    app, = [stmt.value for stmt in factory.body if isinstance(stmt, ast.Assign)
            and len(stmt.targets) == 1 and ast.unparse(stmt.targets[0]) == "app"]
    if not isinstance(app, ast.Call) or ast.unparse(app.func) != "FastAPI" or app.args or any(
        kw.arg not in {"title", "version", "lifespan"} for kw in app.keywords
    ):
        raise ValueError("Unsupported FastAPI documentation configuration")
    paths = ["/openapi.json", "/docs", "/docs/oauth2-redirect", "/redoc"]
    for expected in ("app.post", "app.websocket"):
        route, = [deco for fn in factory.body if isinstance(fn, ast.AsyncFunctionDef)
                  for deco in fn.decorator_list if isinstance(deco, ast.Call) and ast.unparse(deco.func) == expected
                  and (expected == "app.websocket" or any(
                      kw.arg == "operation_id" and isinstance(kw.value, ast.Constant) and kw.value.value == "upload"
                      for kw in deco.keywords))]
        path = ast.literal_eval(route.args[0])
        if not isinstance(path, str) or path in paths or not re.fullmatch(r"/[A-Za-z0-9/_-]+", path):
            raise ValueError("Unsupported dynamic route declaration")
        paths.append(path)
    globals_ = []
    spans = []
    for index, path in enumerate(paths):
        slot = f"@.pyr_a7a_unsupported_{index}"
        globals_.append(f'{slot} = private constant [{len(path)} x i8] c"{path}"')
        spans.append(f"{{ ptr, i64 }} {{ ptr {slot}, i64 {len(path)} }}")
    size = len(spans)
    globals_ += [
        f"@pyr_a7a_unsupported = constant [{size} x {{ ptr, i64 }}] [{', '.join(spans)}]",
        f"@pyr_a7a_unsupported_count = constant i64 {size}",
    ]
    ir = out / "unsupported.ll"
    obj = out / "unsupported.o"
    ir.write_text("\n".join(globals_) + "\n")
    subprocess.run(["opt-19", "-passes=verify", "-disable-output", ir], check=True)
    subprocess.run(["llc-19", "-relocation-model=pic", "-filetype=obj", ir, "-o", obj], check=True)
    return obj, paths


def support_objects(components):
    helpers = {}
    for component in components.values():
        for helper in sorted(component.glob("leaf.*.o")):
            previous = helpers.get(helper.name)
            if previous is None:
                helpers[helper.name] = helper
            elif identity(previous) != identity(helper):
                # The verified compiler's REF_ELEMENT_EXPORTS variant adds
                # entry points to the same reference-list implementation.
                if helper.name != "leaf.ref_list.o":
                    raise ValueError(f"Conflicting native helper {helper.name}")
                old, new = exports(previous), exports(helper)
                if old < new:
                    helpers[helper.name] = helper
                elif not new < old:
                    raise ValueError("Incompatible reference-list helper variants")
    return [helpers[name] for name in sorted(helpers)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    names = ("order", "context", "protected", "headers", "stream", "lookups", "lifetime")
    for part in names:
        parser.add_argument(f"--{part}", type=Path, required=True)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--sanitize-host", action="store_true")
    args = parser.parse_args()
    source = identity(args.source)
    inputs = {part: getattr(args, part) for part in names}
    objects = []
    compilers = set()
    for name, component in inputs.items():
        report = json.loads((component / "build.json").read_text())
        if report["source"] != source:
            raise ValueError(f"Different source identity in {name} component")
        compilers.add(report["compiler"])
        if name == "context":
            objects += [component / "app.o", component / "timer.o"]
        else:
            objects.append(component / "app-http.o")
    if len(compilers) != 1:
        raise ValueError("Route objects were built by different compilers")
    helpers = support_objects(inputs)
    args.out.mkdir(parents=True, exist_ok=False)
    unsupported, paths = unsupported_routes(args.source, args.out)
    objects.append(unsupported)
    app = args.out / "app"
    flags = ["-fsanitize=address,undefined", "-static-libasan", "-static-libubsan", "-no-pie"] if args.sanitize_host else []
    subprocess.run(["cc", "-Wl,--gc-sections", *flags, *objects, *helpers, args.host,
                    "-ldl", "-lpthread", "-lm", "-o", app], check=True)
    evidence = {"source": source, "compiler": compilers.pop(), "host": identity(args.host), "elf": identity(app),
                "unsupported_native_paths": paths,
                "objects": {str(path): identity(path) for path in objects + helpers}}
    (args.out / "build.json").write_text(json.dumps(evidence, indent=2) + "\n")


if __name__ == "__main__":
    main()
