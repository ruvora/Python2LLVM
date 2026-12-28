"""Summarize aligned server CPU, Rust stacks, GC events, and CPython phases."""

from __future__ import annotations

import argparse
from collections import Counter
from datetime import datetime, timezone
from decimal import Decimal
import json
from pathlib import Path
import re


SAMPLE = re.compile(r"^.*?\s+(?P<tid>\d+)\s+(?P<seconds>\d+\.\d+):\s+\d+ cpu-clock:")
FRAME = re.compile(r"^\s+[0-9a-f]+\s+(.*?)\s+\(([^()]+)\)\s*$")
SYMBOL_OFFSET = re.compile(r"\+0x[0-9a-f]+$")
GC = re.compile(r"(?:Heap>::collect(?:_if_allocated)?|Server>::collect_garbage)(?:\b|$)")
SYSCALL = re.compile(r"^\s*\d+\s+(\d+\.\d+)\s+(\w+)\(.*\s<(\d+\.\d+)>\s*$")


# Match the nearest relevant frame. Broad entries such as call_native or
# run_asgi enclose application code and must not stand in for their self-time.
PHASES = {
    "call_binding_frames_roots": re.compile(
        r"Signature>::(?:bind|validate)|prepare_native_invocation|BoundCall|frames::NativeCodeMetadata|"
        r"Heap>::(?:native_code|set_frame_code)|"
        r"\b(?:root_object|root|root_locked|pin_values|unroot|push_frame|pop_frame|enter_frame|leave_frame)\b|RootGuard|CallArgs"
    ),
    "attributes_dicts_types": re.compile(
        r"\b(?:get_attribute|get_attr_storage|lookup_type_attr|type_mro|type_of|is_subclass|"
        r"dict_get|dict_set|dict_index|dictionary_key_position|key_hash|get_attr|set_attr|class_lookup|"
        r"bind_method_descriptor|descriptor_get)\b|raw_entry|RawTable"
    ),
    "allocation_copy_drop": re.compile(
        r"__rust_(?:alloc|realloc|dealloc)|__libc_(?:malloc|free|calloc|realloc)|"
        r"\b(?:malloc|realloc|calloc|free|memcpy|memmove|memset|malloc_consolidate)\b|"
        r"RawVec|drop_in_place|alloc::alloc::|Heap>::allocate"
    ),
    "native_pydantic": re.compile(r"::pydantic_core::"),
    "native_sqlite": re.compile(r"::native_sqlite::|\bsqlite3[A-Za-z_]*\b|\brusqlite::"),
    "json": re.compile(r"::native_json::|::json::|serde_json::"),
    "generated_python": re.compile(r"\bcompat_(?:[a-z]+_)+\d"),
    "asgi_wsgi_bridge": re.compile(r"pyrustc_web_compat_server::(?:session|asgi|asgi_tasks|wsgi)::"),
    "transport_scheduler": re.compile(r"pyrustc_web_runtime::|\b(?:hyper|tokio|mio|socket2)::"),
    "other_runtime": re.compile(r"pyrustc_web_compat_runtime::"),
}


def stacks(path):
    stamp, tid, frames = None, None, []
    with path.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            if match := SAMPLE.match(line):
                if stamp is not None:
                    yield stamp, tid, frames
                stamp = int(Decimal(match["seconds"]) * 1_000_000_000)
                tid = int(match["tid"])
                frames = []
            elif stamp is not None and (match := FRAME.match(line)):
                frames.append((SYMBOL_OFFSET.sub("", match[1]), match[2]))
    if stamp is not None:
        yield stamp, tid, frames


def category(frames):
    if any(GC.search(symbol) for symbol, _ in frames):
        return "gc"
    for symbol, _ in frames:
        for name, expression in PHASES.items():
            if expression.search(symbol):
                return name
    return "unattributed"


def stack_summary(samples, trial, gc_intervals):
    start, finish = trial["measurement_monotonic_ns"]
    window = [(stamp, tid, frames) for stamp, tid, frames in samples if start <= stamp <= finish]
    if not window:
        raise ValueError("no CPU stacks overlap the exact client measurement window")
    selected = [frames for _, _, frames in window]
    epoch_offset = trial["measurement_realtime_ns"][0] - start
    gc_intervals = [(a - epoch_offset, b - epoch_offset) for a, b, _ in gc_intervals
                    if a <= trial["measurement_realtime_ns"][-1] and b >= trial["measurement_realtime_ns"][0]]
    # GC is synchronous on PID 1's main thread. This independent count helps
    # identify samples where an incomplete stack omits the collector frame.
    timed_gc = [(stamp, frames) for stamp, tid, frames in window
                if tid == 1 and any(a <= stamp <= b for a, b in gc_intervals)]
    classified = Counter(category(frames) for frames in selected)
    resolved_leaf = sum(bool(frames and frames[0][0] != "[unknown]") for frames in selected)
    # These landmarks may overlap. They expose call paths for fine analysis
    # without adding their inclusive shares to the exclusive estimates.
    landmarks = {name: sum(any(expression.search(symbol) for symbol, _ in frames) for frames in selected)
                 for name, expression in PHASES.items()}
    leaves = Counter(frames[0][0] for frames in selected if frames)
    gc_leaves = Counter(frames[0][0] for frames in selected if frames and category(frames) == "gc")
    cpu_per_request = trial["server"]["cpu_usage_usec"] / 1000 / trial["completed_requests"]
    return {"samples": len(selected), "resolved_leaf_samples": resolved_leaf,
            "samples_with_multiple_frames": sum(len(frames) > 1 for frames in selected),
            "exclusive_samples": dict(classified.most_common()), "overlapping_landmark_samples": landmarks,
            "gc_log_window_samples_on_main_thread": len(timed_gc),
            "gc_log_window_samples_with_collector_stack": sum(category(frames) == "gc" for _, frames in timed_gc),
            "estimated_cpu_ms_per_request": {name: count / len(selected) * cpu_per_request
                                             for name, count in classified.most_common()},
            "top_leaf_symbols": leaves.most_common(18), "top_gc_leaf_symbols": gc_leaves.most_common(10)}


def timestamp_ns(text):
    seconds, fraction = text.rstrip("Z").split(".")
    dt = datetime.strptime(seconds, "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)
    return int(dt.timestamp()) * 1_000_000_000 + int(fraction.ljust(9, "0"))


def gc_events(path):
    events = []
    with path.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            prefix, sep, payload = line.partition(" pyrustc_web_gc ")
            if sep:
                fields = dict(piece.split("=", 1) for piece in payload.split())
                if "elapsed_ms" in fields:
                    end = timestamp_ns(prefix)
                    start = end - int(Decimal(fields["elapsed_ms"]) * 1_000_000)
                    events.append((start, end, fields))
    return events


def gc_summary(events, trial):
    start, end = trial["measurement_realtime_ns"]
    metrics = {}
    for begin, finish, fields in events:
        overlap = min(end, finish) - max(start, begin)
        if overlap > 0:
            value = metrics.setdefault(fields["safepoint"], {"events": 0, "wall_ms": 0.0, "objects_reclaimed": 0})
            value["events"] += 1
            value["wall_ms"] += overlap / 1e6
            value["objects_reclaimed"] += int(fields["reclaimed"])
    return metrics


def timing(trial):
    server = trial["server"]
    requests = trial["completed_requests"]
    return {"rate": trial["offered_requests_per_second"], "verified": requests,
            "wall_seconds": trial["wall_seconds"], "latency_ms": trial["latency_ms"],
            "scheduler_lateness_p95_ms": trial["scheduler_lateness_ms"]["p95"],
            "server_cpu_ms_per_request": server["cpu_usage_usec"] / 1000 / requests,
            "server_user_cpu_ms_per_request": server["cpu_user_usec"] / 1000 / requests,
            "server_system_cpu_ms_per_request": server["cpu_system_usec"] / 1000 / requests,
            "server_cpu_throttled_seconds": server["cpu_throttled_usec"] / 1e6,
            "server_peak_rss_kib": server["peak_rss_kib"]}


def build_report(directory):
    raw = json.loads((directory / "results.json").read_bytes())
    if raw.get("passed") is not True:
        raise ValueError("all requested server profiles must finish")
    result = {key: value for key, value in raw.items() if key != "runs"}
    result["runs"] = []
    for run in raw["runs"]:
        entry = {k: run[k] for k in ("framework", "engine", "image", "image_id", "exit_code")}
        prefix = f"{run['framework']}-{run['engine']}"
        native = run["engine"] == "native"
        if native:
            samples = tuple(stacks(directory / run["native_stacks_file"]))
            collections = gc_events(directory / f"{prefix}.server.log")
        entry["workloads"] = {}
        for name, trials in run["workloads"].items():
            item = {kind: timing(trials[kind]) for kind in ("baseline", "profiled")}
            if native:
                item["native_stacks"] = stack_summary(samples, trials["profiled"], collections)
                item["gc_baseline"] = gc_summary(collections, trials["baseline"])
                item["gc_profiled"] = gc_summary(collections, trials["profiled"])
            else:
                profile = trials["cpython_profile"]
                item["cpython"] = {key: value for key, value in profile.items() if key != "functions"}
                item["cpython"]["top_functions"] = profile["functions"][:12]
            entry["workloads"][name] = item
        result["runs"].append(entry)
    return result


def sqlite_summary(directory):
    raw = json.loads((directory / "results.json").read_bytes())
    if raw.get("passed") is not True:
        raise ValueError("the SQLite file trace did not finish")
    summaries = {}
    for run in raw["runs"]:
        trial = run["workloads"]["orm"]["profiled"]
        start, finish = trial["measurement_realtime_ns"]
        counts = Counter()
        elapsed = Counter()
        with (directory / run["sqlite_syscalls_file"]).open(encoding="utf-8") as stream:
            for line in stream:
                if match := SYSCALL.match(line):
                    stamp = int(Decimal(match[1]) * 1_000_000_000)
                    if start <= stamp <= finish:
                        counts[match[2]] += 1
                        elapsed[match[2]] += float(match[3]) * 1000
        if not counts:
            raise ValueError("no matched SQLite file syscalls in the client measurement window")
        verified = trial["completed_requests"]
        summaries[run["engine"]] = {
            "image_id": run["image_id"], "verified": verified, "offered_rps": trial["offered_requests_per_second"],
            "counts": dict(counts), "elapsed_ms": dict(elapsed),
            "elapsed_ms_per_request": sum(elapsed.values()) / verified,
            "server_cpu_ms_per_request_under_strace": timing(trial)["server_cpu_ms_per_request"],
        }
    return summaries


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--sqlite-directory", type=Path, help="optional separate SQLite file syscall trace")
    args = parser.parse_args()
    report = build_report(args.directory)
    if args.sqlite_directory:
        report["django_sqlite_file_syscalls"] = sqlite_summary(args.sqlite_directory)
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    for run in report["runs"]:
        for case, details in run["workloads"].items():
            base = details["baseline"]
            profile = details.get("native_stacks", details.get("cpython"))
            print(run["framework"], run["engine"], case, round(base["server_cpu_ms_per_request"], 3),
                  round(base["latency_ms"]["p95"], 3), profile.get("exclusive_samples", profile.get("phases_self_thread_cpu_seconds")))


if __name__ == "__main__":
    main()
