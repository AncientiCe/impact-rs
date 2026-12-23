# Everything `measure.py` needs to measure Go projects, and to build `impact` from this
# repository. See README.md.
FROM golang:1.27.5-bookworm AS go
RUN GOBIN=/usr/local/bin go install golang.org/x/tools/gopls@v0.25.0

FROM rust:1.100-bookworm
RUN apt-get update \
    && apt-get install --yes --no-install-recommends python3 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=go /usr/local/go /usr/local/go
COPY --from=go /usr/local/bin/gopls /usr/local/bin/gopls
ENV PATH="/usr/local/go/bin:${PATH}" GOTOOLCHAIN=local
