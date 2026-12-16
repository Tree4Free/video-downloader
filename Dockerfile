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

# ---- yt-dlp ----
# The standalone release binary bundles its own Python, so the runtime image needs none.
FROM buildpack-deps:bookworm-curl AS ytdlp
ARG YTDLP_VERSION=2026.12.12
ARG TARGETARCH
RUN set -eu; \
    case "${TARGETARCH:-amd64}" in \
      amd64) file=yt-dlp_linux ;; \
      arm64) file=yt-dlp_linux_aarch64 ;; \
      *) echo "no standalone yt-dlp binary for ${TARGETARCH}" >&2; exit 1 ;; \
    esac; \
    base="https://github.com/yt-dlp/yt-dlp/releases/download/${YTDLP_VERSION}"; \
    curl -fsSL -o /tmp/yt-dlp "$base/$file"; \
    curl -fsSL -o /tmp/SHA2-256SUMS "$base/SHA2-256SUMS"; \
    sum="$(awk -v f="$file" '$2 == f { print $1 }' /tmp/SHA2-256SUMS)"; \
    test -n "$sum"; \
    echo "$sum  /tmp/yt-dlp" | sha256sum -c -; \
    install -m 755 /tmp/yt-dlp /yt-dlp

# ---- runtime ----
FROM debian:bookworm-slim
# CA certificates for outgoing HTTPS requests of source scripts
COPY --from=backend /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
RUN useradd --system --uid 1000 --home /data app
WORKDIR /app
# writable for every user, so "Update yt-dlp" in the settings can replace it even when the
# container runs as another uid (e.g. `user: "568:568"` in the compose file)
COPY --from=ytdlp --chmod=777 /yt-dlp /app/bin/yt-dlp
RUN chmod 777 /app/bin
COPY --from=backend /app/backend/target/release/video-downloader /app/video-downloader
COPY --from=frontend /app/frontend/dist /app/static
COPY sources /app/example-sources
# HOME also for uids without a passwd entry, so yt-dlp can keep its cache in /data/.cache
ENV HOME=/data \
    DATA_DIR=/data \
    SOURCES_DIR=/data/sources \
    STATIC_DIR=/app/static \
    EXAMPLE_SOURCES_DIR=/app/example-sources \
    YTDLP_PATH=/app/bin/yt-dlp \
    DOWNLOAD_DIR=/downloads \
    BIND=0.0.0.0:8080 \
    RUST_LOG=info,sqlx=warn
RUN mkdir -p /data /downloads && chown app /data /downloads
USER app
# /data: database, sources, cookies, thumbnails; /downloads: downloaded videos
VOLUME ["/data", "/downloads"]
EXPOSE 8080
STOPSIGNAL SIGTERM
CMD ["/app/video-downloader"]
