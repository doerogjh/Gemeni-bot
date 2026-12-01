# ---------- builder ----------
FROM rust:1-bookworm AS builder
WORKDIR /app

# Кешуємо компіляцію залежностей окремим шаром
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo "fn main() {}" > src/main.rs \
    && cargo build --release --locked \
    && rm -rf src target/release/.fingerprint/gemeni-bot* target/release/deps/gemeni_bot* target/release/gemeni-bot*

# Копіюємо вихідний код Rust та вбудований PWA інтерфейс і гарантовано перезбираємо бінарник
COPY src ./src
COPY web ./web
RUN touch src/main.rs && cargo build --release --locked && ls -lh target/release/gemeni-bot

# ---------- runtime ----------
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --shell /usr/sbin/nologin bot \
    && mkdir -p /data \
    && chown -R bot:bot /data

COPY --from=builder /app/target/release/gemeni-bot /usr/local/bin/gemeni-bot

USER bot
ENV PORT=8080
ENV DATA_DIR=/data
EXPOSE 8080

CMD ["gemeni-bot"]
