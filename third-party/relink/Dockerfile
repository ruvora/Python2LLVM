FROM rust:bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85

RUN apt-get update \
    && apt-get install -y --no-install-recommends llvm-19-dev python3 \
    && rm -rf /var/lib/apt/lists/*
RUN rustup toolchain install nightly-2026-12-03 --profile minimal \
    --component rustc-dev --component llvm-tools-preview
