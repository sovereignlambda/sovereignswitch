FROM rust:1.100.1-alpine AS build

WORKDIR /src
COPY . .

# Vendored dependencies and bundled TLS roots: the build needs no network.
ENV CARGO_NET_OFFLINE=true
RUN cargo build --release --locked --target x86_64-unknown-linux-musl

FROM gcr.io/distroless/static:nonroot

COPY --from=build /src/target/x86_64-unknown-linux-musl/release/sovereignswitch /sovereignswitch

USER nonroot
ENTRYPOINT ["/sovereignswitch"]