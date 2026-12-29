# Writing video source scripts

A **video source** is a folder inside the sources directory (`/data/sources` in Docker):

```
sources/
  my-site/
    source.rn              # the Rune script (required)
    config.schema.json     # optional JSON schema for the configuration form
    config.uischema.json   # optional JSON Forms UI schema (layout)
    icon.svg               # optional, referenced from meta()
    ...                    # any other assets the script reads via assets::read()
```

The folder name is the source id (lowercase letters, digits, `-`, `_`). Sources are
picked up automatically (the directory is rescanned every 30 s, and before every run a
changed script is recompiled), can be uploaded as `.rn` / `.zip` in the UI, or written
directly in the UI's script editor. The source's **Script** tab edits `source.rn` as well as
`config.schema.json` and `config.uischema.json`, and can create or delete the two schema files. Scripts are written in [Rune](https://rune-rs.github.io/).

## Entry points

### `pub fn meta()` (optional)

Returns an object describing the source:

| key | meaning |
|---|---|
| `name`, `description`, `version`, `author`, `homepage` | shown in the UI |
| `icon` | path of an asset used as icon |
| `user_agent` | User-Agent for HTTP requests of this source |
| `config_schema` | JSON schema of the configuration (alternatively `config.schema.json`) |
| `ui_schema` | [JSON Forms](https://jsonforms.io) UI schema (alternatively `config.uischema.json`) |
| `default_config` | defaults (merged over the schema's `default` values) |

Tip: prefer the JSON files for schemas — Rune objects do not keep key order, and
`type`/`default` are Rune keywords that must be quoted (`"type": "string"`). If a schema file
exists, it takes precedence over the schema in `meta()`.

### `pub fn fetch(ctx)` (required)

Called **once per page**. `ctx` contains:

| key | meaning |
|---|---|
| `config` | the configuration (defaults merged with what was saved in the UI) |
| `cursor` | `None` for the first page, otherwise the `next_cursor` you returned |
| `state` | whatever you returned as `state` last time (persisted across runs) |
| `page` | index of the page within the current run (0 based) |
| `mode` | `manual`, `update`, `backfill`, `dry_run` |
| `last_run` | `#{ started_at, finished_at, newest_published_at, videos_new, pages, mode }` or `None` |
| `catalog` | `#{ count, newest_published_at, oldest_published_at, last_cataloged_at }` |
| `source_id`, `run_started_at` | |

Return (optionally wrapped in `Ok(..)`; `Err(..)` fails the run):

```rune
#{
    videos: [ /* video objects */ ],
    next_cursor: Some(...),   // None => no more pages
    state: #{ ... },          // optional, persisted
}
```

A video object:

| key | required | notes |
|---|---|---|
| `url` | yes | link to the video page |
| `id` | recommended | stable id, unique per source (defaults to `url`) |
| `title`, `description`, `author` | | |
| `thumbnail` | | image URL (the main thumbnail) |
| `thumbnails` | | vector of image URLs, see below |
| `duration` | | seconds, or a string like `"1:02:03"`, `"PT1M3S"` |
| `published_at` | | RFC 3339 / RFC 2822 / common formats / unix timestamp / `"3 days ago"` |
| `tags` | | vector of strings |
| `extra` | | object with any additional metadata |
| `ignored`, `ignore_reason` | | mark the video as ignored right away |

A video can have several thumbnails, e.g. preview frames. The video card then shows arrows to
flip through them:

```rune
#{
    url: "https://example.com/watch/1",
    title: "Example",
    thumbnails: [
        "https://example.com/1/cover.jpg",   // main thumbnail
        "https://example.com/1/frame-1.jpg",
        "https://example.com/1/frame-2.jpg",
    ],
}
```

The first one is the main thumbnail. It is shown initially and is the only one used in the
download queue. If `thumbnail` is set as well, it becomes the main one, followed by the
`thumbnails`. Duplicates and empty values are dropped. A crawl that sees the video again
replaces its thumbnails, unless the script returns none. The `video` passed to `should_ignore`
and `recommend` has both `thumbnail` and `thumbnails`.

### `pub fn should_ignore(video, ctx)` (optional)

Called for each video that is not already ignored. Return `false`/`None` to keep it, `true`
or a reason string to ignore it. Ignored videos are still cataloged (so crawls recognise them
as known) but hidden in the UI. After changing ignore-related configuration use
**Re-apply ignore rules** to re-evaluate the whole catalog. Videos hidden/shown manually in
the UI are never changed by the script.

### `pub fn recommend(video, ctx)` (optional)

Called for each video of a fetched page. Recommended videos are shown in a separate section above the
list to review, grouped by the key you return. Return:

| value | meaning |
|---|---|
| `false` / `None` / `""` | not recommended |
| `true` | recommended, without a group |
| a string | recommended, grouped by this key (e.g. `video.author`) |
| `#{ group, reason }` | recommended; both keys optional, `reason` is shown on the video card |
| `#{ recommend: false }` | not recommended |

Recommendations are always controlled by the script: every crawl that sees a video again
updates them. After changing recommendation-related configuration use **Re-apply recommendations**
to re-evaluate the whole catalog (`ctx.mode` is then `recommend`).

```rune
pub fn recommend(video, ctx) {
    for pattern in ctx.config.recommend_title_regexes {
        // (?i): case-insensitive
        if regex::is_match(`(?i)${pattern}`, video.title)? {
            return Ok(#{ group: video.author, reason: `title matches "${pattern}"` });
        }
    }
    Ok(None)
}
```

## Runs and thresholds

* **Fetch next page / first page** — exactly one `fetch` call (manual), continuing from the
  stored cursor or starting fresh.
* **Update crawl** — starts at the first page and calls `fetch` until `next_cursor` is
  `None`, *max pages* is reached, *N consecutive pages contained no new videos*, or a video
  older than *max video age* appears. Can run automatically on a schedule.
* **Backfill** — like update, but continues from the stored cursor and does not stop on
  known pages (use it to walk back into the history).

All `time` functions return RFC 3339 UTC strings (or `None` if the input could not be parsed).
`time::parse` (and `published_at` normalization) tries the fixed formats first and
falls back to `parse_human`.

## Using Rust crates

Scripts cannot import Rust crates themselves: Rune code can only call functions the app
registers. To make a crate available, add it to `backend/Cargo.toml` and expose a wrapper
function in `backend/src/script/modules.rs` (see `time::parse_human` for an example).

## `null` handling

JSON `null` values arrive as `None`; present values are passed as plain values (not
`Some(..)`). Use `match x { None => .., v => .. }`. Missing object keys raise an error
on field access — use `obj.get("key")` which returns an `Option`.

## Host API

All fallible functions return `Result`, so use `?`.

| module | functions |
|---|---|
| `http` | `get(url) -> String`, `get_json(url)`, `post_json(url, value)`, `request(#{ method, url, headers, query, body, json, form, timeout_secs }) -> #{ status, ok, url, headers, body }` (does not fail on non-2xx). Cookies persist during a run. |
| `html` | `query(html, css) -> [#{ tag, text, html, inner_html, attrs }]`, `query_first(html, css) -> Option`, `attrs(html, css, attr)`, `texts(html, css)`, `text(html)` |
| `xml` | `parse(text) -> node`, `find_all(text, name)`, `find(node, name)`, `child(node, name)`, `children(node, name)`, `child_text(node, name)`; node = `#{ name, namespace, attrs, text, children }` (local names) |
| `json` | `parse(s)`, `stringify(v)`, `stringify_pretty(v)` |
| `time` | `now()`, `now_unix()`, `from_unix(i)`, `unix(s)`, `parse(s)`, `parse_format(s, fmt)`, `parse_relative(s)`, `parse_human(s)` (natural language via [human-date-parser](https://crates.io/crates/human-date-parser), e.g. `"last friday at 19:45"`, `"in 3 days"`), `parse_duration(s)`, `format(s, fmt)`, `add_seconds(s, n)`, `age_days(s)` |
| `url` | `join(base, rel)`, `encode(s)`, `decode(s)`, `query_param(url, key)`, `set_query_param(url, key, value)`, `host(url)`, `path(url)` |
| `regex` | `is_match(p, t)`, `find(p, t)`, `find_all(p, t)`, `captures(p, t)`, `captures_all(p, t)`, `replace_all(p, t, rep)` |
| `assets` | `read(path)`, `read_json(path)`, `exists(path)` (relative to the source folder) |
| `log` | `debug/info/warn/error(msg)` — shown in the run log |
| `util` | `sleep_ms(ms)`, `is_cancelled()`, `to_string(v)`, `to_int(s)`, `trim(s)` |

Note: `select` is a Rune keyword, hence `html::query`.

## Examples

See `sources/` in this repository:

* `html-listing` — generic CSS-selector crawler (HTML parsing, assets, schema files)
* `peertube` — JSON API with offset cursor and persisted state
* `youtube-feed` — Atom/XML feeds, one channel per page, schema defined inline in `meta()`
