# Everything `measure.py` needs to measure C++ projects, and to build `impact` from this
# repository. See README.md.
FROM rust:1.100-trixie
RUN apt-get update \
    && apt-get install --yes --no-install-recommends clangd-19 cmake ninja-build python3 \
    && rm -rf /var/lib/apt/lists/* \
    && ln -s /usr/bin/clangd-19 /usr/local/bin/clangd
