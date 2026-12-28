"""Index source call sites for the compiler and runtime complexity audit."""

import argparse
from collections import Counter
import json
from pathlib import Path
import re


ROOT = Path(__file__).resolve().parents[1]
SOURCE_DIRS = ("compiler/src", "runtime/src", "web-compat-core/src", "web-compat-runtime/src",
               "web-compat-server/src", "web-runtime/src", "web-db/src")
PATTERNS = {
    "container_snapshot": r"\b(?:list_items|tuple_items|dict_items|set_items|dictionary_iteration|set_iteration)\s*\(",
    "clone": r"\.clone\s*\(|\.cloned\s*\(|\.to_vec\s*\(",
    "search": r"\.(?:position|rposition|find|contains|partition_point|binary_search)\s*\(",
    "attribute_lookup": r"\b(?:get_attribute|lookup_type_attr|descriptor_get|instance_slot_value)\s*\(",
    "lifetime_management": r"\b(?:root|root_object|pin_values|validate_handle|begin_frame|allocate)\s*\(",
    "dispatch": r"\b(?:call_value|bind_native_invocation|invoke_special|bind_live_defaults)\s*\(",
    "control_flow": r"\b(?:contextual_error|CapturedFlow::new|borrowed_frame|resume_coroutine|collect_if_allocated)\s*\(",
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    patterns = {category: re.compile(pattern) for category, pattern in PATTERNS.items()}
    files = sorted(path for directory in SOURCE_DIRS for path in (ROOT / directory).rglob("*.rs"))
    counts = Counter()
    sites = []
    for path in files:
        relative = path.relative_to(ROOT).as_posix()
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            source = line.strip()
            if source.startswith(("//", "/*")):
                continue
            categories = [category for category, pattern in patterns.items() if pattern.search(source)]
            if categories:
                counts.update(categories)
                sites.append({"path": relative, "line": number, "categories": categories, "source": source})
    report = {"scope": list(SOURCE_DIRS), "rust_files": len(files),
              "description": "Candidate source lines. A hit does not prove execution frequency, allocation or asymptotic cost.",
              "counts": dict(counts), "sites": sites}
    with args.output.open("x", encoding="utf-8", newline="\n") as output:
        json.dump(report, output, indent=2)
        output.write("\n")
    print(json.dumps({"rust_files": len(files), "counts": dict(counts)}))


if __name__ == "__main__":
    main()
