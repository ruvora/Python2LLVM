"""Assert typed scope unwinding under distinct app/response/transport events."""
from pathlib import Path
import json
import subprocess
import sys


NORMAL = ["request:acquire", "function:acquire", "endpoint", "function:release",
          "response:publish-200", "response:body-accepted", "response:asgi-final",
          "request:release", "transport:socket-finished"]
REQUESTS = {
    0: NORMAL * 2,
    1: ["request:acquire", "function:acquire", "endpoint", "function:release",
        "request:release", "response:publish-409"],
    2: ["request:acquire", "function:acquire-failed", "request:release", "response:publish-503"],
    3: ["request:acquire", "function:acquire", "endpoint", "function:release",
        "request:release", "response:publish-418"],
    4: ["request:acquire", "function:acquire", "endpoint", "function:release",
        "response:publish-200", "response:body-accepted", "transport:cancelled",
        "request:release", "request:cancelled"],
    5: ["request:acquire", "function:acquire", "endpoint", "function:release",
        "request:release", "response:publish-502"],
    7: ["request:acquire-failed", "response:publish-503"],
}
CASES = {mode: ["lifespan:acquire", "app:start", *trace, "app:shutdown", "lifespan:release"]
         for mode, trace in REQUESTS.items()}
CASES[6] = ["app:startup-failed"]


def execute(command, mode):
    result = subprocess.run(command, input=f"{mode}\n", capture_output=True, text=True, timeout=5, check=True)
    assert result.stderr == "", result.stderr
    return result.stdout.splitlines()


def main():
    source, *binaries, out = map(Path, sys.argv[1:])
    assert binaries
    evidence = {}
    for mode, expected in CASES.items():
        assert execute([sys.executable, source], mode) == expected
        for binary in binaries:
            actual = execute([binary], mode)
            assert actual == expected, (mode, binary, actual, expected)
        evidence[str(mode)] = expected
    out.write_text(json.dumps({"verified_elfs": [str(binary) for binary in binaries], "event_traces": evidence},
                              indent=2) + "\n", encoding="utf-8")
    print(f"{len(CASES)} typed scope scenarios × {len(binaries)} Native ELF variants passed")


if __name__ == "__main__":
    main()
