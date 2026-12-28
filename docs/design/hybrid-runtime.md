# Hybrid runtime

Hybrid is the compatibility profile for supported CLI programs that use selected dynamic Python behavior. Set `profile = "hybrid"` in the project configuration and use the Hybrid installation. The public CLI supports file entries and compatible `module:function` console entries. [Project configuration](../guides/getting-started.md#project-configuration)

| Stage | Responsibility |
| --- | --- |
| Module resolution | Load supported modules and, when configured, resolve dependencies from a locked local source inventory. |
| Compatibility code generation | Lower the selected project through the Rust compiler driver. |
| Runtime | Provide the compatible value, call, exception, module, and object operations used by the resulting executable. |

The installation supplies pinned Rust build inputs and the compatibility libraries. Keep the driver and the matching runtime inputs together when rebuilding or packaging an installation. [Import resolution](../../crates/compiler/src/compat_imports.rs) · [Code generation](../../crates/compiler/src/compat_codegen.rs) · [Compatibility runtime](../../crates/web-compat-runtime/) · [Packaged profile selection](../../tools/packaging/product.py)

The public Hybrid build supports CLI projects within the documented subset. The Native profile provides the verified FastAPI service path. Generic CPython extension modules and arbitrary package compatibility are outside the verified scope. [Compatibility guide](../guides/compatibility.md)
