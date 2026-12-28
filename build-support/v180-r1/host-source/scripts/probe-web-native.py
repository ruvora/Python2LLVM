"""Pinned Pydantic oracle/native subset differential and original-source diagnostics."""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import importlib.metadata
import json
from pathlib import Path
import re
import struct
import subprocess
import sys
import tarfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "compat/web/pydantic-port"
WORK = ROOT / "target/web-compat"
SOURCE = WORK / "pydantic-core-source/pydantic_core-2.50.5"
ARCHIVE_SHA = "1e740886083ff95530d694e6a3f09ed914bcf92a496d16acd307c6c3484fc36d"


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def save(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2)+"\n", encoding="utf-8")


def source_analysis():
    archive = WORK / "sources/pydantic_core-2.50.5.tar.gz"
    assert sha(archive) == ARCHIVE_SHA
    if not SOURCE.exists():
        destination = SOURCE.parent.resolve()
        destination.mkdir(parents=True, exist_ok=True)
        with tarfile.open(archive) as tar:
            assert all((destination/member.name).resolve().is_relative_to(destination) for member in tar.getmembers())
            tar.extractall(destination, filter="data")
    cargo = tomllib.loads((SOURCE / "Cargo.toml").read_text())
    assert cargo["package"]["version"] == "2.50.5"
    files = []
    for path in sorted((SOURCE / "src").rglob("*.rs")):
        text = path.read_text(encoding="utf-8")
        matches = {name: len(re.findall(pattern, text)) for name, pattern in
                   {"PyO3Tokens": r"\bpyo3\b", "PyAnyTokens": r"\bPyAny\b", "PythonTokens": r"\bPython\b", "PyClassAttributes": r"#\[pyclass"}.items()}
        files.append(dict(Path=path.relative_to(SOURCE).as_posix(), Sha256=sha(path), Lines=len(text.splitlines()), **matches))
    license_path = OUT / "UPSTREAM-LICENSE"
    license_path.parent.mkdir(parents=True, exist_ok=True)
    license_path.write_bytes((SOURCE / "LICENSE").read_bytes())
    result = dict(SchemaVersion=1, Package="pydantic-core", Version="2.50.5", SourceArchiveSha256=ARCHIVE_SHA,
        Registry="https://pypi.org/pypi/pydantic-core/2.50.5/json", CargoTomlSha256=sha(SOURCE / "Cargo.toml"),
        PyO3Dependency=cargo["dependencies"]["pyo3"], CrateTypes=cargo["lib"]["crate-type"],
        License=dict(Identifier="MIT", Path=license_path.relative_to(ROOT).as_posix(), Sha256=sha(license_path)),
        SourceFiles=files,
        CouplingSummary=dict(RustFiles=len(files), FilesWithPyO3=sum(f["PyO3Tokens"] > 0 for f in files),
            FilesWithPyAny=sum(f["PyAnyTokens"] > 0 for f in files),
            Meaning="Static source occurrences, not dependency coverage, execution counts, or percentage ported"),
        Findings=["SchemaValidator stores Py<PyAny> schema/title and PyDict config; validate_python takes Python and Bound<PyAny> and returns Py<PyAny>.",
                  "SchemaSerializer.to_json accepts Python objects/context/include/exclude/callbacks and returns a Python object.",
                  "The rlib retains PyO3/Python object dependencies; direct linking does not remove CPython ABI requirements.",
                  "The native PoC adapts only constrained integer rule ordering and selected JSON-domain schema behavior; it is not an upstream-core replacement."],
        AdaptedReferences=[dict(Path="src/validators/int.rs", StartLine=133, EndLine=197,
            Purpose="Preserve multiple_of, le, lt, ge, gt first-error ordering using native BigInt instead of Python-bound Int/Input/PyAny"),
            dict(Path="src/validators/typed_dict.rs", StartLine=1, EndLine=125, Purpose="Reference for explicit field order/required/default/extra validation semantics; Python class/alias support remains blocked")],
        BlockedFeatures=["CPython/PyO3 object and exception ABI", "Python BaseModel/metaclass/descriptor/GC integration", "arbitrary Python callbacks or dynamic classes",
            "lax/coercing Python input types and custom mappings/attributes", "unions/recursive definitions/models/generics", "aliases/computed fields/custom core-schema generation",
            "datetime/decimal/UUID/URL/regex and other schema variants", "full serializer include/exclude/context/round-trip/options", "default factories and info callbacks",
            "FastAPI or Django original source native execution", "PEP 649/749 runtime annotations and arbitrary eval/exec"])
    save(OUT / "SOURCE_ANALYSIS.json", result)
    return result


def double_even(value):
    if value % 2:
        raise ValueError("must be even")
    return value*2


def int_tag(value):
    return f"n={value}"


CALLBACKS = {"double_even": double_even, "int_tag": int_tag}


def portable(value):
    if callable(value):
        name = next((name for name, function in CALLBACKS.items() if function is value), None)
        if name is None:
            return {"$unsupported_python_callable": getattr(value, "__qualname__", str(value))}
        return {"$native_callback": name}
    if isinstance(value, dict):
        return {k: portable(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [portable(v) for v in value]
    return value


def normalized_error(error):
    # JSON transport maps the upstream tuple location to a JSON array; no error
    # ordering, message, input, code or context fields are discarded.
    return {k: (list(value) if k == "loc" else
                {name: str(v) if isinstance(v, BaseException) else v for name, v in value.items()} if k == "ctx" else value)
            for k, value in error.items()}


def corpus():
    from pydantic_core import SchemaSerializer, SchemaValidator, ValidationError, core_schema as c
    assert importlib.metadata.version("pydantic-core") == "2.50.5"
    rows = []
    def add(name, schema, values, supported=True):
        validator, serializer = SchemaValidator(schema), SchemaSerializer(schema)
        for index, value in enumerate(values):
            try:
                validated = validator.validate_python(value)
                expected = dict(status="ok", value=validated, serialized=serializer.to_json(validated).decode())
            except ValidationError as error:
                expected = dict(status="validation-error", errors=[normalized_error(e) for e in error.errors(include_url=False)])
            rows.append(dict(id=f"{name}-{index}", schema=portable(schema), input=value,
                             native_expected="match" if supported else "unsupported-schema", oracle=expected))
    integer = c.int_schema(strict=True)
    string = c.str_schema(strict=True)
    boolean = c.bool_schema(strict=True)
    add("strict-int", integer, [0, 7, -(2**100), 2**100, True, 1.0, "7", None])
    add("int-constraints", c.int_schema(strict=True, multiple_of=3, le=12, lt=12, ge=0, gt=0), [3, 0, -3, 12, 15, 2])
    add("int-big-bound", c.int_schema(strict=True, ge=2**100), [2**100, 2**100-1])
    add("unicode-string", c.str_schema(strict=True, min_length=2, max_length=4), ["", "a", "한글", "a🇰🇷", "abcde", 7])
    add("strict-bool", boolean, [True, False, 1, "true", None])
    add("strict-list", c.list_schema(integer, strict=True), [[], [1, 2**100], ["bad", True], None, "abc"])
    add("nullable", c.nullable_schema(integer), [None, 2**100, "bad"])
    model = c.typed_dict_schema({
        "name": c.typed_dict_field(c.str_schema(strict=True, min_length=2)),
        "values": c.typed_dict_field(c.list_schema(integer, strict=True)),
        "enabled": c.typed_dict_field(c.with_default_schema(boolean, default=True), required=False),
        "note": c.typed_dict_field(c.nullable_schema(string), required=False),
    }, strict=True, extra_behavior="forbid")
    add("typed-dict", model, [{"name":"한글","values":[1,2**100]}, {"name":"ok","values":[],"note":None,"enabled":False},
        {}, {"name":"a","values":["bad",False],"extra":7}, None])
    callback = c.no_info_after_validator_function(double_even, c.int_schema(strict=True, ge=0))
    add("native-after", callback, [2, 2**100, 3, 2**100+1, -2])
    serialize = c.int_schema(strict=True, serialization=c.plain_serializer_function_ser_schema(int_tag, return_schema=c.str_schema()))
    add("native-serializer", serialize, [7, 2**100])
    nested = c.typed_dict_schema({"value": c.typed_dict_field(c.no_info_after_validator_function(double_even, integer,
        serialization=c.plain_serializer_function_ser_schema(int_tag, return_schema=c.str_schema())))}, strict=True, extra_behavior="forbid")
    add("nested-callback", nested, [{"value":4}, {"value":3}])
    add("unsupported-lax", c.int_schema(), ["7"], False)
    add("unsupported-union", c.union_schema([integer, string]), ["7"], False)
    add("unsupported-float", c.float_schema(strict=True), [1.5], False)
    add("unsupported-regex", c.str_schema(strict=True, pattern="^a"), ["abc"], False)
    add("unsupported-alias", c.typed_dict_schema({"x": c.typed_dict_field(integer, validation_alias="alias")}, strict=True), [{"alias":1}], False)
    add("unsupported-default-factory", c.typed_dict_schema({"x": c.typed_dict_field(c.with_default_schema(integer, default_factory=lambda: 7), required=False)}, strict=True), [{}], False)
    add("unsupported-info-callback", c.with_info_after_validator_function(lambda v, info: v, integer), [1], False)
    return rows


def pe_imports(path):
    data = path.read_bytes()
    if data[:2] != b"MZ":
        return []
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    assert data[pe:pe+4] == b"PE\0\0"
    sections, optional_size = struct.unpack_from("<H", data, pe+6)[0], struct.unpack_from("<H", data, pe+20)[0]
    optional = pe+24
    plus = struct.unpack_from("<H", data, optional)[0] == 0x20B
    import_rva = struct.unpack_from("<I", data, optional+(120 if plus else 104))[0]
    section_headers = optional+optional_size
    def offset(rva):
        for i in range(sections):
            base = section_headers+40*i
            vsize, va, rawsize, raw = struct.unpack_from("<IIII", data, base+8)
            if va <= rva < va+max(vsize, rawsize):
                return raw+rva-va
        raise ValueError(f"RVA not mapped: {rva}")
    libraries = []
    descriptor = offset(import_rva)
    while any(data[descriptor:descriptor+20]):
        name = offset(struct.unpack_from("<I", data, descriptor+12)[0])
        libraries.append(data[name:data.index(0, name)].decode("ascii"))
        descriptor += 20
    return libraries


def compiler_probe(compiler):
    compiler_hash = sha(compiler)
    records = []
    for source in (ROOT / "compat/web/apps/fastapi_reference/app.py", ROOT / "compat/web/apps/django_reference/reference_project/asgi.py"):
        before = sha(source)
        command = [str(compiler), "check", str(source)]
        try:
            process = subprocess.run(command, text=True, encoding="utf-8", errors="replace", capture_output=True, cwd=ROOT, timeout=120)
            result = dict(ExitCode=process.returncode, Stdout=process.stdout, Stderr=process.stderr,
                          FrontendOrCheckAccepted=process.returncode == 0, NativeFrameworkExecutionDemonstrated=False)
        except subprocess.TimeoutExpired as error:
            result = dict(Timeout=True, Stdout=str(error.stdout), Stderr=str(error.stderr), NativeFrameworkExecutionDemonstrated=False)
        assert sha(source) == before
        records.append(dict(Source=source.relative_to(ROOT).as_posix(), SourceSha256=before, Command=command, **result))
    assert sha(compiler) == compiler_hash, "Compiler changed during the frozen diagnostic probe"
    return dict(Compiler=str(compiler), CompilerSha256=compiler_hash, OriginalSourcesUnchanged=True, Cases=records,
        Interpretation="A source check is not a linked native server or framework support; diagnostic failures stay visible.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core-exe", type=Path, help="Already built independent Rust core PoC; this script never builds it")
    parser.add_argument("--compiler", type=Path, help="Frozen pyrustc CLI for unchanged original-source checks")
    parser.add_argument("--compiler-frozen", action="store_true", help="Explicit caller assurance that root has frozen this compiler")
    args = parser.parse_args()
    if args.compiler and not args.compiler_frozen:
        raise SystemExit("Wait for root's compiler freeze, then supply --compiler-frozen")
    source = source_analysis()
    rows = corpus()
    save(OUT / "corpus.json", rows)
    result = dict(SchemaVersion=1, GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),
        PydanticCoreVersion="2.50.5", SourceArchiveSha256=ARCHIVE_SHA, SourceAnalysisSha256=sha(OUT / "SOURCE_ANALYSIS.json"),
        CorpusSha256=sha(OUT / "corpus.json"), NativeFrameworkSupportDemonstrated=False,
        RustSourceFiles=[dict(Path=path.relative_to(ROOT).as_posix(), Sha256=sha(path))
                         for path in sorted((ROOT / "web-compat-core").rglob("*")) if path.is_file()],
        CargoLockSha256=sha(ROOT / "Cargo.lock"), RustToolchainSha256=sha(ROOT / "rust-toolchain.toml"),
        ProbeScriptSha256=sha(__file__),
        NativeCoreStatus="pending", Scope="JSON-domain CoreSchema subset PoC; not the original whole Pydantic core port", Cases=[])
    if args.core_exe:
        exe = args.core_exe.resolve()
        imports = pe_imports(exe)
        assert not any("python" in name.lower() for name in imports), imports
        request = "".join(json.dumps({"schema":r["schema"], "input":r["input"]}, ensure_ascii=False)+"\n" for r in rows)
        process = subprocess.run([str(exe)], input=request, text=True, encoding="utf-8", capture_output=True, timeout=60, check=True)
        responses = [json.loads(line) for line in process.stdout.splitlines()]
        assert len(responses) == len(rows), (len(responses), len(rows), process.stderr)
        for row, response in zip(rows, responses):
            passed = response == row["oracle"] if row["native_expected"] == "match" else response["status"] == "unsupported-schema"
            result["Cases"].append(dict(Id=row["id"], Expected=row["native_expected"], Passed=passed, Oracle=row["oracle"], Native=response))
        result.update(NativeCoreStatus="subset-differential-pass" if all(c["Passed"] for c in result["Cases"]) else "failed",
            NativeBinary=str(exe), NativeBinarySha256=sha(exe), NativePEImports=imports,
            SupportedCases=sum(r["native_expected"] == "match" for r in rows), UnsupportedCases=sum(r["native_expected"] != "match" for r in rows),
            Passed=sum(c["Passed"] for c in result["Cases"]), Failed=sum(not c["Passed"] for c in result["Cases"]),
            NativeProcessCommand=[str(exe)], NativeCoreEmbedsOrLaunchesCPython=False,
            Boundary="CPython creates the oracle and JSON corpus only; the spawned Rust binary has no Python API or subprocess path.")
    if args.compiler:
        result["OriginalFrameworkNativeProbe"] = compiler_probe(args.compiler.resolve())
    save(OUT / "probe-result.json", result)
    print(json.dumps({k:result[k] for k in ("NativeCoreStatus", "NativeFrameworkSupportDemonstrated", "Passed", "Failed") if k in result}))
    print(f"Analyzed {source['CouplingSummary']['RustFiles']} Rust source files; {len(rows)} reference cases")
    for case in result["Cases"]:
        if not case["Passed"]:
            print(json.dumps(case, ensure_ascii=False))
    raise SystemExit(bool(result.get("Failed", 0)))


if __name__ == "__main__":
    main()
