# video-downloader

Aggregates videos from many sources into a single catalog. Every source is powered by a
[Rune](https://rune-rs.github.io/) script that knows how to page through a website or API;
the app runs those scripts, stores the results in SQLite and shows them in a responsive
React UI.

* **Backend:** Rust (axum, sqlx/SQLite, Rune)
* **Frontend:** React + Tailwind CSS, configuration forms generated with JSON Forms
* **Downloader:** [yt-dlp](https://github.com/yt-dlp/yt-dlp) standalone binary (bundles its own Python)
* **Deployment:** single Docker image

## Features

* Scripted sources (`source.rn` + optional assets), hot reloaded, uploadable (`.rn`/`.zip`)
  and editable in the browser, with a "test fetch" dry run.
* Paging via script-defined cursors plus persisted per-source state.
* Manual single page fetches, update crawls (stop after N known pages / max pages / max
  video age), backfills and scheduled automatic updates.
* Ignore rules: ignored videos stay cataloged (so they count as known) but are hidden.
* Per-source configuration forms generated from the script's JSON schema. The schema files
  (`config.schema.json`, `config.uischema.json`) can be edited, created and deleted in the source's **Script** tab.
* Run history with logs.
* Review workflow: every cataloged video starts as *to review*. Switch to **Select** mode, pick
  the videos you want and press **Schedule N, hide M others** — the selection goes to the
  **Download queue**, all other videos you have looked at are **hidden** (videos further down
  that were never loaded are left alone). Hidden videos can be listed and restored at any time,
  and every bulk action can be undone. Hidden/scheduled videos still count as known for crawls.
* **Watch later:** mark a video (clock button on its card, or **Watch later** in Select mode) to keep
  it for later: it is neither downloaded nor hidden, leaves the review list and is listed under
  **Watch later**. **Watch later N, hide M others** keeps the selection for later and hides all other
  videos you have looked at. "Schedule N, hide M others" and a section footer's **Hide all** leave these
  videos alone (except in the Watch later list itself). They still count as known for crawls.
* **Watching without downloading:** clicking a video card opens a player that streams the video through
  the server (in **Select** mode, where a click selects the video, use the play button on the thumbnail).
  yt-dlp looks up the stream (with the source's user agent, cookies and the extra yt-dlp arguments from
  **Settings**), and the backend passes it on to the browser: nothing is written to disk, the browser
  never contacts the site, and the video's review status doesn't change. Playback starts when you press
  play. The **Page** button in the player opens the video's page on its site. Scheduling the download,
  keeping the video for later or hiding it are separate buttons in the player; in **Select** mode the
  player offers to select the video instead. Single files with video and audio (with seeking) and HLS
  streams are supported, with a choice of qualities if the site offers several. Nothing is converted, so
  the browser must support the codecs, and qualities a site only offers as separate video and audio files
  (DASH) can't be watched this way.
* **Recommendations:** a source can recommend videos (e.g. by matching their title against regular
  expressions) with an optional group key such as the uploader. In **To review**, recommended videos
  are listed in a separate, collapsible section above all other videos, one group per key, and each
  group has its own footer to hide all of its videos or schedule the selected ones (or keep them for
  later) and hide the rest.
  The example sources offer this as configuration (**Recommend videos whose title matches**, grouped by
  uploader, by matching pattern or not at all); after changing the rules, **Re-apply recommendations**
  on the source's **Configure** page updates the whole catalog.
* Sectioned video list: after every N videos (default 250, configurable under **Settings**) the
  list starts a new section. Each section ends with a footer that either hides all of its videos
  as not intended for download, or schedules the videos selected in it for download (or keeps
  them for **Watch later**) and hides the rest. The last section gets its footer too, even when it holds fewer than N videos
  (including a list shorter than one section). A checkbox extends either action to all previous sections. The **Hidden** tab is
  split into one section per upload day instead (when sorted by upload date).
* **Downloads:** every video scheduled for download is downloaded in the background with
  [yt-dlp](https://github.com/yt-dlp/yt-dlp), in the best available quality by default (HD over SD).
  The **Downloads** page shows the queue with progress, failed downloads with yt-dlp's output, and
  finished files. Failed downloads are retried automatically (after 1, 4, 16, then every 60 minutes,
  up to a configurable number of attempts) and can be retried or cancelled by hand. Taking a video
  out of the download queue also stops its download. Parallel downloads, the file name template,
  the format selector and extra yt-dlp arguments are set under **Settings**, where yt-dlp can also be
  updated. Sites that only serve HD to logged-in users: store a `cookies.txt` export of a logged-in
  browser on the source's **Configure** page.
* **Renaming a source:** the source id (its folder name under `sources/`) can be changed with
  **Rename source** on the source's **Configure** page. Its settings, cataloged videos (with their
  review status), run history, cookies, cached thumbnails and downloaded files move to the new id;
  the `<source id>` folder in the download folder is renamed and the stored file paths are updated.
  Renaming is refused while a crawl or a download of the source is running. The display name is
  the `name` in the script's `meta()` and can be changed by editing the script.
* A source can provide several thumbnails per video; flip through them with the arrows on the video card.
* Thumbnails are proxied through the backend (`/api/videos/{id}/thumbnail?index=0`) with the source's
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
| `DOWNLOAD_DIR` | `/downloads` | where downloaded videos are written (its own volume) |
| `COOKIES_DIR` | `$DATA_DIR/cookies` | per-source `cookies.txt` files used for downloads |
| `YTDLP_PATH` | `/app/bin/yt-dlp` | yt-dlp executable (`yt-dlp` from `PATH` outside Docker) |
| `THUMBNAIL_CACHE` | `true` | cache proxied thumbnails on disk (`false` = always fetch from the source) |
| `THUMBNAIL_CACHE_DIR` | `$DATA_DIR/thumbnails` | |

### Download folder

Downloaded videos go to `/downloads`, a volume of its own, so they can live on a different disk
or share than the database. `docker-compose.yml` bind mounts `./downloads` there; point it at any
host folder, e.g. `- /mnt/media/videos:/downloads`. Files are organized by the file name template
under **Settings** (default `<source id>/<title> [<id>].<ext>`).

The server runs as uid `1000` inside the container by default, so the host folders must be
writable by that user. Create them before the first start (Docker would otherwise create them owned
by root) and hand them over, e.g. `mkdir -p data downloads && sudo chown 1000 data downloads`.

To run as another user, e.g. the TrueNAS `apps` user, set `user: "568:568"` in the compose file
(or your own ids from `id -u` and `id -g`) and give `./data` and the downloads folder to that user:
`sudo chown -R 568:568 data downloads`. The image works with any uid: `HOME` points to `/data`, and
the bundled yt-dlp can be updated from **Settings** whoever runs it. If the download folder isn't
writable, **Settings** shows an error and downloads fail with a message saying so. A different
path inside the container can be set with `DOWNLOAD_DIR`.

Upgrading from a version before the separate volume: earlier downloads stay in
`./data/downloads`; move them to the new folder if you want them in one place.

The image pins a yt-dlp release (build argument
`YTDLP_VERSION`, verified against the release's `SHA2-256SUMS`) for `amd64` and `arm64`. ffmpeg is
not included: sites that serve a single file per quality (like KVS / ktplayer sites) don't need it,
but sites with separate video and audio streams fall back to the best single-file format.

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
