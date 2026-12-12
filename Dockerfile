FROM rust:1-bookworm AS build
RUN curl -fsSL -o /tmp/opus.tar.gz https://downloads.xiph.org/releases/opus/opus-1.5.2.tar.gz \
    && tar -xzf /tmp/opus.tar.gz -C /tmp \
    && cd /tmp/opus-1.5.2 \
    && ./configure --prefix=/usr/local \
    && make -j"$(nproc)" \
    && make install \
    && rm -rf /tmp/opus.tar.gz /tmp/opus-1.5.2
ENV PKG_CONFIG_PATH=/usr/local/lib/pkgconfig
WORKDIR /src
COPY Cargo.toml ./
COPY src ./src
RUN cargo build --release \
    && ldd /src/target/release/transcription-bot

FROM debian:bookworm-slim
COPY --from=build /src/target/release/transcription-bot /usr/local/bin/transcription-bot
COPY --from=build /usr/local/lib/libopus.so* /usr/local/lib/
ENV LD_LIBRARY_PATH=/usr/local/lib
ENTRYPOINT ["/usr/local/bin/transcription-bot"]
