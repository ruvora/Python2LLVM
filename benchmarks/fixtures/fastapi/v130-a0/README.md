# FastAPI Calculator reference

The independent FastAPI Calculator application is a required v1.3.0 adoption gate. Use the original source at commit `75eabc9fb0bd2fa6d851c43dd690411072346854`. The project is MIT-licensed. Keep its source and license intact and add the Native project manifest separately when testing. [Pinned upstream source and license](https://github.com/bhagatpandey369/fastapi-calculator/tree/75eabc9fb0bd2fa6d851c43dd690411072346854)

The 13 TCP requests cover the root route, four arithmetic operations, zero division, invalid operator, validation failures, 404, 405, and the trailing-slash redirect. The response fixture records status, the raw UTF-8 body including empty bodies, and the `Allow`, `Content-Length`, `Content-Type`, and `Location` headers when present. The request host is `127.0.0.1:18080` in both arms so the full redirect location is comparable.

Two separate Uvicorn starts produced byte-identical captures in a disconnected Debian 12 container with CPython 3.14.8 and the existing SHA-256-pinned FastAPI dependencies. The capture also matched the earlier stored reference. [Dependency lock](../requirements-linux-amd64.txt)

| Input | SHA-256 |
| --- | --- |
| [Requests](requests.json) | `41c7d97a00800976240d61a0dac313cccfb98dc0a818491f5308070865f4abc7` |
| [Expected responses](expected.json) | `dc56f06042b1202c1b28c91213cb61865666b00cd4cc1d2c15fc66a0417d3283` |
| [Dependency lock](../requirements-linux-amd64.txt) | `a68ae2e49cfc5ba2826ec5d185e97b36f63d422e57f797db156e675f9cabd3ef` |

To recapture, install the locked requirements using `pip --require-hashes` in the reference environment and run `python -m uvicorn app.main:app --host 127.0.0.1 --port 18080 --lifespan on --no-access-log` from an exact source export. Copy the [existing capture script](../v120-a0/capture_tcp.py) and this fixture's `requests.json` to the same temporary directory, then run the script with `--expect` pointing to this fixture's `expected.json`. Use the same comparison against the Native TCP process when a1 can build it.

The official v1.2.0 Native installer rejects the Calculator on the mixed Float–Int comparison. [Recorded public CLI result](../../../../docs/benchmarks/evidence/v1.3.0/a0/v1.2.0-project-probes.json)
