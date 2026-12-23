# Everything `measure.py` needs to measure Swift projects, and to build `impact` from this
# repository. See README.md.
FROM rust:1.100-bookworm AS rust

FROM swift:6.4-bookworm
RUN apt-get update \
    && apt-get install --yes --no-install-recommends python3 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=rust /usr/local/cargo /usr/local/cargo
COPY --from=rust /usr/local/rustup /usr/local/rustup
ENV CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup PATH="/usr/local/cargo/bin:${PATH}"
