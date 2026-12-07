import { useCallback, useEffect, useRef, useState } from 'react'
import { api, type Video, type VideoFilter } from '../api'
import { formatDuration, relativeTime, dateTime } from '../format'
import { errorMessage, useApp } from '../state'
import { EyeIcon, EyeOffIcon, SearchIcon, SourceIcon, Spinner, VideoIcon } from './Icons'

const PAGE = 48

/** Short hash of the thumbnail URL: busts the browser cache when a source changes it. */
function urlHash(s: string): string {
  let h = 0
  for (let i = 0; i < s.length; i++) h = (Math.imul(h, 31) + s.charCodeAt(i)) | 0
  return (h >>> 0).toString(36)
}

function VideoCard({ video, onChange }: { video: Video; onChange: (v: Video) => void }) {
  const { sources, toast } = useApp()
  const source = sources.find((s) => s.id === video.source_id)
  const [busy, setBusy] = useState(false)
  const [imgFailed, setImgFailed] = useState(false)
  const duration = formatDuration(video.duration_seconds)

  const toggleIgnore = async () => {
    setBusy(true)
    try {
      onChange(await api.setIgnored(video.id, !video.ignored, video.ignored ? undefined : 'hidden manually'))
    } catch (e) {
      toast(errorMessage(e), 'error')
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className={`group flex flex-col overflow-hidden card ${video.ignored ? 'opacity-60' : ''}`}>
      <a href={video.url} target="_blank" rel="noreferrer" className="relative block aspect-video bg-zinc-200 dark:bg-zinc-800">
        {video.thumbnail_url && !imgFailed ? (
          <img
            // proxied through the backend, which fetches and caches the source's thumbnail
            src={`/api/videos/${video.id}/thumbnail?v=${urlHash(video.thumbnail_url)}`}
            alt=""
            loading="lazy"
            onError={() => setImgFailed(true)}
            className="h-full w-full object-cover"
          />
        ) : (
          <div className="flex h-full items-center justify-center text-zinc-400">
            <VideoIcon width={36} height={36} />
          </div>
        )}
        {duration && (
          <span className="absolute right-1.5 bottom-1.5 rounded bg-black/80 px-1.5 py-0.5 font-mono text-xs text-white">
            {duration}
          </span>
        )}
      </a>
      <div className="flex flex-1 flex-col gap-1.5 p-3">
        <a
          href={video.url}
          target="_blank"
          rel="noreferrer"
          className="line-clamp-2 text-sm leading-snug font-medium hover:text-indigo-600 dark:hover:text-indigo-400"
          title={video.title}
        >
          {video.title}
        </a>
        <div className="mt-auto flex items-center gap-1.5 text-xs text-zinc-500">
          {source && <SourceIcon url={source.icon_url} name={source.name} size={14} />}
          <span className="truncate">{video.author || source?.name || video.source_id}</span>
          <span>·</span>
          <span className="shrink-0" title={`published ${dateTime(video.published_at)}\ncataloged ${dateTime(video.first_seen_at)}`}>
            {relativeTime(video.published_at || video.first_seen_at)}
          </span>
          <button
            onClick={toggleIgnore}
            disabled={busy}
            title={video.ignored ? 'Show video again' : 'Hide video'}
            className="ml-auto shrink-0 rounded p-1 text-zinc-400 hover:bg-zinc-100 hover:text-zinc-700 sm:opacity-0 sm:group-hover:opacity-100 dark:hover:bg-zinc-800 dark:hover:text-zinc-200"
          >
            {video.ignored ? <EyeIcon width={15} height={15} /> : <EyeOffIcon width={15} height={15} />}
          </button>
        </div>
        {video.ignored && (
          <div className="text-xs text-amber-700 dark:text-amber-400">
            Ignored{video.ignore_origin === 'manual' ? ' manually' : ''}
            {video.ignore_reason ? `: ${video.ignore_reason}` : ''}
          </div>
        )}
      </div>
    </div>
  )
}

export function VideoGrid({ source }: { source?: string }) {
  const { catalogVersion } = useApp()
  const [q, setQ] = useState('')
  const [debouncedQ, setDebouncedQ] = useState('')
  const [ignored, setIgnored] = useState<NonNullable<VideoFilter['ignored']>>('visible')
  const [sort, setSort] = useState<NonNullable<VideoFilter['sort']>>('published')
  const [items, setItems] = useState<Video[]>([])
  const [total, setTotal] = useState(0)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const reqId = useRef(0)
  const sentinel = useRef<HTMLDivElement>(null)

  useEffect(() => {
    const t = setTimeout(() => setDebouncedQ(q), 300)
    return () => clearTimeout(t)
  }, [q])

  const load = useCallback(
    async (offset: number) => {
      const id = ++reqId.current
      setLoading(true)
      setError(null)
      try {
        const page = await api.videos({ source, q: debouncedQ, ignored, sort, limit: PAGE, offset })
        if (id !== reqId.current) return
        setItems((prev) => (offset === 0 ? page.items : [...prev, ...page.items]))
        setTotal(page.total)
      } catch (e) {
        if (id === reqId.current) setError(errorMessage(e))
      } finally {
        if (id === reqId.current) setLoading(false)
      }
    },
    [source, debouncedQ, ignored, sort],
  )

  useEffect(() => {
    void load(0)
  }, [load, catalogVersion])

  const hasMore = items.length < total
  useEffect(() => {
    const el = sentinel.current
    if (!el || !hasMore) return
    const obs = new IntersectionObserver(
      (entries) => {
        if (entries[0].isIntersecting && !loading) void load(items.length)
      },
      { rootMargin: '600px' },
    )
    obs.observe(el)
    return () => obs.disconnect()
  }, [hasMore, loading, items.length, load])

  const replace = (v: Video) => {
    setItems((prev) =>
      ignored === 'all' ? prev.map((x) => (x.id === v.id ? v : x)) : prev.filter((x) => x.id !== v.id),
    )
    if (ignored !== 'all') setTotal((t) => t - 1)
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
        <label className="relative flex-1">
          <SearchIcon className="absolute top-1/2 left-2.5 -translate-y-1/2 text-zinc-400" width={16} height={16} />
          <input
            className="field pl-8"
            placeholder="Search title, author or tags…"
            value={q}
            onChange={(e) => setQ(e.target.value)}
            type="search"
          />
        </label>
        <div className="flex gap-2">
          <select className="field sm:w-auto" value={ignored} onChange={(e) => setIgnored(e.target.value as typeof ignored)}>
            <option value="visible">Visible</option>
            <option value="ignored">Ignored</option>
            <option value="all">All</option>
          </select>
          <select className="field sm:w-auto" value={sort} onChange={(e) => setSort(e.target.value as typeof sort)}>
            <option value="published">Newest</option>
            <option value="oldest">Oldest</option>
            <option value="cataloged">Recently cataloged</option>
            <option value="title">Title</option>
          </select>
        </div>
      </div>
      <div className="text-sm text-zinc-500">
        {total.toLocaleString()} video{total === 1 ? '' : 's'}
        {loading && <Spinner className="ml-2 inline text-indigo-500" />}
      </div>
      {error && <div className="card border-red-300 p-3 text-sm text-red-700 dark:text-red-400">{error}</div>}
      {!loading && items.length === 0 && !error && (
        <div className="card p-10 text-center text-sm text-zinc-500">
          No videos {debouncedQ ? 'match your search' : 'cataloged yet'}.
          {!debouncedQ && ignored === 'visible' && ' Run a fetch or crawl on a source to start collecting videos.'}
        </div>
      )}
      <div className="grid grid-cols-1 gap-3 min-[460px]:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 2xl:grid-cols-5">
        {items.map((v) => (
          <VideoCard key={v.id} video={v} onChange={replace} />
        ))}
      </div>
      {hasMore && (
        <div ref={sentinel} className="flex justify-center py-4">
          <button className="btn" disabled={loading} onClick={() => void load(items.length)}>
            {loading ? <Spinner /> : null} Load more
          </button>
        </div>
      )}
    </div>
  )
}
