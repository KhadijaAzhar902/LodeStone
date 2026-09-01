# Builds the server; the image holds only the binary.
FROM rust:1.101-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --locked -p lodestone-server \
    && strip target/release/lodestone

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --home-dir /data lodestone \
    && mkdir /data && chown lodestone /data
COPY --from=build /src/target/release/lodestone /usr/local/bin/lodestone
ENV LODESTONE_DATA_DIR=/data \
    LODESTONE_LISTEN=0.0.0.0:7700
USER lodestone
VOLUME /data
EXPOSE 7700
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s CMD ["lodestone", "healthcheck"]
ENTRYPOINT ["lodestone"]
