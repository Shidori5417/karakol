# Derleme aşaması
FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release -p karakol

# Çalışma aşaması: ssh kaynağı için OpenSSH istemcisi gerekir.
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates openssh-client \
    && rm -rf /var/lib/apt/lists/*

RUN groupadd --system --gid 10001 karakol \
    && useradd --system --uid 10001 --gid karakol --home-dir /home/karakol --create-home --shell /usr/sbin/nologin karakol \
    && mkdir -p /data /config \
    && chown karakol:karakol /data /config

COPY --from=build /src/target/release/karakol /usr/local/bin/karakol

WORKDIR /data
# /data: SQLite veritabanı + status çıktısı, /config: karakol.toml,
# /home/karakol/.ssh: ssh anahtarı ve known_hosts (salt okunur bağlayın; sahibi uid 10001, dizin 0700).
VOLUME ["/data", "/config"]
USER karakol
ENV RUST_LOG=karakol=info

ENTRYPOINT ["karakol", "-c", "/config/karakol.toml"]
CMD ["calistir"]
