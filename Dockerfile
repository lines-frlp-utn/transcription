FROM rust:1.99.1-bookworm@sha256:e6f2cff35d0f309acf8433b4f05878ed77092602c5065cc81801177da0bb3a9c AS toolchain
ARG OPUS_VERSION=1.5.2
ARG OPUS_SHA256=65c1d2f78b9f2fb20082c38cbe47c951ad5839345876e46941612ee87f9a7ce1
RUN find /etc/apt -type f \( -name '*.sources' -o -name 'sources.list' \) -exec sed -i 's|http://|https://|g' {} + \
    && apt-get update \
    && apt-get install -y --no-install-recommends cmake clang libclang-dev \
    && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL -o /tmp/opus.tar.gz "https://downloads.xiph.org/releases/opus/opus-${OPUS_VERSION}.tar.gz" \
    && echo "${OPUS_SHA256}  /tmp/opus.tar.gz" | sha256sum -c - \
    && tar -xzf /tmp/opus.tar.gz -C /tmp \
    && cd "/tmp/opus-${OPUS_VERSION}" \
    && ./configure --prefix=/usr/local \
    && make -j"$(nproc)" \
    && make install \
    && rm -rf /tmp/opus.tar.gz "/tmp/opus-${OPUS_VERSION}"
ENV PKG_CONFIG_PATH=/usr/local/lib/pkgconfig
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src

FROM toolchain AS build-bot
RUN cargo build --release --locked --bin transcription-bot

FROM toolchain AS build-transcribe
RUN cargo build --release --locked --bin transcribe --no-default-features --features transcribe

FROM toolchain AS build-turnero
RUN cargo build --release --locked --bin turnero --no-default-features --features turnero

FROM nvidia/cuda:12.8.1-devel-ubuntu24.04@sha256:520292dbb4f755fd360766059e62956e9379485d9e073bbd2f6e3c20c270ed66 AS build-transcribe-cuda
ARG CUDAARCHS=86
ENV CUDAARCHS=${CUDAARCHS} \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:${PATH} \
    LIBRARY_PATH=/usr/local/cuda/lib64/stubs
RUN find /etc/apt -type f \( -name '*.sources' -o -name 'sources.list' \) -exec sed -i 's|http://|https://|g' {} + \
    && apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates cmake clang libclang-dev \
    && rm -rf /var/lib/apt/lists/*
COPY --from=toolchain /usr/local/rustup /usr/local/rustup
COPY --from=toolchain /usr/local/cargo /usr/local/cargo
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked --bin transcribe --no-default-features --features cuda

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS runtime
RUN find /etc/apt -type f \( -name '*.sources' -o -name 'sources.list' \) -exec sed -i 's|http://|https://|g' {} + \
    && apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libgomp1 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home --shell /usr/sbin/nologin app \
    && mkdir -p /data/recordings /data/posted /cache \
    && chown -R app:app /data /cache
ENV RECORDINGS_DIR=/data/recordings \
    POSTED_DIR=/data/posted \
    XDG_CACHE_HOME=/cache
USER app

FROM runtime AS transcribe
COPY --from=build-transcribe /src/target/release/transcribe /usr/local/bin/transcribe
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s \
    CMD find "$POSTED_DIR/.heartbeat" -mmin -1 | grep -q .
ENTRYPOINT ["/usr/local/bin/transcribe"]
CMD ["watch"]

FROM runtime AS turnero
COPY --from=build-turnero /src/target/release/turnero /usr/local/bin/turnero
EXPOSE 8007
ENTRYPOINT ["/usr/local/bin/turnero"]

FROM runtime AS bot
COPY --from=build-bot /usr/local/lib/libopus.so* /usr/local/lib/
COPY --from=build-bot /src/target/release/transcription-bot /usr/local/bin/transcription-bot
ENV LD_LIBRARY_PATH=/usr/local/lib
ENTRYPOINT ["/usr/local/bin/transcription-bot"]

FROM nvidia/cuda:12.8.1-runtime-ubuntu24.04@sha256:ebef3c171eeef0298e4eb2e4be843105edf3b8b0ac45e0b43acee358e8046867 AS transcribe-cuda
RUN find /etc/apt -type f \( -name '*.sources' -o -name 'sources.list' \) -exec sed -i 's|http://|https://|g' {} + \
    && apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libgomp1 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home --shell /usr/sbin/nologin app \
    && mkdir -p /data/recordings /data/posted /cache \
    && chown -R app:app /data /cache
ENV RECORDINGS_DIR=/data/recordings \
    POSTED_DIR=/data/posted \
    XDG_CACHE_HOME=/cache
USER app
COPY --from=build-transcribe-cuda /src/target/release/transcribe /usr/local/bin/transcribe
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s \
    CMD find "$POSTED_DIR/.heartbeat" -mmin -1 | grep -q .
ENTRYPOINT ["/usr/local/bin/transcribe"]
CMD ["watch"]
