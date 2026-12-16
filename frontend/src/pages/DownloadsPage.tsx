import { useCallback, useEffect, useState } from 'react'
import { Link } from 'react-router-dom'
import { api, type Download, type DownloadFilter, type DownloadPage } from '../api'
import { CloseIcon, ExternalIcon, RefreshIcon, SourceIcon, Spinner, VideoIcon } from '../components/Icons'
import { dateTime, formatBytes, formatDuration, relativeTime } from '../format'
import { errorMessage, useApp } from '../state'

const FILTERS: Array<{ id: DownloadFilter; label: string; empty: string }> = [
  { id: 'active', label: 'Queue', empty: 'Nothing to download. Schedule videos in the video list to fill the queue.' },
  { id: 'failed', label: 'Failed', empty: 'No failed downloads.' },
  { id: 'done', label: 'Downloaded', empty: 'Nothing downloaded yet.' },
  { id: 'all', label: 'All', empty: 'No downloads yet.' },
]

const STATUS_STYLE: Record<Download['status'], { label: string; className: string }> = {
  queued: { label: 'Queued', className: 'bg-zinc-100 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-300' },
  downloading: { label: 'Downloading', className: 'bg-indigo-100 text-indigo-700 dark:bg-indigo-950 dark:text-indigo-300' },
  done: { label: 'Downloaded', className: 'bg-emerald-100 text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300' },
  failed: { label: 'Failed', className: 'bg-red-100 text-red-700 dark:bg-red-950 dark:text-red-300' },
}

function percent(d: Download): number | null {
  if (!d.total_bytes || d.downloaded_bytes === null) return null
  return Math.min(100, (d.downloaded_bytes / d.total_bytes) * 100)
}

function Progress({ d }: { d: Download }) {
  const pct = percent(d)
  const parts = [
    d.downloaded_bytes !== null ? `${formatBytes(d.downloaded_bytes)} of ${formatBytes(d.total_bytes)}` : 'starting…',
    d.speed ? `${formatBytes(d.speed)}/s` : null,
    d.eta_seconds !== null && d.eta_seconds > 0 ? `${formatDuration(d.eta_seconds)} left` : null,
  ].filter(Boolean)
  return (
    <div className="flex flex-col gap-1">
      <div className="h-1.5 overflow-hidden rounded-full bg-zinc-200 dark:bg-zinc-800">
        <div
          className={`h-full rounded-full bg-indigo-600 transition-[width] ${pct === null ? 'w-1/3 animate-pulse' : ''}`}
          style={pct === null ? undefined : { width: `${pct}%` }}
        />
      </div>
      <div className="text-xs text-zinc-500">
        {pct !== null && <span className="font-medium text-zinc-700 dark:text-zinc-300">{pct.toFixed(1)}% · </span>}
        {parts.join(' · ')}
      </div>
    </div>
  )
}

function LogView({ id }: { id: number }) {
  const [log, setLog] = useState<string | null>(null)
  useEffect(() => {
    api.download(id).then(
      (d) => setLog(d.log || '(no output)'),
      (e) => setLog(errorMessage(e)),
    )
  }, [id])
  return (
    <pre className="max-h-72 overflow-auto rounded-lg bg-zinc-950 p-3 font-mono text-xs whitespace-pre-wrap text-zinc-200">
      {log ?? 'Loading…'}
    </pre>
  )
}

function DownloadRow({ d, onChanged }: { d: Download; onChanged: () => void }) {
  const { sources, toast } = useApp()
  const source = sources.find((s) => s.id === d.source_id)
  const [busy, setBusy] = useState(false)
  const [showLog, setShowLog] = useState(false)
  const [imgFailed, setImgFailed] = useState(false)
  const style = STATUS_STYLE[d.status]

  const act = async (fn: () => Promise<unknown>, msg: string) => {
    setBusy(true)
    try {
      await fn()
      toast(msg, 'success')
      onChanged()
    } catch (e) {
      toast(errorMessage(e), 'error')
    } finally {
      setBusy(false)
    }
  }

  return (
    <li className="card flex flex-col gap-3 p-3">
      <div className="flex gap-3">
        <a
          href={d.url}
          target="_blank"
          rel="noreferrer"
          className="relative hidden aspect-video w-36 shrink-0 overflow-hidden rounded-md bg-zinc-200 sm:block dark:bg-zinc-800"
        >
          {d.thumbnail_url && !imgFailed ? (
            <img
              src={`/api/videos/${d.video_id}/thumbnail`}
              alt=""
              loading="lazy"
              onError={() => setImgFailed(true)}
              className="h-full w-full object-cover"
            />
          ) : (
            <div className="flex h-full items-center justify-center text-zinc-400">
              <VideoIcon width={28} height={28} />
            </div>
          )}
        </a>
        <div className="flex min-w-0 flex-1 flex-col gap-1.5">
          <div className="flex items-start gap-2">
            <a
              href={d.url}
              target="_blank"
              rel="noreferrer"
              className="line-clamp-2 min-w-0 flex-1 text-sm leading-snug font-medium hover:text-indigo-600 dark:hover:text-indigo-400"
              title={d.title}
            >
              {d.title || d.url}
            </a>
            <span className={`badge shrink-0 ${style.className}`}>{style.label}</span>
          </div>
          <div className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs text-zinc-500">
            {source && <SourceIcon url={source.icon_url} name={source.name} size={14} />}
            <span>{source?.name ?? d.source_id}</span>
            {d.attempts > 0 && (
              <>
                <span>·</span>
                <span>attempt {d.attempts}</span>
              </>
            )}
            <span>·</span>
            <span title={dateTime(d.finished_at ?? d.started_at ?? d.created_at)}>
              {d.status === 'done' || d.status === 'failed'
                ? `finished ${relativeTime(d.finished_at)}`
                : d.status === 'downloading'
                  ? `started ${relativeTime(d.started_at)}`
                  : `queued ${relativeTime(d.created_at)}`}
            </span>
          </div>
          {d.status === 'downloading' && <Progress d={d} />}
          {d.status === 'queued' && d.next_attempt_at && (
            <div className="text-xs text-amber-700 dark:text-amber-400">
              Retrying {relativeTime(d.next_attempt_at)}
              {d.error ? ` after: ${d.error}` : ''}
            </div>
          )}
          {d.status === 'failed' && d.error && (
            <div className="text-xs break-words text-red-600 dark:text-red-400">{d.error}</div>
          )}
          {d.status === 'done' && (
            <div className="text-xs break-all text-zinc-500" title={d.file_path ?? undefined}>
              {d.file_path ?? 'file name unknown'}
              {d.total_bytes ? ` · ${formatBytes(d.total_bytes)}` : ''}
            </div>
          )}
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {(d.status === 'failed' || d.status === 'done') && (
          <button
            className="btn"
            disabled={busy}
            onClick={() => act(() => api.retryDownload(d.id), d.status === 'done' ? 'Downloading again' : 'Queued again')}
          >
            <RefreshIcon width={15} height={15} /> {d.status === 'done' ? 'Download again' : 'Retry'}
          </button>
        )}
        {(d.status === 'queued' || d.status === 'downloading') && (
          <button className="btn" disabled={busy} onClick={() => act(() => api.cancelDownload(d.id), 'Download cancelled')}>
            <CloseIcon width={15} height={15} /> Cancel
          </button>
        )}
        <button className="btn" onClick={() => setShowLog((s) => !s)}>
          {showLog ? 'Hide output' : 'Show output'}
        </button>
        <a className="btn" href={d.url} target="_blank" rel="noreferrer">
          <ExternalIcon width={15} height={15} /> Page
        </a>
      </div>
      {showLog && <LogView key={`${d.id}-${d.status}-${d.attempts}`} id={d.id} />}
    </li>
  )
}

export function DownloadsPage() {
  const { appSettings, toast, refreshDownloadCounts } = useApp()
  const [filter, setFilter] = useState<DownloadFilter>('active')
  const [page, setPage] = useState<DownloadPage | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [limit, setLimit] = useState(100)

  const load = useCallback(async () => {
    try {
      setPage(await api.downloads(filter, limit))
      setError(null)
    } catch (e) {
      setError(errorMessage(e))
    }
  }, [filter, limit])

  const changed = () => {
    void load()
    void refreshDownloadCounts()
  }

  useEffect(() => {
    void load()
  }, [load])

  const active = (page?.counts.downloading ?? 0) + (page?.counts.queued ?? 0) > 0
  useEffect(() => {
    const t = setInterval(() => void load(), active ? 2000 : 10000)
    return () => clearInterval(t)
  }, [load, active])

  const counts = page?.counts
  const countOf = (f: DownloadFilter) =>
    !counts
      ? null
      : f === 'active'
        ? counts.queued + counts.downloading
        : f === 'failed'
          ? counts.failed
          : f === 'done'
            ? counts.done
            : counts.queued + counts.downloading + counts.failed + counts.done

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-3">
        <h1 className="text-xl font-semibold">Downloads</h1>
        {counts && (
          <span className="text-sm text-zinc-500">
            {counts.downloading} running · {counts.queued} waiting
          </span>
        )}
        {filter === 'failed' && (counts?.failed ?? 0) > 0 && (
          <button
            className="btn ml-auto"
            onClick={async () => {
              try {
                const r = await api.retryFailedDownloads()
                toast(`Queued ${r.queued} downloads again`, 'success')
                changed()
              } catch (e) {
                toast(errorMessage(e), 'error')
              }
            }}
          >
            <RefreshIcon width={15} height={15} /> Retry all failed
          </button>
        )}
      </div>

      {!appSettings.downloads_enabled && (
        <div className="card border-amber-300 bg-amber-50 p-3 text-sm text-amber-800 dark:border-amber-900 dark:bg-amber-950/40 dark:text-amber-300">
          Downloads are paused. Turn them on in <Link to="/settings" className="underline">Settings</Link>.
        </div>
      )}

      <div className="flex flex-wrap gap-1 border-b border-zinc-200 dark:border-zinc-800">
        {FILTERS.map((f) => {
          const n = countOf(f.id)
          return (
            <button
              key={f.id}
              onClick={() => setFilter(f.id)}
              className={`-mb-px border-b-2 px-3 py-2 text-sm ${
                filter === f.id
                  ? 'border-indigo-600 font-medium text-indigo-700 dark:text-indigo-300'
                  : 'border-transparent text-zinc-600 hover:text-zinc-900 dark:text-zinc-400 dark:hover:text-zinc-100'
              }`}
            >
              {f.label}
              {n ? <span className="ml-1.5 text-xs text-zinc-500">{n}</span> : null}
            </button>
          )
        })}
      </div>

      {error && <div className="card p-4 text-sm text-red-600">{error}</div>}
      {!page && !error && (
        <div className="flex items-center gap-2 text-sm text-zinc-500">
          <Spinner /> Loading…
        </div>
      )}
      {page && page.items.length === 0 && (
        <p className="text-sm text-zinc-500">{FILTERS.find((f) => f.id === filter)?.empty}</p>
      )}
      {page && page.items.length > 0 && (
        <ul className="flex flex-col gap-3">
          {page.items.map((d) => (
            <DownloadRow key={d.id} d={d} onChanged={changed} />
          ))}
        </ul>
      )}
      {page && page.total > page.items.length && (
        <div>
          <button className="btn" onClick={() => setLimit((l) => Math.min(l + 100, 500))} disabled={limit >= 500}>
            Show more ({page.total - page.items.length} more)
          </button>
        </div>
      )}
    </div>
  )
}
