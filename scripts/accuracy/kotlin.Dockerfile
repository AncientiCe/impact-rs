# Everything `measure.py` needs to measure Kotlin projects, and to build `impact` from this
# repository. See README.md.
FROM eclipse-temurin:21-jdk AS jdk

FROM rust:1.100-bookworm
RUN apt-get update \
    && apt-get install --yes --no-install-recommends python3 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=jdk /opt/java/openjdk /opt/java
ENV JAVA_HOME=/opt/java PATH="/opt/java/bin:${PATH}"
ARG VERSION=271.4960.0
RUN url="https://download.jetbrains.com/language-server/kotlin-server/${VERSION}" \
    && name="kotlin-server-${VERSION}.tar.gz" \
    && cd /tmp \
    && curl -fsSLO "$url/$name" -O "$url/$name.sha256" \
    && sha256sum --check "$name.sha256" \
    && mkdir /opt/kotlin-server \
    && tar -xzf "$name" -C /opt/kotlin-server --strip-components=1 \
    && rm "$name" "$name.sha256" \
    && ln -s /opt/kotlin-server/bin/intellij-server /usr/local/bin/kotlin-lsp
