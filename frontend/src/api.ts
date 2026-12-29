export interface CrawlSettings {
  schedule_enabled: boolean
  schedule_interval_minutes: number
  max_pages: number
  stop_after_known_pages: number
  max_video_age_days: number
  page_delay_ms: number
}

export interface SourceStats {
  source_id: string
  total: number
  ignored: number
  /** not ignored and not reviewed yet */
  new: number
  scheduled: number
  /** kept for later: neither downloaded nor hidden */
  later: number
  dismissed: number
  newest_published_at: string | null
  oldest_published_at: string | null
  last_cataloged_at: string | null
}

export type RunMode = 'manual' | 'update' | 'backfill'

export interface ActiveRun {
  run_id: number
  source_id: string
  mode: RunMode
  started_at: string
}

export interface Source {
  id: string
  name: string
  description: string
  version: string | null
  author: string | null
  homepage: string | null
  icon_url: string | null
  has_filter: boolean
  /** the script exports recommend(video, ctx) */
  has_recommend: boolean
  loaded: boolean
  error: string | null
  enabled: boolean
  settings: CrawlSettings
  last_run_at: string | null
  stats: SourceStats
  active_run: ActiveRun | null
}

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json }

export interface SourceDetail extends Source {
  config_schema?: Record<string, unknown>
  ui_schema?: Record<string, unknown> | null
  default_config?: Record<string, unknown>
  config: Record<string, unknown>
  state: Json
  resume_cursor: Json
  files?: string[]
}

export interface Video {
  id: number
  source_id: string
  external_id: string
  url: string
  title: string
  description: string | null
  /** main thumbnail, the first of `thumbnails` */
  thumbnail_url: string | null
  /** URLs of all thumbnails, main one first */
  thumbnails: string[]
  duration_seconds: number | null
  published_at: string | null
  author: string | null
  tags: string[]
  extra: Record<string, Json>
  ignored: boolean
  ignore_origin: 'script' | 'manual' | null
  ignore_reason: string | null
  first_seen_at: string
  last_seen_at: string
  status: VideoStatus
  status_changed_at: string | null
  /** recommended by the source script's recommend() hook */
  recommended: boolean
  /** key the recommended videos are grouped by (e.g. the uploader), null: not grouped */
  recommend_group: string | null
  recommend_reason: string | null
  /** state of the video's download job, null without one */
  download_status: DownloadStatus | null
}

export type VideoStatus = 'new' | 'scheduled' | 'later' | 'dismissed'
export type VideoView = 'review' | 'scheduled' | 'later' | 'dismissed' | 'ignored' | 'all'
export type StatusChanges = Partial<Record<VideoStatus, number[]>>

export interface VideoPage {
  items: Video[]
  total: number
  limit: number
  offset: number
}

export interface Run {
  id: number
  source_id: string
  mode: RunMode
  trigger: 'user' | 'schedule'
  status: 'running' | 'success' | 'error' | 'cancelled'
  started_at: string
  finished_at: string | null
  pages: number
  videos_seen: number
  videos_new: number
  videos_ignored: number
  newest_published_at: string | null
  stop_reason: string | null
  error: string | null
  log: string
}

export interface LogLine {
  at: string
  level: string
  message: string
}

export interface DryRunResult {
  ok: boolean
  error: string | null
  raw: Json
  videos: Array<Record<string, Json>>
  invalid: string[]
  next_cursor: Json
  state: Json
  logs: LogLine[]
  http_requests: number
}

/** Global application settings (see `/settings`). */
export interface AppSettings {
  /** the video list starts a new section after this many videos */
  video_section_size: number
  /** download scheduled videos with yt-dlp in the background */
  downloads_enabled: boolean
  /** downloads running at the same time */
  download_concurrency: number
  /** a failed download is retried until it failed this many times */
  download_max_attempts: number
  /** yt-dlp format selector, empty = best quality (yt-dlp's default) */
  download_format: string
  /** yt-dlp output template relative to the download directory, `{source}` = source id */
  download_output_template: string
  /** extra yt-dlp arguments, separated by whitespace */
  download_extra_args: string
}

export const SECTION_SIZE_MIN = 10
export const SECTION_SIZE_MAX = 5000
export const CONCURRENCY_MAX = 8
export const MAX_ATTEMPTS_MAX = 20
export const DEFAULT_APP_SETTINGS: AppSettings = {
  video_section_size: 250,
  downloads_enabled: true,
  download_concurrency: 1,
  download_max_attempts: 3,
  download_format: '',
  download_output_template: '{source}/%(title).150B [%(id)s].%(ext)s',
  download_extra_args: '',
}

export type DownloadStatus = 'queued' | 'downloading' | 'done' | 'failed'
export type DownloadFilter = 'active' | 'failed' | 'done' | 'all'

export interface Download {
  id: number
  video_id: number
  status: DownloadStatus
  attempts: number
  next_attempt_at: string | null
  downloaded_bytes: number | null
  total_bytes: number | null
  /** bytes per second */
  speed: number | null
  eta_seconds: number | null
  file_path: string | null
  error: string | null
  /** only filled when a single download is requested */
  log: string
  created_at: string
  started_at: string | null
  finished_at: string | null
  updated_at: string
  source_id: string
  title: string
  url: string
  thumbnail_url: string | null
  duration_seconds: number | null
  published_at: string | null
}

export interface DownloadCounts {
  queued: number
  downloading: number
  done: number
  failed: number
}

export interface DownloadPage {
  items: Download[]
  total: number
  limit: number
  offset: number
  counts: DownloadCounts
}

export interface DownloadTool {
  path: string
  version: string | null
  error: string | null
  download_dir: string
  /** why the download folder can't be used, null if it is writable */
  download_dir_error: string | null
}

/** A way to watch a video through the server, without downloading it. */
export interface StreamOption {
  kind: 'file' | 'hls'
  label: string
  url: string
}

export interface CookieInfo {
  exists: boolean
  size: number
  updated_at: string | null
}

/** The backend accepts at most this many ids per status request. */
const STATUS_CHUNK = 10_000

/** Optional schema files of a source, next to its script. */
export type SchemaFile = 'config.schema.json' | 'config.uischema.json'

export interface FormSchema {
  schema: Record<string, unknown>
  uischema: Record<string, unknown>
  default: Record<string, unknown>
}

export class ApiError extends Error {
  status: number
  constructor(status: number, message: string) {
    super(message)
    this.status = status
  }
}

async function request<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const init: RequestInit = { method, headers: {}, signal }
  if (body instanceof FormData) {
    init.body = body
  } else if (body !== undefined) {
    init.body = JSON.stringify(body)
    init.headers = { 'content-type': 'application/json' }
  }
  const res = await fetch(path, init)
  const text = await res.text()
  let data: unknown = null
  try {
    data = text ? JSON.parse(text) : null
  } catch {
    data = text
  }
  if (!res.ok) {
    const msg =
      data && typeof data === 'object' && 'error' in data ? String((data as { error: unknown }).error) : `HTTP ${res.status}`
    throw new ApiError(res.status, msg)
  }
  return data as T
}

const enc = encodeURIComponent

export interface VideoFilter {
  source?: string
  q?: string
  view?: VideoView
  sort?: 'published' | 'oldest' | 'cataloged' | 'changed' | 'title'
  /** only: just the recommended videos (ordered by group first), exclude: none of them */
  recommended?: 'only' | 'exclude'
  limit?: number
  offset?: number
}

export const api = {
  sources: () => request<Source[]>('GET', '/api/sources'),
  source: (id: string) => request<SourceDetail>('GET', `/api/sources/${enc(id)}`),
  reload: () => request<Source[]>('POST', '/api/sources/reload'),
  upload: (form: FormData) => request<SourceDetail>('POST', '/api/sources', form),
  renameSource: (id: string, newId: string) =>
    request<{ id: string; moved_download_dir: string | null; moved_files: number }>(
      'POST',
      `/api/sources/${enc(id)}/rename`,
      { id: newId },
    ),
  deleteSource: (id: string, purge: boolean) =>
    request<unknown>('DELETE', `/api/sources/${enc(id)}?purge=${purge ? 'true' : 'false'}`),
  saveConfig: (id: string, config: unknown) => request<SourceDetail>('PUT', `/api/sources/${enc(id)}/config`, config),
  saveSettings: (id: string, settings: unknown) =>
    request<SourceDetail>('PUT', `/api/sources/${enc(id)}/settings`, settings),
  setEnabled: (id: string, enabled: boolean) =>
    request<SourceDetail>('PUT', `/api/sources/${enc(id)}/enabled`, { enabled }),
  script: (id: string) => request<{ id: string; content: string }>('GET', `/api/sources/${enc(id)}/script`),
  saveScript: (id: string, content: string) =>
    request<SourceDetail>('PUT', `/api/sources/${enc(id)}/script`, { content }),
  schemas: (id: string) => request<Record<SchemaFile, string | null>>('GET', `/api/sources/${enc(id)}/schemas`),
  saveSchema: (id: string, name: SchemaFile, content: string) =>
    request<SourceDetail>('PUT', `/api/sources/${enc(id)}/schemas/${name}`, { content }),
  deleteSchema: (id: string, name: SchemaFile) =>
    request<SourceDetail>('DELETE', `/api/sources/${enc(id)}/schemas/${name}`),
  fetchOnce: (id: string, fromStart: boolean) =>
    request<Run>('POST', `/api/sources/${enc(id)}/fetch`, { from_start: fromStart }),
  crawl: (id: string, mode: 'update' | 'backfill') =>
    request<{ run_id: number }>('POST', `/api/sources/${enc(id)}/crawl`, { mode }),
  cancel: (id: string) => request<{ cancelled: boolean }>('POST', `/api/sources/${enc(id)}/cancel`),
  test: (id: string, cursor?: Json) =>
    request<DryRunResult>('POST', `/api/sources/${enc(id)}/test`, cursor === undefined ? {} : { cursor }),
  resetState: (id: string) => request<SourceDetail>('POST', `/api/sources/${enc(id)}/reset-state`),
  reapplyRecommendations: (id: string) =>
    request<{ checked: number; recommended: number; changed: number }>(
      'POST',
      `/api/sources/${enc(id)}/reapply-recommendations`,
    ),
  reapplyFilter: (id: string) =>
    request<{ checked: number; newly_ignored: number; newly_visible: number }>(
      'POST',
      `/api/sources/${enc(id)}/reapply-filter`,
    ),
  deleteVideos: (id: string) => request<{ deleted: number }>('DELETE', `/api/sources/${enc(id)}/videos`),
  settingsSchema: () => request<FormSchema>('GET', '/api/settings-schema'),
  videos: (f: VideoFilter) => {
    const p = new URLSearchParams()
    Object.entries(f).forEach(([k, v]) => {
      if (v !== undefined && v !== '') p.set(k, String(v))
    })
    return request<VideoPage>('GET', `/api/videos?${p}`)
  },
  setStatus: async (changes: StatusChanges) => {
    // split very large updates into several requests (each one is a transaction of its own)
    const entries = Object.entries(changes).flatMap(([status, ids]) => (ids ?? []).map((id) => [status, id] as const))
    let updated = 0
    for (let i = 0; i === 0 || i < entries.length; i += STATUS_CHUNK) {
      const chunk: StatusChanges = {}
      for (const [status, id] of entries.slice(i, i + STATUS_CHUNK)) (chunk[status as VideoStatus] ??= []).push(id)
      updated += (await request<{ updated: number }>('POST', '/api/videos/status', chunk)).updated
    }
    return { updated }
  },
  appSettings: () => request<AppSettings>('GET', '/api/settings'),
  saveAppSettings: (settings: Partial<AppSettings>) => request<AppSettings>('PUT', '/api/settings', settings),
  setIgnored: (id: number, ignored: boolean, reason?: string) =>
    request<Video>('PATCH', `/api/videos/${id}`, { ignored, reason }),
  /** Looks up the streams of a video, best first. `refresh`: don't reuse recently found ones. */
  openStream: (id: number, refresh: boolean, signal?: AbortSignal) =>
    request<{ streams: StreamOption[] }>('POST', `/api/videos/${id}/stream`, { refresh }, signal),
  downloads: (status: DownloadFilter, limit = 100, offset = 0) =>
    request<DownloadPage>('GET', `/api/downloads?status=${status}&limit=${limit}&offset=${offset}`),
  download: (id: number) => request<Download>('GET', `/api/downloads/${id}`),
  retryDownload: (id: number) => request<Download>('POST', `/api/downloads/${id}/retry`),
  retryFailedDownloads: () => request<{ queued: number }>('POST', '/api/downloads/retry-failed'),
  cancelDownload: (id: number) => request<{ cancelled: boolean }>('POST', `/api/downloads/${id}/cancel`),
  downloadTool: () => request<DownloadTool>('GET', '/api/downloads/tool'),
  updateDownloadTool: () => request<{ output: string; tool: DownloadTool }>('POST', '/api/downloads/tool/update'),
  cookies: (id: string) => request<CookieInfo>('GET', `/api/sources/${enc(id)}/cookies`),
  saveCookies: (id: string, content: string) =>
    request<CookieInfo>('PUT', `/api/sources/${enc(id)}/cookies`, { content }),
  deleteCookies: (id: string) => request<CookieInfo>('DELETE', `/api/sources/${enc(id)}/cookies`),
  runs: (source?: string, limit = 25) =>
    request<Run[]>('GET', `/api/runs?limit=${limit}${source ? `&source=${enc(source)}` : ''}`),
  run: (id: number) => request<Run>('GET', `/api/runs/${id}`),
}
