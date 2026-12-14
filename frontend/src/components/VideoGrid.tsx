import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useSearchParams } from 'react-router-dom'
import { api, type StatusChanges, type Video, type VideoFilter, type VideoStatus, type VideoView } from '../api'
import { dateTime, formatDuration, relativeTime } from '../format'
import { errorMessage, useApp } from '../state'
import {
  CheckIcon,
  CloseIcon,
  DownloadIcon,
  EyeIcon,
  EyeOffIcon,
  SearchIcon,
  SourceIcon,
  Spinner,
  UndoIcon,
  VideoIcon,
} from './Icons'

const PAGE = 48

/** Short hash of the thumbnail URL: busts the browser cache when a source changes it. */
function urlHash(s: string): string {
  let h = 0
  for (let i = 0; i < s.length; i++) h = (Math.imul(h, 31) + s.charCodeAt(i)) | 0
  return (h >>> 0).toString(36)
}

export const VIEWS: Array<{ id: VideoView; label: string; empty: string }> = [
  { id: 'review', label: 'To review', empty: 'Nothing to review. Fetch new videos from a source.' },
  { id: 'scheduled', label: 'Download queue', empty: 'No videos are scheduled for download.' },
  { id: 'dismissed', label: 'Hidden', empty: 'No hidden videos.' },
  { id: 'ignored', label: 'Ignored by rules', empty: "No videos were ignored by the sources' rules." },
  { id: 'all', label: 'All', empty: 'No videos cataloged yet.' },
]

/** Whether a video still belongs in the given view after a change. */
function matchesView(v: Video, view: VideoView): boolean {
  switch (view) {
    case 'review':
      return v.status === 'new' && !v.ignored
    case 'scheduled':
      return v.status === 'scheduled'
    case 'dismissed':
      return v.status === 'dismissed'
    case 'ignored':
      return v.ignored
    default:
      return true
  }
}

function StatusBadge({ video }: { video: Video }) {
  if (video.status === 'scheduled')
    return (
      <span className="absolute top-1.5 right-1.5 flex items-center gap-1 rounded bg-emerald-600 px-1.5 py-0.5 text-xs font-medium text-white shadow">
        <DownloadIcon width={12} height={12} /> Scheduled
      </span>
    )
  if (video.status === 'dismissed')
    return (
      <span className="absolute top-1.5 right-1.5 flex items-center gap-1 rounded bg-zinc-800/90 px-1.5 py-0.5 text-xs font-medium text-white shadow">
        <EyeOffIcon width={12} height={12} /> Hidden
      </span>
    )
  return null
}

interface CardProps {
  video: Video
  selecting: boolean
  selected: boolean
  onToggleSelect: (v: Video, shift: boolean) => void
  onStatus: (v: Video, status: VideoStatus) => void
  onUnignore: (v: Video) => void
}

function VideoCard({ video, selecting, selected, onToggleSelect, onStatus, onUnignore }: CardProps) {
  const { sources } = useApp()
  const source = sources.find((s) => s.id === video.source_id)
  const [imgFailed, setImgFailed] = useState(false)
  const duration = formatDuration(video.duration_seconds)
  const dim = video.status === 'dismissed' || video.ignored

  const thumb = (
    <>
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
      <StatusBadge video={video} />
      {selecting && (
        <span
          className={`absolute top-1.5 left-1.5 flex h-6 w-6 items-center justify-center rounded-md border-2 shadow ${
            selected ? 'border-indigo-600 bg-indigo-600 text-white' : 'border-white bg-black/30'
          }`}
        >
          {selected && <CheckIcon width={14} height={14} />}
        </span>
      )}
    </>
  )

  const quickBtn =
    'rounded p-1 text-zinc-400 hover:bg-zinc-100 hover:text-zinc-700 dark:hover:bg-zinc-800 dark:hover:text-zinc-200'

  return (
    <div
      className={`group flex flex-col overflow-hidden card transition ${
        selected ? 'ring-2 ring-indigo-500 ring-offset-2 ring-offset-zinc-50 dark:ring-offset-zinc-950' : ''
      } ${dim && !selected ? 'opacity-60' : ''} ${selecting ? 'cursor-pointer select-none' : ''}`}
      onClick={selecting ? (e) => onToggleSelect(video, e.shiftKey) : undefined}
    >
      {selecting ? (
        <div className="relative block aspect-video bg-zinc-200 dark:bg-zinc-800">{thumb}</div>
      ) : (
        <a
          href={video.url}
          target="_blank"
          rel="noreferrer"
          className="relative block aspect-video bg-zinc-200 dark:bg-zinc-800"
        >
          {thumb}
        </a>
      )}
      <div className="flex flex-1 flex-col gap-1.5 p-3">
        {selecting ? (
          <span className="line-clamp-2 text-sm leading-snug font-medium" title={video.title}>
            {video.title}
          </span>
        ) : (
          <a
            href={video.url}
            target="_blank"
            rel="noreferrer"
            className="line-clamp-2 text-sm leading-snug font-medium hover:text-indigo-600 dark:hover:text-indigo-400"
            title={video.title}
          >
            {video.title}
          </a>
        )}
        <div className="mt-auto flex items-center gap-1.5 text-xs text-zinc-500">
          {source && <SourceIcon url={source.icon_url} name={source.name} size={14} />}
          <span className="truncate">{video.author || source?.name || video.source_id}</span>
          <span>·</span>
          <span
            className="shrink-0"
            title={`published ${dateTime(video.published_at)}\ncataloged ${dateTime(video.first_seen_at)}`}
          >
            {video.published_at ? relativeTime(video.published_at) : `added ${relativeTime(video.first_seen_at)}`}
          </span>
          {/* kept in the layout while selecting (just invisible), so toggling select mode
              doesn't change card heights and make the page jump */}
          <span
            className={`ml-auto flex shrink-0 gap-0.5 sm:opacity-0 sm:group-hover:opacity-100 ${selecting ? 'invisible' : ''}`}
          >
            {video.ignored ? (
              <button
                className={quickBtn}
                title="Show anyway (override the ignore rule)"
                onClick={() => onUnignore(video)}
              >
                <EyeIcon width={15} height={15} />
              </button>
            ) : (
              <>
                {video.status === 'scheduled' ? (
                  <button
                    className={quickBtn}
                    title="Remove from download queue"
                    onClick={() => onStatus(video, 'new')}
                  >
                    <UndoIcon width={15} height={15} />
                  </button>
                ) : (
                  <button
                    className={quickBtn}
                    title="Schedule for download"
                    onClick={() => onStatus(video, 'scheduled')}
                  >
                    <DownloadIcon width={15} height={15} />
                  </button>
                )}
                {video.status === 'dismissed' ? (
                  <button className={quickBtn} title="Restore (back to review)" onClick={() => onStatus(video, 'new')}>
                    <EyeIcon width={15} height={15} />
                  </button>
                ) : (
                  <button className={quickBtn} title="Hide" onClick={() => onStatus(video, 'dismissed')}>
                    <EyeOffIcon width={15} height={15} />
                  </button>
                )}
              </>
            )}
          </span>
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

interface SectionFooterProps {
  index: number
  /** 1-based positions of the section's first and last video in the list */
  first: number
  last: number
  total: number
  /** videos of this section that can still be hidden */
  hideable: number
  /** videos of this and all previous sections that can still be hidden */
  hideableUpTo: number
  /** whether hiding is offered at all in this view */
  canHide: boolean
  busy: boolean
  onHide: (includePrevious: boolean) => void
}

function SectionFooter({ index, first, last, total, hideable, hideableUpTo, canHide, busy, onHide }: SectionFooterProps) {
  const plural = (n: number) => `${n.toLocaleString()} video${n === 1 ? '' : 's'}`
  return (
    <div className="flex flex-col gap-2 rounded-xl border border-dashed border-zinc-300 bg-zinc-100/70 px-3 py-2.5 sm:flex-row sm:items-center dark:border-zinc-700 dark:bg-zinc-900/60">
      <div className="mr-auto text-sm text-zinc-600 dark:text-zinc-400">
        <span className="font-medium text-zinc-800 dark:text-zinc-200">End of section {index + 1}</span> · videos{' '}
        {first.toLocaleString()}–{last.toLocaleString()} of {total.toLocaleString()}
      </div>
      {canHide && (
        <div className="flex flex-wrap gap-2">
          {index > 0 && (
            <button
              className="btn flex-1 whitespace-nowrap sm:flex-none"
              disabled={busy || hideableUpTo === 0}
              title={`Mark every video of sections 1–${index + 1} as not intended for download`}
              onClick={() => onHide(true)}
            >
              <EyeOffIcon width={15} height={15} />
              {/* shorter labels on phones, so both buttons fit side by side */}
              <span className="hidden sm:inline">Hide sections</span>
              <span className="sm:hidden">Sections</span> 1–{index + 1} ({hideableUpTo.toLocaleString()})
            </button>
          )}
          <button
            className="btn flex-1 whitespace-nowrap sm:flex-none"
            disabled={busy || hideable === 0}
            title={`Mark every video of section ${index + 1} as not intended for download`}
            onClick={() => onHide(false)}
          >
            <EyeOffIcon width={15} height={15} />
            {index > 0 ? (
              <>
                <span className="hidden sm:inline">Hide this section</span>
                <span className="sm:hidden">This section</span> ({hideable.toLocaleString()})
              </>
            ) : (
              `Hide ${plural(hideable)}`
            )}
          </button>
        </div>
      )}
    </div>
  )
}

export function VideoGrid({ source }: { source?: string }) {
  const { catalogVersion, toast, refreshSources, appSettings } = useApp()
  const sectionSize = Math.max(1, appSettings.video_section_size)
  const [params, setParams] = useSearchParams()
  const view = (VIEWS.some((v) => v.id === params.get('view')) ? params.get('view') : 'review') as VideoView
  const setView = (v: VideoView) => {
    const next = new URLSearchParams(params)
    if (v === 'review') next.delete('view')
    else next.set('view', v)
    setParams(next, { replace: true })
  }

  const [q, setQ] = useState('')
  const [debouncedQ, setDebouncedQ] = useState('')
  const [sort, setSort] = useState<NonNullable<VideoFilter['sort']>>('published')
  const [items, setItems] = useState<Video[]>([])
  const [total, setTotal] = useState(0)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [selecting, setSelecting] = useState(false)
  const [selected, setSelected] = useState<Set<number>>(new Set())
  const [busy, setBusy] = useState(false)
  const lastClicked = useRef<number | null>(null)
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
        const page = await api.videos({ source, q: debouncedQ, view, sort, limit: PAGE, offset })
        if (id !== reqId.current) return
        setItems((prev) => (offset === 0 ? page.items : [...prev, ...page.items]))
        setTotal(page.total)
      } catch (e) {
        if (id === reqId.current) setError(errorMessage(e))
      } finally {
        if (id === reqId.current) setLoading(false)
      }
    },
    [source, debouncedQ, view, sort],
  )

  // reload from the start whenever the query changes or the catalog changed
  useEffect(() => {
    setSelected(new Set())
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

  /** Apply status changes locally (drop videos that left the view). */
  const applyLocal = useCallback(
    (changes: StatusChanges) => {
      const statusOf = new Map<number, VideoStatus>()
      for (const [status, ids] of Object.entries(changes) as Array<[VideoStatus, number[]]>) {
        ids.forEach((id) => statusOf.set(id, status))
      }
      const now = new Date().toISOString()
      const next = items.flatMap((v) => {
        const s = statusOf.get(v.id)
        if (!s) return [v]
        const nv = { ...v, status: s, status_changed_at: now }
        return matchesView(nv, view) ? [nv] : []
      })
      setTotal((t) => Math.max(0, t - (items.length - next.length)))
      setItems(next)
      setSelected(new Set())
    },
    [items, view],
  )

  /** Persist status changes, with an undo action restoring the previous statuses. */
  const changeStatus = useCallback(
    async (changes: StatusChanges, message: string) => {
      const ids = Object.values(changes).flat()
      if (ids.length === 0) return
      const before: StatusChanges = {}
      for (const v of items) {
        if (ids.includes(v.id)) (before[v.status] ??= []).push(v.id)
      }
      setBusy(true)
      try {
        await api.setStatus(changes)
        applyLocal(changes)
        void refreshSources()
        toast(message, 'success', {
          label: 'Undo',
          onClick: async () => {
            try {
              await api.setStatus(before)
              void refreshSources()
              void load(0)
            } catch (e) {
              toast(errorMessage(e), 'error')
            }
          },
        })
      } catch (e) {
        toast(errorMessage(e), 'error')
      } finally {
        setBusy(false)
      }
    },
    [items, applyLocal, refreshSources, toast, load],
  )

  const onStatus = (v: Video, status: VideoStatus) =>
    void changeStatus(
      { [status]: [v.id] },
      status === 'scheduled'
        ? 'Scheduled for download'
        : status === 'dismissed'
          ? 'Video hidden'
          : 'Moved back to review',
    )

  const onUnignore = async (v: Video) => {
    try {
      const nv = await api.setIgnored(v.id, false)
      setItems((prev) =>
        view === 'ignored' ? prev.filter((x) => x.id !== v.id) : prev.map((x) => (x.id === v.id ? nv : x)),
      )
      if (view === 'ignored') setTotal((t) => t - 1)
      void refreshSources()
    } catch (e) {
      toast(errorMessage(e), 'error')
    }
  }

  const toggleSelect = (v: Video, shift: boolean) => {
    // read the anchor now: the state updater below runs after lastClicked is overwritten
    const anchor = lastClicked.current
    setSelected((prev) => {
      const next = new Set(prev)
      // shift-click selects the range since the last clicked card
      if (shift && anchor !== null) {
        const a = items.findIndex((x) => x.id === anchor)
        const b = items.findIndex((x) => x.id === v.id)
        if (a >= 0 && b >= 0) {
          for (let i = Math.min(a, b); i <= Math.max(a, b); i++) next.add(items[i].id)
          return next
        }
      }
      if (next.has(v.id)) next.delete(v.id)
      else next.add(v.id)
      return next
    })
    lastClicked.current = v.id
  }

  const stopSelecting = () => {
    setSelecting(false)
    setSelected(new Set())
  }

  useEffect(() => {
    if (!selecting) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setSelecting(false)
        setSelected(new Set())
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [selecting])

  const selectedIds = useMemo(() => items.filter((v) => selected.has(v.id)).map((v) => v.id), [items, selected])
  // "the rest" = loaded (i.e. seen) videos of this view that are not selected; never unseen ones
  const restIds = useMemo(
    () => items.filter((v) => !selected.has(v.id) && v.status === 'new' && !v.ignored).map((v) => v.id),
    [items, selected],
  )
  const n = selectedIds.length

  // the list is split into sections of `sectionSize` videos, each ending with a footer
  const sections = useMemo(() => {
    const out: Video[][] = []
    for (let i = 0; i < items.length; i += sectionSize) out.push(items.slice(i, i + sectionSize))
    return out
  }, [items, sectionSize])
  const multiSection = total > sectionSize

  /** Hide (= mark as not intended for download) a section, optionally with all previous ones. */
  const hideSections = (index: number, includePrevious: boolean) => {
    const from = includePrevious ? 0 : index
    const ids = sections
      .slice(from, index + 1)
      .flat()
      .filter((v) => v.status !== 'dismissed')
      .map((v) => v.id)
    const what = includePrevious ? `sections 1–${index + 1}` : `section ${index + 1}`
    void changeStatus({ dismissed: ids }, `Hid ${ids.length} video${ids.length === 1 ? '' : 's'} of ${what}`)
  }

  const viewInfo = VIEWS.find((v) => v.id === view)!

  return (
    <div className="flex flex-col gap-4 pb-24">
      <div className="-mx-3 flex gap-1 overflow-x-auto px-3 sm:mx-0 sm:px-0">
        {VIEWS.map((v) => (
          <button
            key={v.id}
            onClick={() => setView(v.id)}
            className={`shrink-0 rounded-full px-3 py-1 text-sm font-medium transition ${
              view === v.id
                ? 'bg-zinc-900 text-white dark:bg-zinc-100 dark:text-zinc-900'
                : 'bg-zinc-200/70 text-zinc-700 hover:bg-zinc-300 dark:bg-zinc-800 dark:text-zinc-300 dark:hover:bg-zinc-700'
            }`}
          >
            {v.label}
          </button>
        ))}
      </div>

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
          <select className="field sm:w-auto" value={sort} onChange={(e) => setSort(e.target.value as typeof sort)}>
            <option value="published">Newest uploads</option>
            <option value="oldest">Oldest uploads</option>
            <option value="cataloged">Recently cataloged</option>
            <option value="changed">Recently changed</option>
            <option value="title">Title</option>
          </select>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-zinc-500">
        <span>
          {total.toLocaleString()} video{total === 1 ? '' : 's'}
          {loading && <Spinner className="ml-2 inline text-indigo-500" />}
        </span>
        {selecting && (
          <span className="hidden sm:inline">· click to select, shift-click for a range, Esc to finish</span>
        )}
      </div>

      {error && <div className="card border-red-300 p-3 text-sm text-red-700 dark:text-red-400">{error}</div>}
      {!loading && items.length === 0 && !error && (
        <div className="card p-10 text-center text-sm text-zinc-500">
          {debouncedQ ? 'No videos match your search.' : viewInfo.empty}
        </div>
      )}
      {sections.map((section, i) => {
        const first = i * sectionSize + 1
        const last = first + section.length - 1
        // a section is complete once all of its videos are loaded
        const complete = section.length === sectionSize || !hasMore
        const hideable = (list: Video[]) => list.reduce((c, v) => c + (v.status === 'dismissed' ? 0 : 1), 0)
        return (
          <section key={i} className="flex flex-col gap-3" aria-label={`Section ${i + 1}`}>
            {i > 0 && (
              <div className="flex items-center gap-3 pt-2 text-xs font-semibold tracking-wide text-zinc-500 uppercase">
                <span>
                  Section {i + 1} · {first.toLocaleString()}–
                  {(complete ? last : Math.min(i * sectionSize + sectionSize, total)).toLocaleString()}
                </span>
                <span className="h-px flex-1 bg-zinc-200 dark:bg-zinc-800" />
              </div>
            )}
            <div className="grid grid-cols-1 gap-3 min-[460px]:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 2xl:grid-cols-5">
              {section.map((v) => (
                <VideoCard
                  key={v.id}
                  video={v}
                  selecting={selecting}
                  selected={selected.has(v.id)}
                  onToggleSelect={toggleSelect}
                  onStatus={onStatus}
                  onUnignore={onUnignore}
                />
              ))}
            </div>
            {complete && (multiSection || i > 0 || section.length === sectionSize) && (
              <SectionFooter
                index={i}
                first={first}
                last={last}
                total={total}
                hideable={hideable(section)}
                hideableUpTo={hideable(sections.slice(0, i + 1).flat())}
                canHide={view !== 'dismissed'}
                busy={busy}
                onHide={(includePrevious) => hideSections(i, includePrevious)}
              />
            )}
          </section>
        )
      })}
      {hasMore && (
        <div ref={sentinel} className="flex justify-center py-4">
          <button className="btn" disabled={loading} onClick={() => void load(items.length)}>
            {loading ? <Spinner /> : null} Load more
          </button>
        </div>
      )}

      {(items.length > 0 || selecting) && (
        <div className="fixed inset-x-0 bottom-0 z-40 border-t border-zinc-200 bg-white/95 px-3 pt-3 pb-[max(0.75rem,env(safe-area-inset-bottom))] shadow-[0_-4px_16px_rgba(0,0,0,0.08)] backdrop-blur lg:left-64 dark:border-zinc-800 dark:bg-zinc-900/95">
          <div className="mx-auto flex max-w-6xl flex-wrap items-center gap-2">
            <div className="mr-auto flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 text-sm">
              {selecting ? (
                <>
                  <span className="font-medium">{n} selected</span>
                  <button
                    className="text-indigo-600 hover:underline dark:text-indigo-400"
                    onClick={() => setSelected(new Set(items.map((v) => v.id)))}
                  >
                    All loaded ({items.length})
                  </button>
                  {n > 0 && (
                    <button
                      className="text-indigo-600 hover:underline dark:text-indigo-400"
                      onClick={() => setSelected(new Set())}
                    >
                      Clear
                    </button>
                  )}
                </>
              ) : (
                <span className="text-zinc-500">
                  {total.toLocaleString()} video{total === 1 ? '' : 's'} · select videos to schedule or hide them
                </span>
              )}
            </div>
            {/* the toggle keeps its place: right of row 1 on phones, far right on wider screens */}
            {selecting ? (
              <button className="btn order-2 shrink-0 sm:order-3" onClick={stopSelecting}>
                <CloseIcon width={15} height={15} /> Done
              </button>
            ) : (
              <button className="btn btn-primary order-2 shrink-0 sm:order-3" onClick={() => setSelecting(true)}>
                <CheckIcon width={15} height={15} /> Select
              </button>
            )}
            {selecting && (
              <div className="order-3 flex w-full flex-wrap justify-end gap-2 sm:order-2 sm:w-auto">
                {view === 'review' && (
                  <>
                    <button
                      className="btn"
                      disabled={busy || n === 0}
                      onClick={() => changeStatus({ dismissed: selectedIds }, `Hid ${n} video${n === 1 ? '' : 's'}`)}
                    >
                      <EyeOffIcon width={15} height={15} /> Hide
                    </button>
                    <button
                      className="btn"
                      disabled={busy || n === 0}
                      onClick={() => changeStatus({ scheduled: selectedIds }, `Scheduled ${n} for download`)}
                    >
                      <DownloadIcon width={15} height={15} /> Schedule
                    </button>
                    <button
                      className="btn btn-primary"
                      disabled={busy || n === 0}
                      title="Schedule the selected videos and hide every other video you have seen in this list"
                      onClick={async () => {
                        const rest = restIds
                        await changeStatus(
                          { scheduled: selectedIds, dismissed: rest },
                          `Scheduled ${n}, hid ${rest.length}`,
                        )
                        stopSelecting()
                      }}
                    >
                      {busy ? <Spinner /> : <DownloadIcon width={15} height={15} />} Schedule {n}, hide {restIds.length}{' '}
                      others
                    </button>
                  </>
                )}
                {view !== 'review' && (
                  <>
                    {view !== 'scheduled' && (
                      <button
                        className="btn"
                        disabled={busy || n === 0}
                        onClick={() => changeStatus({ scheduled: selectedIds }, `Scheduled ${n} for download`)}
                      >
                        <DownloadIcon width={15} height={15} /> Schedule
                      </button>
                    )}
                    {view !== 'dismissed' && (
                      <button
                        className="btn"
                        disabled={busy || n === 0}
                        onClick={() => changeStatus({ dismissed: selectedIds }, `Hid ${n} video${n === 1 ? '' : 's'}`)}
                      >
                        <EyeOffIcon width={15} height={15} /> Hide
                      </button>
                    )}
                    <button
                      className="btn btn-primary"
                      disabled={busy || n === 0}
                      onClick={() => changeStatus({ new: selectedIds }, `Moved ${n} back to review`)}
                    >
                      <UndoIcon width={15} height={15} /> {view === 'dismissed' ? 'Restore' : 'Back to review'}
                    </button>
                  </>
                )}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  )
}
