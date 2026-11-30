FROM rust:1.88-slim-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends libcurl4-openssl-dev libssl-dev pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
RUN cargo test --locked --release -j1 && cargo build --locked --release -j1

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends libcurl4 ca-certificates && rm -rf /var/lib/apt/lists/* && install -d -o 65534 -g 65534 /state
COPY --from=build /src/target/release/parking-telegram /usr/local/bin/
USER 65534:65534
ENTRYPOINT ["parking-telegram"]
