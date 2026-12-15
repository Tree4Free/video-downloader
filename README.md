# video-downloader

Aggregates videos from many sources into a single catalog. Every source is powered by a
[Rune](https://rune-rs.github.io/) script that knows how to page through a website or API;
the app runs those scripts, stores the results in SQLite and shows them in a responsive
React UI.

* **Backend:** Rust (axum, sqlx/SQLite, Rune)
* **Frontend:** React + Tailwind CSS, configuration forms generated with JSON Forms
* **Deployment:** single Docker image

## Features

* Scripted sources (`source.rn` + optional assets), hot reloaded, uploadable (`.rn`/`.zip`)
  and editable in the browser, with a "test fetch" dry run.
* Paging via script-defined cursors plus persisted per-source state.
* Manual single page fetches, update crawls (stop after N known pages / max pages / max
  video age), backfills and scheduled automatic updates.
* Ignore rules: ignored videos stay cataloged (so they count as known) but are hidden.
* Per-source configuration forms generated from the script's JSON schema.
* Run history with logs.
* Review workflow: every cataloged video starts as *to review*. Switch to **Select** mode, pick
  the videos you want and press **Schedule N, hide M others** — the selection goes to the
  **Download queue**, all other videos you have looked at are **hidden** (videos further down
  that were never loaded are left alone). Hidden videos can be listed and restored at any time,
  and every bulk action can be undone. Hidden/scheduled videos still count as known for crawls.
* Sectioned video list: after every N videos (default 250, configurable under **Settings**) the
  list starts a new section. Each section ends with a footer that either hides all of its videos
  as not intended for download, or schedules the videos selected in it for download and hides
  the rest. A checkbox extends either action to all previous sections. The **Hidden** tab is
  split into one section per upload day instead (when sorted by upload date).
* Thumbnails are proxied through the backend (`/api/videos/{id}/thumbnail`) with the source's
  user agent and a `Referer`, and cached on disk, so the browser never contacts the sources.

See [SCRIPTING.md](SCRIPTING.md) for the script API.

## Running with Docker

```bash
docker compose up -d --build
```

Open http://localhost:8080. Data (database + `sources/`) lives in `./data`. On first start
the example sources are copied into `data/sources`.

| env | default (Docker) | |
|---|---|---|
| `DATA_DIR` | `/data` | SQLite database location |
| `SOURCES_DIR` | `/data/sources` | source scripts |
| `EXAMPLE_SOURCES_DIR` | `/app/example-sources` | copied into an empty sources dir |
| `STATIC_DIR` | `/app/static` | built frontend |
| `BIND` | `0.0.0.0:8080` | |
| `THUMBNAIL_CACHE` | `true` | cache proxied thumbnails on disk (`false` = always fetch from the source) |
| `THUMBNAIL_CACHE_DIR` | `$DATA_DIR/thumbnails` | |

Prebuilt images are published by GitHub Actions to
`ghcr.io/<owner>/video-downloader` (`latest` = default branch, plus branch, `sha-…` and
`vX.Y.Z` tags).

## CI

`.github/workflows/ci.yml` runs on every push and pull request:

* **backend** — `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`
* **frontend** — `npm ci`, lint, type check + production build
* **docker** — builds the image (cached); pushes to GHCR except for pull requests

## Development

```bash
cd backend && EXAMPLE_SOURCES_DIR=../sources cargo run      # API on :8080
```

```bash
cd frontend && npm install && npm run dev                   # UI on :5173, proxies /api
```

```bash
cd backend && cargo test                                    # includes end-to-end crawls against a mock server
```

## Roadmap

Collecting and selecting are implemented; actually downloading the videos in the download queue
(status `scheduled`, e.g. via yt-dlp) is the next step.
