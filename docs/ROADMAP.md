# Roadmap from v1.1.0

The first public release ships the V180-r1 compiler, its Debian 12 x86-64 installer, and examples for the supported Native and Hybrid profiles. The next goal is to make the supported subset easier to adopt and to extend it where real projects expose concrete gaps. [v1.0.0 release record](../archive/releases/v1.0.0/README.md)

## v1.1.0 design priorities

| Priority | Proposed work | Evidence for acceptance |
| --- | --- | --- |
| First-time use | Test installation, project setup, and deployment with developers using their own small projects. Improve the commands and diagnostics that cause real failures or confusion. | A clean Debian 12 checkout can follow the published guide to build and run a CLI program and the HTTP examples. Issue reports identify the file, feature, and profile involved. |
| Native FastAPI coverage | Collect small cases from independent apps. Identify the route, model, initialization, or lifecycle constraints that block compilation. Generalize one coherent pattern at a time. | A new case compiles within a documented contract. Normal, error, and cleanup behavior can be checked against the original application. |
| Reliable release checks | Add targeted checks around the project manifest, dependency lock, build cache, CLI packaging, and Native HTTP linkage. | A documented clean-build smoke test exercises `check`, `build`, installation, and an actual TCP response. |

These are design priorities. The v1.1.0 scope and any new compatibility guarantees will be set after the motivating cases have been reviewed. The [current compatibility guide](guides/compatibility.md) describes the available product today.

## Candidates for later releases

- Review explicit IPv4 binding for deployment using the [V181 candidate record](../archive/pre-1.0.0/experiments/v181-service-benchmarks.md). A new release decision must account for the unresolved p95 results and any affected regression checks.
- Expand package, language, and platform coverage when real applications justify the work and suitable tests exist.
- Publish an English edition alongside a versioned technical white paper.

The [original development roadmap](../archive/pre-1.0.0/development-plans/ROADMAP.md) records the earlier Rust-based compiler, validation plans, and development history.
