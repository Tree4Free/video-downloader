# ---- frontend ----
FROM node:22-bookworm-slim AS frontend
WORKDIR /app/frontend
COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

# ---- backend ----
FROM rust:1-bookworm AS backend
WORKDIR /app/backend
COPY backend/Cargo.toml backend/Cargo.lock ./
# cache dependencies
RUN mkdir src && echo "fn main() {}" > src/main.rs && cargo build --release && rm -rf src
COPY backend/ ./
RUN touch src/main.rs && cargo build --release

# ---- runtime ----
FROM debian:bookworm-slim
# CA certificates for outgoing HTTPS requests of source scripts
COPY --from=backend /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
RUN useradd --system --uid 1000 --home /data app
WORKDIR /app
COPY --from=backend /app/backend/target/release/video-downloader /app/video-downloader
COPY --from=frontend /app/frontend/dist /app/static
COPY sources /app/example-sources
ENV DATA_DIR=/data \
    SOURCES_DIR=/data/sources \
    STATIC_DIR=/app/static \
    EXAMPLE_SOURCES_DIR=/app/example-sources \
    BIND=0.0.0.0:8080 \
    RUST_LOG=info,sqlx=warn
RUN mkdir -p /data && chown app /data
USER app
VOLUME ["/data"]
EXPOSE 8080
STOPSIGNAL SIGTERM
CMD ["/app/video-downloader"]
