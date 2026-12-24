# Imagen para compilar Crewdeck. Debian 12: el binario funciona en Debian 12+ y Ubuntu 24.04+.
FROM rust:1-bookworm
RUN dpkg --add-architecture arm64 && apt-get update \
 && apt-get install -y --no-install-recommends gcc-aarch64-linux-gnu libc6-dev-arm64-cross rsync \
 && rm -rf /var/lib/apt/lists/* \
 && rustup target add aarch64-unknown-linux-gnu
ENV CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    CARGO_HOME=/cache/cargo CARGO_TARGET_DIR=/cache/target
WORKDIR /tmp
