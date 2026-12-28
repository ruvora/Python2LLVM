"""Use the installed V180 CLI build path with disposable sanitizer instrumentation."""

from argparse import ArgumentParser
from pathlib import Path
import re
import runpy
import sys


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("installation", type=Path)
    parser.add_argument("project", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--order-allocation-fault", action="store_true")
    args = parser.parse_args()
    sys.path.insert(0, str(args.installation.resolve()))
    import cli
    import service

    tool = service.tool
    repo = Path(__file__).resolve().parents[2]
    fault_object = None
    if args.order_allocation_fault:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        fault_object = args.output.parent / "order-allocation-fault.o"
        tool("cc", "-fPIC", "-O2", "-c", repo / "benchmarks/web/v178_order_alloc_witness.c", "-o", fault_object)
        endpoint = runpy.run_path(str(repo / "scripts/build-v178-g04-same-storage.py"))["ENDPOINT"]

    def instrumented_object(path, text, optimization):
        if args.order_allocation_fault and path.parent.name == "order" and path.name == "guest.ll":
            match, = list(endpoint.finditer(text))
            before = match[0]
            allocation = "call ptr @malloc(i64 200)"
            assert before.count(allocation) == 1
            assert before.count("call void @pyr_native_list_retain") == 2
            modified = before.replace(allocation, "call ptr @pyr_g04_allocate(i64 200)")
            text = text[:match.start()] + modified + text[match.end():]
            text += "\ndeclare ptr @pyr_g04_allocate(i64)\n"
        text, functions = re.subn(r"^(define .+) \{$", r"\1 sanitize_address {", text, flags=re.MULTILINE)
        assert functions
        path.write_text(text, encoding="utf-8")
        instrumented = path.with_suffix(".asan.ll")
        tool("opt-19", "-passes=asan,verify", "-S", path, "-o", instrumented)
        obj = path.with_suffix(".o")
        tool("llc-19", f"-O{optimization}", "-relocation-model=pic", "-filetype=obj", instrumented, "-o", obj)
        return obj

    def sanitizer_tool(name, *options, phase=None):
        if phase == "service link failed":
            extra = (fault_object,) if fault_object is not None else ()
            options = ("-fsanitize=address,undefined", "-static-libasan", "-static-libubsan", "-no-pie",
                       *extra, *options)
        return tool(name, *options, phase=phase)

    service.object_from_ir = instrumented_object
    service.tool = sanitizer_tool
    sys.argv = ["pyrustc", "build", "--project", str(args.project), "-o", str(args.output)]
    return cli.main()


if __name__ == "__main__":
    sys.exit(main())
