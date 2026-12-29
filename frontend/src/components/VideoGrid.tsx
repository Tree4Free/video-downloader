import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useSearchParams } from 'react-router-dom'
import { api, type StatusChanges, type Video, type VideoFilter, type VideoStatus, type VideoView } from '../api'
import { dateTime, dayKey, dayLabel, formatDuration, relativeTime } from '../format'
import { errorMessage, useApp } from '../state'
import {
  CheckIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  ClockIcon,
  CloseIcon,
  DownloadIcon,
  EyeIcon,
  EyeOffIcon,
  PlayIcon,
  SearchIcon,
  SourceIcon,
  Spinner,
  StarIcon,
  UndoIcon,
  VideoIcon,
} from './Icons'
import { Player } from './Player'

const PAGE = 48
/** recommended videos shown above the list to review (the API's page limit) */
const RECOMMENDED_LIMIT = 500

/** Short hash of the thumbnail URL: busts the browser cache when a source changes it. */
function urlHash(s: string): string {
  let h = 0
  for (let i = 0; i < s.length; i++) h = (Math.imul(h, 31) + s.charCodeAt(i)) | 0
  return (h >>> 0).toString(36)
}

export const VIEWS: Array<{ id: VideoView; label: string; empty: string }> = [
  { id: 'review', label: 'To review', empty: 'Nothing to review. Fetch new videos from a source.' },
  { id: 'scheduled', label: 'Download queue', empty: 'No videos are scheduled for download.' },
  {
    id: 'later',
    label: 'Watch later',
    empty: 'No videos marked for later. Videos you mark here are neither downloaded nor hidden.',
  },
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
    case 'later':
      return v.status === 'later'
    case 'dismissed':
      return v.status === 'dismissed'
    case 'ignored':
      return v.ignored
    default:
      return true
  }
}

const DOWNLOAD_BADGES = {
  queued: { label: 'Queued', className: 'bg-emerald-600' },
  downloading: { label: 'Downloading', className: 'bg-indigo-600' },
  done: { label: 'Downloaded', className: 'bg-emerald-700' },
  failed: { label: 'Download failed', className: 'bg-red-600' },
} as const

function StatusBadge({ video }: { video: Video }) {
  if (video.status === 'scheduled') {
    const badge = video.download_status ? DOWNLOAD_BADGES[video.download_status] : null
    return (
      <span
        className={`absolute top-1.5 right-1.5 flex items-center gap-1 rounded px-1.5 py-0.5 text-xs font-medium text-white shadow ${
          badge?.className ?? 'bg-emerald-600'
        }`}
      >
        <DownloadIcon width={12} height={12} /> {badge?.label ?? 'Scheduled'}
      </span>
    )
  }
  if (video.status === 'later')
    return (
      <span className="absolute top-1.5 right-1.5 flex items-center gap-1 rounded bg-amber-600 px-1.5 py-0.5 text-xs font-medium text-white shadow">
        <ClockIcon width={12} height={12} /> Watch later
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
  onPlay: (v: Video) => void
}

function VideoCard({ video, selecting, selected, onToggleSelect, onStatus, onUnignore, onPlay }: CardProps) {
  const { sources } = useApp()
  const source = sources.find((s) => s.id === video.source_id)
  // thumbnails that can't be loaded are skipped
  const [failedThumbs, setFailedThumbs] = useState<string[]>([])
  const [thumbPos, setThumbPos] = useState(0)
  const thumbs = video.thumbnails.filter((url) => !failedThumbs.includes(url))
  const thumbIndex = Math.min(thumbPos, thumbs.length - 1)
  const thumbUrl = thumbs[thumbIndex]
  const duration = formatDuration(video.duration_seconds)
  const dim = video.status === 'dismissed' || video.ignored

  const thumb = (
    <>
      {thumbUrl ? (
        <img
          // proxied through the backend, which fetches and caches the source's thumbnail
          src={`/api/videos/${video.id}/thumbnail?index=${video.thumbnails.indexOf(thumbUrl)}&v=${urlHash(thumbUrl)}`}
          alt=""
          loading="lazy"
          onError={() => setFailedThumbs((prev) => [...prev, thumbUrl])}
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

  /** Show the next (1) or previous (-1) thumbnail, wrapping around at the ends. */
  const flipThumb = (e: React.MouseEvent, step: 1 | -1) => {
    // don't toggle the card's selection
    e.stopPropagation()
    setThumbPos((thumbIndex + step + thumbs.length) % thumbs.length)
  }

  // always visible on touch screens, which can't hover
  const thumbBtn =
    'absolute top-1/2 flex h-8 w-8 -translate-y-1/2 cursor-pointer items-center justify-center rounded-full bg-black/60 text-white transition hover:bg-black/80 pointer-fine:opacity-0 pointer-fine:group-hover:opacity-100 pointer-fine:focus-visible:opacity-100'

  const quickBtn =
    'rounded p-1 text-zinc-400 hover:bg-zinc-100 hover:text-zinc-700 dark:hover:bg-zinc-800 dark:hover:text-zinc-200'

  return (
    <div
      data-video-id={video.id}
      className={`group flex flex-col overflow-hidden card transition ${
        selected ? 'ring-2 ring-indigo-500 ring-offset-2 ring-offset-zinc-50 dark:ring-offset-zinc-950' : ''
      } ${dim && !selected ? 'opacity-60' : ''} ${selecting ? 'cursor-pointer select-none' : ''}`}
      onClick={selecting ? (e) => onToggleSelect(video, e.shiftKey) : undefined}
    >
      <div className="relative aspect-video bg-zinc-200 dark:bg-zinc-800">
        {selecting ? (
          thumb
        ) : (
          <a href={video.url} target="_blank" rel="noreferrer" className="block h-full">
            {thumb}
          </a>
        )}
        <button
          className="absolute top-1/2 left-1/2 flex h-12 w-12 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-black/60 text-white shadow transition hover:bg-indigo-600 [@media(hover:hover)]:opacity-0 [@media(hover:hover)]:group-hover:opacity-100 [@media(hover:hover)]:focus-visible:opacity-100"
          title="Watch here (without downloading)"
          aria-label={`Watch ${video.title}`}
          onClick={(e) => {
            // don't toggle the card's selection
            e.stopPropagation()
            onPlay(video)
          }}
        >
          <PlayIcon width={22} height={22} fill="currentColor" />
        </button>
        {thumbs.length > 1 && (
          <>
            <button
              className={`${thumbBtn} left-1.5`}
              title="Previous thumbnail"
              aria-label="Previous thumbnail"
              onClick={(e) => flipThumb(e, -1)}
            >
              <ChevronLeftIcon />
            </button>
            <button
              className={`${thumbBtn} right-1.5`}
              title="Next thumbnail"
              aria-label="Next thumbnail"
              onClick={(e) => flipThumb(e, 1)}
            >
              <ChevronRightIcon />
            </button>
            <span className="pointer-events-none absolute bottom-1.5 left-1.5 rounded bg-black/80 px-1.5 py-0.5 font-mono text-xs text-white">
              {thumbIndex + 1}/{thumbs.length}
            </span>
          </>
        )}
      </div>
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
                {video.status === 'later' ? (
                  <button
                    className={quickBtn}
                    title="Remove from watch later (back to review)"
                    onClick={() => onStatus(video, 'new')}
                  >
                    <UndoIcon width={15} height={15} />
                  </button>
                ) : (
                  <button
                    className={quickBtn}
                    title="Watch later (keep it without downloading or hiding it)"
                    onClick={() => onStatus(video, 'later')}
                  >
                    <ClockIcon width={15} height={15} />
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
        {video.recommended && (
          <div
            className="flex items-center gap-1 text-xs text-indigo-700 dark:text-indigo-400"
            title={video.recommend_reason ?? undefined}
          >
            <StarIcon width={12} height={12} className="shrink-0" />
            <span className="truncate">
              Recommended
              {video.recommend_reason ? `: ${video.recommend_reason}` : ''}
            </span>
          </div>
        )}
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

/** A run of consecutive videos of the list, ending with a footer. */
interface Section {
  key: string
  /** index of the section's first video in the loaded list */
  start: number
  videos: Video[]
  /** header shown above the section (not for the first count-based section) */
  heading: string | null
  /** footer title, e.g. "End of section 2" */
  title: string
  /** footer detail, e.g. "videos 251–500 of 1,234" */
  detail: string
  /** whether all of the section's videos are loaded */
  complete: boolean
}

/** Where a bulk action puts the selected videos while hiding the rest. */
type PickStatus = 'scheduled' | 'later'

/** Toast for putting the picked videos in the queue or in Watch later and hiding the rest. */
function pickMessage(status: PickStatus, picked: number, hidden: number): string {
  if (status === 'later') return `Marked ${picked} for later${hidden > 0 ? `, hid ${hidden}` : ''}`
  return hidden > 0 ? `Scheduled ${picked}, hid ${hidden}` : `Scheduled ${picked} for download`
}

/** What a footer action would change, for its labels and enabled state. */
interface FooterCounts {
  /** videos that "Hide all" would hide */
  hideable: number
  /** selected videos */
  selected: number
  /** unselected videos to review that "Schedule/Watch later selected, hide the rest" would hide */
  rest: number
}

interface SectionFooterProps {
  index: number
  section: Section
  /** label of this and all previous sections, e.g. "sections 1–3" */
  scopeLabel: string
  /** label of all previous sections, e.g. "sections 1–2" */
  previousLabel: string
  /** counts for this section only, and for this and all previous sections */
  own: FooterCounts
  upTo: FooterCounts
  /** whether hiding is offered at all in this view (not in Hidden) */
  canHide: boolean
  /** whether watch later is offered in this view (not in Watch later itself) */
  canKeep: boolean
  selecting: boolean
  busy: boolean
  onStartSelecting: () => void
  onHide: (includePrevious: boolean) => void
  /** schedule the selected videos or mark them for later, and hide the rest */
  onPick: (status: PickStatus, includePrevious: boolean) => void
}

function SectionFooter({
  index,
  section,
  scopeLabel,
  previousLabel,
  own,
  upTo,
  canHide,
  canKeep,
  selecting,
  busy,
  onStartSelecting,
  onHide,
  onPick,
}: SectionFooterProps) {
  const [includePrevious, setIncludePrevious] = useState(false)
  const withPrevious = includePrevious && index > 0
  const c = withPrevious ? upTo : own
  const scope = withPrevious ? scopeLabel : 'this section'
  return (
    <div className="flex flex-col gap-2 rounded-xl border border-dashed border-zinc-300 bg-zinc-100/70 px-3 py-2.5 md:flex-row md:items-center dark:border-zinc-700 dark:bg-zinc-900/60">
      <div className="mr-auto text-sm text-zinc-600 dark:text-zinc-400">
        <span className="font-medium text-zinc-800 dark:text-zinc-200">{section.title}</span> · {section.detail}
      </div>
      {index > 0 && (
        <label className="flex cursor-pointer items-center gap-2 text-sm whitespace-nowrap text-zinc-600 select-none dark:text-zinc-400">
          <input
            type="checkbox"
            className="h-4 w-4 accent-indigo-600"
            checked={includePrevious}
            onChange={(e) => setIncludePrevious(e.target.checked)}
          />
          Include {previousLabel}
        </label>
      )}
      <div className="flex flex-wrap gap-2">
        {canHide && (
          <button
            className="btn flex-1 whitespace-nowrap md:flex-none"
            disabled={busy || c.hideable === 0}
            title={`Mark every video of ${scope} as not intended for download`}
            onClick={() => onHide(withPrevious)}
          >
            <EyeOffIcon width={15} height={15} /> Hide all ({c.hideable.toLocaleString()})
          </button>
        )}
        {selecting ? (
          <>
            <button
              className="btn btn-primary flex-1 whitespace-nowrap md:flex-none"
              disabled={busy || c.selected === 0}
              title={
                canHide
                  ? `Schedule the selected videos of ${scope} for download and hide all other videos of it`
                  : `Schedule the selected videos of ${scope} for download`
              }
              onClick={() => onPick('scheduled', withPrevious)}
            >
              <DownloadIcon width={15} height={15} /> Schedule {c.selected.toLocaleString()}
              {canHide && <>, hide {c.rest.toLocaleString()}</>}
            </button>
            {canKeep && (
              <button
                className="btn flex-1 whitespace-nowrap md:flex-none"
                disabled={busy || c.selected === 0}
                title={
                  canHide
                    ? `Keep the selected videos of ${scope} for later and hide all other videos of it`
                    : `Keep the selected videos of ${scope} for later`
                }
                onClick={() => onPick('later', withPrevious)}
              >
                <ClockIcon width={15} height={15} /> Watch later {c.selected.toLocaleString()}
                {canHide && <>, hide {c.rest.toLocaleString()}</>}
              </button>
            )}
          </>
        ) : (
          <button
            className="btn flex-1 whitespace-nowrap md:flex-none"
            title={
              canKeep
                ? 'Select videos, then schedule them or keep them for later here'
                : 'Select the videos to download, then schedule them here'
            }
            onClick={onStartSelecting}
          >
            <CheckIcon width={15} height={15} /> {canKeep ? 'Select to schedule or keep' : 'Select to schedule'}
          </button>
        )}
      </div>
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
  /** video open in the player; stays open when the video leaves the list */
  const [playing, setPlaying] = useState<Video | null>(null)
  const playerOpen = playing !== null
  const closePlayer = useCallback(() => setPlaying(null), [])
  // To review: videos recommended by their source are listed separately above the others
  const splitRecommended = view === 'review'
  const [recItems, setRecItems] = useState<Video[]>([])
  const [recTotal, setRecTotal] = useState(0)
  const [recOpen, setRecOpen] = useState(true)
  const lastClicked = useRef<number | null>(null)
  const reqId = useRef(0)
  const recReqId = useRef(0)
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
        const page = await api.videos({
          source,
          q: debouncedQ,
          view,
          sort,
          recommended: splitRecommended ? 'exclude' : undefined,
          limit: PAGE,
          offset,
        })
        if (id !== reqId.current) return
        setItems((prev) => (offset === 0 ? page.items : [...prev, ...page.items]))
        setTotal(page.total)
      } catch (e) {
        if (id === reqId.current) setError(errorMessage(e))
      } finally {
        if (id === reqId.current) setLoading(false)
      }
    },
    [source, debouncedQ, view, sort, splitRecommended],
  )

  /** Load the recommended videos (all of them, up to the API's limit), grouped by the server. */
  const loadRecommended = useCallback(async () => {
    const id = ++recReqId.current
    if (!splitRecommended) {
      setRecItems([])
      setRecTotal(0)
      return
    }
    try {
      const page = await api.videos({
        source,
        q: debouncedQ,
        view,
        sort,
        recommended: 'only',
        limit: RECOMMENDED_LIMIT,
      })
      if (id !== recReqId.current) return
      setRecItems(page.items)
      setRecTotal(page.total)
    } catch (e) {
      if (id === recReqId.current) setError(errorMessage(e))
    }
  }, [source, debouncedQ, view, sort, splitRecommended])

  // reload from the start whenever the query changes or the catalog changed
  useEffect(() => {
    setSelected(new Set())
    void load(0)
    void loadRecommended()
  }, [load, loadRecommended, catalogVersion])

  /** Every loaded video: the recommended ones first, as they are shown. */
  const allItems = useMemo(() => [...recItems, ...items], [recItems, items])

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
      const update = (list: Video[]) =>
        list.flatMap((v) => {
          const s = statusOf.get(v.id)
          if (!s) return [v]
          const nv = { ...v, status: s, status_changed_at: now }
          return matchesView(nv, view) ? [nv] : []
        })
      const next = update(items)
      setTotal((t) => Math.max(0, t - (items.length - next.length)))
      setItems(next)
      const nextRec = update(recItems)
      setRecTotal((t) => Math.max(0, t - (recItems.length - nextRec.length)))
      setRecItems(nextRec)
      setSelected(new Set())
      setPlaying((p) => {
        const s = p && statusOf.get(p.id)
        return s ? { ...p, status: s } : p
      })
    },
    [items, recItems, view],
  )

  /**
   * Video that should keep its place on screen across the next list update. Bulk changes
   * from a section footer remove a whole block of cards above the viewport; without this the
   * page would jump (or the browser's scroll anchoring would pick the footer, which then
   * belongs to the next section, and skip a whole section).
   */
  const scrollAnchor = useRef<{ id: number; top: number } | null>(null)
  useLayoutEffect(() => {
    const anchor = scrollAnchor.current
    if (!anchor) return
    scrollAnchor.current = null
    const el = document.querySelector(`[data-video-id="${anchor.id}"]`)
    if (el) window.scrollBy(0, el.getBoundingClientRect().top - anchor.top)
  }, [items, recItems])

  /**
   * Persist status changes, with an undo action restoring the previous statuses.
   * `anchorId`: a video (unaffected by the change) that keeps its position on screen.
   */
  const changeStatus = useCallback(
    async (changes: StatusChanges, message: string, anchorId?: number) => {
      const ids = Object.values(changes).flat()
      if (ids.length === 0) return
      const before: StatusChanges = {}
      for (const v of allItems) {
        if (ids.includes(v.id)) (before[v.status] ??= []).push(v.id)
      }
      setBusy(true)
      try {
        await api.setStatus(changes)
        // measured after the request, in case the user scrolled meanwhile
        const anchorEl = anchorId === undefined ? null : document.querySelector(`[data-video-id="${anchorId}"]`)
        if (anchorId !== undefined && anchorEl)
          scrollAnchor.current = { id: anchorId, top: anchorEl.getBoundingClientRect().top }
        applyLocal(changes)
        void refreshSources()
        toast(message, 'success', {
          label: 'Undo',
          onClick: async () => {
            try {
              await api.setStatus(before)
              setPlaying((p) => {
                const old = p && allItems.find((v) => v.id === p.id && ids.includes(v.id))
                return old ? { ...p, status: old.status } : p
              })
              void refreshSources()
              void load(0)
              void loadRecommended()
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
    [allItems, applyLocal, refreshSources, toast, load, loadRecommended],
  )

  const onStatus = (v: Video, status: VideoStatus) =>
    void changeStatus(
      { [status]: [v.id] },
      status === 'scheduled'
        ? 'Scheduled for download'
        : status === 'later'
          ? 'Marked for later'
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
        const a = allItems.findIndex((x) => x.id === anchor)
        const b = allItems.findIndex((x) => x.id === v.id)
        if (a >= 0 && b >= 0) {
          for (let i = Math.min(a, b); i <= Math.max(a, b); i++) next.add(allItems[i].id)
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
    // while the player is open, Escape only closes the player
    if (!selecting || playerOpen) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setSelecting(false)
        setSelected(new Set())
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [selecting, playerOpen])

  const selectedIds = useMemo(
    () => allItems.filter((v) => selected.has(v.id)).map((v) => v.id),
    [allItems, selected],
  )
  // "the rest" = loaded (i.e. seen) videos of this view that are not selected; never unseen ones
  const restIds = useMemo(
    () => allItems.filter((v) => !selected.has(v.id) && v.status === 'new' && !v.ignored).map((v) => v.id),
    [allItems, selected],
  )
  const n = selectedIds.length

  // Hidden (sorted by upload date) is split into one section per upload day; every other
  // list into sections of `sectionSize` videos. Each section ends with a footer, including the
  // last one once it is fully loaded, even if it holds fewer than `sectionSize` videos.
  const byDay = view === 'dismissed' && (sort === 'published' || sort === 'oldest')
  const sections = useMemo((): Section[] => {
    const out: Section[] = []
    if (byDay) {
      for (let i = 0; i < items.length; ) {
        const day = dayKey(items[i].published_at)
        let j = i + 1
        while (j < items.length && dayKey(items[j].published_at) === day) j++
        const videos = items.slice(i, j)
        const n = `${videos.length.toLocaleString()} video${videos.length === 1 ? '' : 's'}`
        out.push({
          key: day ?? 'unknown',
          start: i,
          videos,
          heading: dayLabel(day),
          title: `End of ${dayLabel(day)}`,
          detail: n,
          // the last loaded day may continue on the next page
          complete: j < items.length || !hasMore,
        })
        i = j
      }
      return out
    }
    for (let i = 0; i < items.length; i += sectionSize) {
      const videos = items.slice(i, i + sectionSize)
      const index = out.length
      const complete = videos.length === sectionSize || !hasMore
      const first = i + 1
      const last = complete ? i + videos.length : Math.min(i + sectionSize, total)
      out.push({
        key: String(index),
        start: i,
        videos,
        heading: index > 0 ? `Section ${index + 1} · ${first.toLocaleString()}–${last.toLocaleString()}` : null,
        title: `End of section ${index + 1}`,
        detail: `videos ${first.toLocaleString()}–${last.toLocaleString()} of ${total.toLocaleString()}`,
        complete,
      })
    }
    return out
  }, [items, byDay, sectionSize, hasMore, total])

  const scopeLabels = (index: number) =>
    byDay
      ? { scope: `these ${index + 1} days`, previous: index === 1 ? 'the day above' : `the ${index} days above` }
      : {
          scope: `sections 1–${index + 1}`,
          previous: index === 1 ? 'section 1' : `sections 1–${index}`,
        }

  /** Videos of a section, optionally with all previous ones, and the first video after them. */
  const sectionScope = (index: number, includePrevious: boolean) => {
    const from = includePrevious ? 0 : sections[index].start
    const to = sections[index].start + sections[index].videos.length
    return { videos: items.slice(from, to), next: items[to]?.id }
  }
  const isRest = (v: Video) => !selected.has(v.id) && v.status === 'new' && !v.ignored
  // "Hide all" never hides videos marked for later, except in the Watch later list itself
  const isHideable = (v: Video) => v.status !== 'dismissed' && (v.status !== 'later' || view === 'later')
  const footerCounts = (videos: Video[]): FooterCounts => {
    const c = { hideable: 0, selected: 0, rest: 0 }
    for (const v of videos) {
      if (isHideable(v)) c.hideable++
      if (selected.has(v.id)) c.selected++
      else if (isRest(v)) c.rest++
    }
    return c
  }

  /** Hide (= mark as not intended for download) a section, optionally with all previous ones. */
  const hideSections = (index: number, includePrevious: boolean) => {
    const { videos, next } = sectionScope(index, includePrevious)
    const ids = videos.filter(isHideable).map((v) => v.id)
    const what = includePrevious && index > 0 ? scopeLabels(index).scope : byDay ? 'this day' : `section ${index + 1}`
    void changeStatus({ dismissed: ids }, `Hid ${ids.length} video${ids.length === 1 ? '' : 's'} of ${what}`, next)
  }

  /**
   * Schedule the selected videos of a section (optionally with all previous ones) or mark them
   * for later and, outside Hidden, hide the rest of the section's videos to review.
   */
  const pickSections = (status: PickStatus, index: number, includePrevious: boolean) => {
    const { videos, next } = sectionScope(index, includePrevious)
    const picked = videos.filter((v) => selected.has(v.id)).map((v) => v.id)
    const rest = view === 'dismissed' ? [] : videos.filter(isRest).map((v) => v.id)
    void changeStatus(
      { [status]: picked, dismissed: rest },
      pickMessage(status, picked.length, rest.length),
      next,
    )
  }

  /** Recommended videos, one section per group key (the server lists them group by group). */
  const recGroups = useMemo((): Section[] => {
    const out: Section[] = []
    const grouped = recItems.some((v) => v.recommend_group !== null)
    for (let i = 0; i < recItems.length; ) {
      const group = recItems[i].recommend_group
      let j = i + 1
      while (j < recItems.length && recItems[j].recommend_group === group) j++
      const videos = recItems.slice(i, j)
      const label = group ?? (grouped ? 'Other recommendations' : 'Recommended')
      out.push({
        key: `rec:${group ?? ''}`,
        start: i,
        videos,
        heading: label,
        title: label,
        detail: `${videos.length.toLocaleString()} recommended video${videos.length === 1 ? '' : 's'}`,
        // the last group may continue beyond the loaded videos
        complete: j < recItems.length || recItems.length >= recTotal,
      })
      i = j
    }
    return out
  }, [recItems, recTotal])

  /** First video after a recommendation group (keeps its place on screen after a bulk change). */
  const afterGroup = (g: Section) => allItems[g.start + g.videos.length]?.id

  const hideGroup = (g: Section) => {
    const ids = g.videos.filter(isHideable).map((v) => v.id)
    void changeStatus(
      { dismissed: ids },
      `Hid ${ids.length} video${ids.length === 1 ? '' : 's'} of ${g.title}`,
      afterGroup(g),
    )
  }

  const pickGroup = (status: PickStatus, g: Section) => {
    const picked = g.videos.filter((v) => selected.has(v.id)).map((v) => v.id)
    const rest = g.videos.filter(isRest).map((v) => v.id)
    void changeStatus(
      { [status]: picked, dismissed: rest },
      pickMessage(status, picked.length, rest.length),
      afterGroup(g),
    )
  }

  /** Schedule all selected videos or mark them for later, and hide every other loaded one. */
  const pickAll = async (status: PickStatus) => {
    await changeStatus({ [status]: selectedIds, dismissed: restIds }, pickMessage(status, n, restIds.length))
    stopSelecting()
  }

  const viewInfo = VIEWS.find((v) => v.id === view)!

  // while selecting, leave room for the bottom bar's extra rows on small screens
  return (
    <div className={`flex flex-col gap-4 ${selecting ? 'pb-52 xl:pb-24' : 'pb-24'}`}>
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
          {(total + recTotal).toLocaleString()} video{total + recTotal === 1 ? '' : 's'}
          {recTotal > 0 && ` · ${recTotal.toLocaleString()} recommended`}
          {loading && <Spinner className="ml-2 inline text-indigo-500" />}
        </span>
        {selecting && (
          <span className="hidden sm:inline">· click to select, shift-click for a range, Esc to finish</span>
        )}
      </div>

      {error && <div className="card border-red-300 p-3 text-sm text-red-700 dark:text-red-400">{error}</div>}
      {!loading && allItems.length === 0 && !error && (
        <div className="card p-10 text-center text-sm text-zinc-500">
          {debouncedQ ? 'No videos match your search.' : viewInfo.empty}
        </div>
      )}
      {recGroups.length > 0 && (
        <section
          aria-label="Recommended"
          className="flex flex-col gap-3 rounded-2xl border border-indigo-200 bg-indigo-50/60 p-3 [overflow-anchor:none] sm:p-4 dark:border-indigo-900/60 dark:bg-indigo-950/20"
        >
          <button
            className="flex items-center gap-2 text-left text-sm font-semibold text-indigo-800 dark:text-indigo-300"
            aria-expanded={recOpen}
            onClick={() => setRecOpen((o) => !o)}
          >
            <StarIcon width={16} height={16} />
            Recommended by your sources
            <span className="hidden font-normal text-indigo-700/80 sm:inline dark:text-indigo-400/80">
              · {recTotal.toLocaleString()} video{recTotal === 1 ? '' : 's'}
              {recGroups.length > 1 && ` in ${recGroups.length} groups`}
              {recItems.length < recTotal && ` (first ${recItems.length.toLocaleString()} shown)`}
            </span>
            <span className="ml-auto text-xs font-normal text-indigo-700 hover:underline dark:text-indigo-400">
              {recOpen ? 'Collapse' : 'Show'}
            </span>
          </button>
          {recOpen &&
            recGroups.map((g) => (
              <section key={g.key} className="flex flex-col gap-3" aria-label={g.title}>
                {(recGroups.length > 1 || g.videos[0].recommend_group !== null) && (
                  <div className="flex items-center gap-3 pt-1 text-xs font-semibold tracking-wide text-indigo-800/80 uppercase dark:text-indigo-300/80">
                    <span className="truncate normal-case">{g.heading}</span>
                    <span className="font-normal normal-case">{g.videos.length.toLocaleString()}</span>
                    <span className="h-px flex-1 bg-indigo-200 dark:bg-indigo-900/60" />
                  </div>
                )}
                <div className="grid grid-cols-1 gap-3 min-[460px]:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 2xl:grid-cols-5">
                  {g.videos.map((v) => (
                    <VideoCard
                      key={v.id}
                      video={v}
                      selecting={selecting}
                      selected={selected.has(v.id)}
                      onToggleSelect={toggleSelect}
                      onStatus={onStatus}
                      onUnignore={onUnignore}
                      onPlay={setPlaying}
                    />
                  ))}
                </div>
                {g.complete && (
                  <SectionFooter
                    index={0}
                    section={g}
                    scopeLabel={g.title}
                    previousLabel=""
                    own={footerCounts(g.videos)}
                    upTo={footerCounts(g.videos)}
                    canHide
                    canKeep
                    selecting={selecting}
                    busy={busy}
                    onStartSelecting={() => setSelecting(true)}
                    onHide={() => hideGroup(g)}
                    onPick={(status) => pickGroup(status, g)}
                  />
                )}
              </section>
            ))}
        </section>
      )}
      {recGroups.length > 0 && items.length > 0 && (
        <div className="flex items-center gap-3 pt-2 text-xs font-semibold tracking-wide text-zinc-500 uppercase">
          <span>All other videos</span>
          <span className="h-px flex-1 bg-zinc-200 dark:bg-zinc-800" />
        </div>
      )}
      {/* overflow-anchor: scroll positions across bulk changes are kept by `scrollAnchor` */}
      <div className="flex flex-col gap-4 [overflow-anchor:none]">
        {sections.map((section, i) => {
          const labels = scopeLabels(i)
          return (
            <section key={section.key} className="flex flex-col gap-3" aria-label={section.heading ?? 'Section 1'}>
              {section.heading && (
                <div
                  className={`flex items-center gap-3 text-xs font-semibold tracking-wide text-zinc-500 uppercase ${i > 0 ? 'pt-2' : ''}`}
                >
                  <span>{section.heading}</span>
                  <span className="h-px flex-1 bg-zinc-200 dark:bg-zinc-800" />
                </div>
              )}
              <div className="grid grid-cols-1 gap-3 min-[460px]:grid-cols-2 md:grid-cols-3 xl:grid-cols-4 2xl:grid-cols-5">
                {section.videos.map((v) => (
                  <VideoCard
                    key={v.id}
                    video={v}
                    selecting={selecting}
                    selected={selected.has(v.id)}
                    onToggleSelect={toggleSelect}
                    onStatus={onStatus}
                    onUnignore={onUnignore}
                    onPlay={setPlaying}
                  />
                ))}
              </div>
              {section.complete && (
                <SectionFooter
                  index={i}
                  section={section}
                  scopeLabel={labels.scope}
                  previousLabel={labels.previous}
                  own={footerCounts(section.videos)}
                  upTo={footerCounts(items.slice(0, section.start + section.videos.length))}
                  canHide={view !== 'dismissed'}
                  canKeep={view !== 'later'}
                  selecting={selecting}
                  busy={busy}
                  onStartSelecting={() => setSelecting(true)}
                  onHide={(includePrevious) => hideSections(i, includePrevious)}
                  onPick={(status, includePrevious) => pickSections(status, i, includePrevious)}
                />
              )}
            </section>
          )
        })}
      </div>
      {hasMore && (
        <div ref={sentinel} className="flex justify-center py-4">
          <button className="btn" disabled={loading} onClick={() => void load(items.length)}>
            {loading ? <Spinner /> : null} Load more
          </button>
        </div>
      )}

      {(allItems.length > 0 || selecting) && (
        <div className="fixed inset-x-0 bottom-0 z-40 border-t border-zinc-200 bg-white/95 px-3 pt-3 pb-[max(0.75rem,env(safe-area-inset-bottom))] shadow-[0_-4px_16px_rgba(0,0,0,0.08)] backdrop-blur lg:left-64 dark:border-zinc-800 dark:bg-zinc-900/95">
          <div className="mx-auto flex max-w-6xl flex-wrap items-center gap-2">
            <div className="mr-auto flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 text-sm">
              {selecting ? (
                <>
                  <span className="font-medium">{n} selected</span>
                  <button
                    className="text-indigo-600 hover:underline dark:text-indigo-400"
                    onClick={() => setSelected(new Set(allItems.map((v) => v.id)))}
                  >
                    All loaded ({allItems.length})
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
                  {(total + recTotal).toLocaleString()} video{total + recTotal === 1 ? '' : 's'} · select videos to
                  schedule, keep or hide them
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
                      title="Keep the selected videos for later, without downloading or hiding them"
                      onClick={() => changeStatus({ later: selectedIds }, `Marked ${n} for later`)}
                    >
                      <ClockIcon width={15} height={15} /> Watch later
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
                      onClick={() => void pickAll('scheduled')}
                    >
                      {busy ? <Spinner /> : <DownloadIcon width={15} height={15} />} Schedule {n}, hide {restIds.length}{' '}
                      others
                    </button>
                    <button
                      className="btn"
                      disabled={busy || n === 0}
                      title="Keep the selected videos for later and hide every other video you have seen in this list"
                      onClick={() => void pickAll('later')}
                    >
                      {busy ? <Spinner /> : <ClockIcon width={15} height={15} />} Watch later {n}, hide {restIds.length}{' '}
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
                    {view !== 'later' && (
                      <button
                        className="btn"
                        disabled={busy || n === 0}
                        title="Keep the selected videos for later, without downloading or hiding them"
                        onClick={() => changeStatus({ later: selectedIds }, `Marked ${n} for later`)}
                      >
                        <ClockIcon width={15} height={15} /> Watch later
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
      {playing && (
        <Player
          video={playing}
          selection={
            selecting
              ? { selected: selected.has(playing.id), onToggle: () => toggleSelect(playing, false) }
              : undefined
          }
          onStatus={onStatus}
          onClose={closePlayer}
        />
      )}
    </div>
  )
}
