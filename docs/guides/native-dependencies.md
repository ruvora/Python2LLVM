# Locked pure-Python sources for Native services

The v1.3.0-a1 compiler can build services against source-only packages already copied into the project. Add `dependencies.lockfile` to the project manifest. For each package, record its version, a project-relative source root, the packages it imports in `requires`, and the SHA-256 of each importable Python module. [Example project manifest](../../benchmarks/fixtures/fastapi/v130-static/pyrustc.toml) · [Example lockfile](../../benchmarks/fixtures/fastapi/v130-static/dependencies.lock.toml)

A module name is its absolute Python import name, even when its path starts with `vendor/`. A regular package initializer maps to `name/__init__.py` under the declared root. Lock the parent initializer and each imported child module. Keep import names distinct across the project and all declared source roots. A competing module, package, or namespace directory in another root can cause a collision even when its files are absent from the lockfile. Files under declared roots can also conflict with reserved standard-library or framework names. A package that imports a second locked package must list it in `requires`.

The compiler reads and verifies the locked files when running `check` or `build`. Both commands resolve imports from the project and the declared source roots. Module initializers must satisfy the same static declaration rules as project code. Direct calls can use acyclic, typed synchronous helpers with verified effects. Package downloads, ambient installations, native extensions, and dynamic package loading are outside this contract.

After a reviewed dependency edit, update its digest in the lockfile. A direct or transitive source change with its updated lock invalidates the build cache. A mismatch or an unsupported import is diagnosed before replacing a previously built ELF. [Integrated verification](../../benchmarks/fixtures/fastapi/check_v130_compatibility.py)

## Standard-library subset

The declaration analyzer resolves `typing.AsyncContextManager` and `contextlib.AbstractAsyncContextManager` in supported annotation positions, including imported aliases. Type names shadowed by project declarations retain their project meaning.

A generalized Native request can call the canonical `base64.b64encode` with one positional `bytes` argument. The result contains the standard alphabet and padding, with storage managed by the existing Native bytes ABI. This subset covers encoding with the default alphabet. It supports both direct imports and module attributes.
