# https://just.systems

test *args:
    uvx maturin build --out target/wheels
    # Match maturin's explicit macOS target so Cargo can reuse its dependencies.
    @if [ "$(uname -s)" = Darwin ] && [ -z "${MACOSX_DEPLOYMENT_TARGET+x}" ]; then \
        export "$(rustc --print deployment-target)"; \
    fi; \
    if command -v cargo-nextest > /dev/null 2>&1; then \
        cargo nextest run {{args}}; \
    else \
        cargo test {{args}}; \
    fi
