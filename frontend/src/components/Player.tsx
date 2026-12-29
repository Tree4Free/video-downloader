import { useCallback, useEffect, useRef, useState } from 'react'
import type Hls from 'hls.js'
import { api, type StreamOption, type Video, type VideoStatus } from '../api'
import { errorMessage } from '../state'
import { CheckIcon, ClockIcon, CloseIcon, DownloadIcon, ExternalIcon, EyeOffIcon, Spinner, UndoIcon } from './Icons'

/** When a stream worked for this long (ms), an error is worth looking it up again. */
const STABLE_AFTER = 30_000

/** Plays a stream in the video element, returns a function that stops it and frees the connection. */
function attach(el: HTMLVideoElement, stream: StreamOption, onError: () => void): () => void {
  let hls: Hls | null = null
  let stopped = false
  const playSrc = () => {
    el.addEventListener('error', onError)
    el.src = stream.url
  }
  if (stream.kind === 'file') playSrc()
  else
    // only loaded when needed, it is about as large as the rest of the app
    import('hls.js').then(
      ({ default: Hls }) => {
        if (stopped) return
        if (!Hls.isSupported()) return playSrc() // iPhones play HLS natively
        hls = new Hls()
        hls.on(Hls.Events.ERROR, (_, data) => {
          if (data.fatal) onError()
        })
        hls.loadSource(stream.url)
        hls.attachMedia(el)
      },
      () => {
        if (!stopped) onError()
      },
    )
  return () => {
    stopped = true
    el.removeEventListener('error', onError)
    hls?.destroy()
    el.removeAttribute('src')
    el.load()
  }
}

interface PlayerProps {
  video: Video
  /** set in select mode: the player then offers to select the video instead of changing its status */
  selection?: { selected: boolean; onToggle: () => void }
  onStatus: (v: Video, status: VideoStatus) => void
  onClose: () => void
}

/** Watches a video through the server. Whether to download it stays a separate decision. */
export function Player({ video, selection, onStatus, onClose }: PlayerProps) {
  const [streams, setStreams] = useState<StreamOption[] | null>(null)
  const [index, setIndex] = useState(0)
  const [error, setError] = useState<string | null>(null)
  const [waiting, setWaiting] = useState(true)
  const element = useRef<HTMLVideoElement>(null)
  const dialog = useRef<HTMLDivElement>(null)
  const request = useRef<AbortController | null>(null)
  /** playback position, kept when the stream is replaced */
  const position = useRef(0)
  const refreshed = useRef(false)
  /** whether the user started playback: it never starts by itself, but continues when the stream is replaced */
  const playing = useRef(false)

  const open = useCallback(
    async (refresh: boolean) => {
      request.current?.abort()
      const ctrl = new AbortController()
      request.current = ctrl
      refreshed.current = refresh
      setStreams(null)
      setError(null)
      setWaiting(true)
      try {
        const info = await api.openStream(video.id, refresh, ctrl.signal)
        if (!ctrl.signal.aborted) setStreams(info.streams)
      } catch (e) {
        if (!ctrl.signal.aborted) setError(errorMessage(e))
      }
    },
    [video.id],
  )

  useEffect(() => {
    position.current = 0
    playing.current = false
    setIndex(0)
    void open(false)
    // closing the player also stops a running lookup on the server
    return () => request.current?.abort()
  }, [open])

  const stream = streams?.[Math.min(index, streams.length - 1)]
  const hasNext = streams !== null && index + 1 < streams.length
  useEffect(() => {
    const el = element.current
    if (!el || !stream) return
    setWaiting(playing.current)
    const startAt = position.current
    let restored = false
    let failed = false
    const onMetadata = () => {
      if (startAt > 0) el.currentTime = startAt
      restored = true
      if (playing.current) void el.play().catch(() => setWaiting(false))
    }
    const attached = Date.now()
    const onTime = () => {
      if (!restored) return
      position.current = el.currentTime
      if (Date.now() - attached > STABLE_AFTER) refreshed.current = false
    }
    const onError = () => {
      if (failed) return
      failed = true
      // stream URLs expire: look them up again first, then try the other qualities
      if (!refreshed.current) void open(true)
      else if (hasNext) setIndex((i) => i + 1)
      else setError('This video could not be played in the browser.')
    }
    const onPlay = () => {
      playing.current = true
    }
    const onPause = () => {
      // browsers also pause after an error, which is not the user's doing
      if (failed || el.error) return
      playing.current = false
      setWaiting(false)
    }
    el.addEventListener('play', onPlay)
    el.addEventListener('pause', onPause)
    el.addEventListener('loadedmetadata', onMetadata)
    el.addEventListener('timeupdate', onTime)
    el.addEventListener('seeking', onTime) // the target counts even if loading it fails
    const detach = attach(el, stream, onError)
    return () => {
      el.removeEventListener('play', onPlay)
      el.removeEventListener('pause', onPause)
      el.removeEventListener('loadedmetadata', onMetadata)
      el.removeEventListener('timeupdate', onTime)
      el.removeEventListener('seeking', onTime)
      detach()
    }
  }, [stream, hasNext, open])

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !document.fullscreenElement) onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  useEffect(() => {
    const before = document.activeElement
    const root = document.documentElement
    dialog.current?.focus()
    root.style.overflow = 'hidden'
    return () => {
      root.style.overflow = ''
      if (before instanceof HTMLElement) before.focus({ preventScroll: true })
    }
  }, [])

  const toggle = (status: VideoStatus) => onStatus(video, video.status === status ? 'new' : status)

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/80 sm:p-6"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose()
      }}
    >
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label={`Watch ${video.title}`}
        tabIndex={-1}
        className="flex max-h-full w-full max-w-5xl flex-col overflow-y-auto bg-white outline-none sm:rounded-xl dark:bg-zinc-900"
      >
        <div className="flex items-start gap-2 p-3">
          <h2 className="line-clamp-2 min-w-0 flex-1 text-sm leading-snug font-medium sm:text-base">{video.title}</h2>
          <button
            className="shrink-0 rounded p-1 text-zinc-500 hover:bg-zinc-100 dark:hover:bg-zinc-800"
            aria-label="Close player"
            onClick={onClose}
          >
            <CloseIcon />
          </button>
        </div>
        <div className="relative aspect-video max-h-[75vh] w-full shrink-0 bg-black">
          <video
            ref={element}
            className="h-full w-full"
            controls={!!stream && !error}
            preload="metadata"
            poster={video.thumbnails.length > 0 ? `/api/videos/${video.id}/thumbnail` : undefined}
            playsInline
            onPlaying={() => setWaiting(false)}
            onCanPlay={() => setWaiting(false)}
            onWaiting={() => setWaiting(true)}
          />
          {error ? (
            <div className="absolute inset-0 flex flex-col items-center justify-center gap-3 overflow-y-auto bg-black p-4 text-center text-sm text-zinc-200">
              <p role="alert" className="max-w-xl break-words">
                {error}
              </p>
              <button
                className="btn"
                onClick={() => {
                  setIndex(0)
                  void open(true)
                }}
              >
                Try again
              </button>
            </div>
          ) : (
            waiting && (
              <div className="pointer-events-none absolute inset-0 flex items-center justify-center gap-2 text-sm text-zinc-200">
                <Spinner /> {stream ? 'Loading…' : 'Looking up the stream…'}
              </div>
            )
          )}
        </div>
        <div className="flex flex-wrap items-center gap-2 p-3">
          {streams && streams.length > 1 && (
            <select
              className="field w-auto"
              aria-label="Quality"
              value={Math.min(index, streams.length - 1)}
              onChange={(e) => {
                setError(null)
                setIndex(Number(e.target.value))
              }}
            >
              {streams.map((s, i) => (
                <option key={s.url} value={i}>
                  {s.label}
                </option>
              ))}
            </select>
          )}
          <a className="btn" href={video.url} target="_blank" rel="noreferrer">
            <ExternalIcon width={15} height={15} /> Page
          </a>
          {selection ? (
            <button
              className={`btn ml-auto ${selection.selected ? '' : 'btn-primary'}`}
              aria-pressed={selection.selected}
              onClick={selection.onToggle}
            >
              <CheckIcon width={15} height={15} /> {selection.selected ? 'Selected' : 'Select'}
            </button>
          ) : (
            !video.ignored && (
              <div className="ml-auto flex flex-wrap gap-2">
                <button className="btn" onClick={() => toggle('dismissed')}>
                  {video.status === 'dismissed' ? (
                    <>
                      <UndoIcon width={15} height={15} /> Restore
                    </>
                  ) : (
                    <>
                      <EyeOffIcon width={15} height={15} /> Hide
                    </>
                  )}
                </button>
                <button className="btn" onClick={() => toggle('later')}>
                  {video.status === 'later' ? (
                    <>
                      <UndoIcon width={15} height={15} /> Remove from watch later
                    </>
                  ) : (
                    <>
                      <ClockIcon width={15} height={15} /> Watch later
                    </>
                  )}
                </button>
                <button
                  className={`btn ${video.status === 'scheduled' ? '' : 'btn-primary'}`}
                  onClick={() => toggle('scheduled')}
                >
                  {video.status === 'scheduled' ? (
                    <>
                      <UndoIcon width={15} height={15} /> Remove from download queue
                    </>
                  ) : (
                    <>
                      <DownloadIcon width={15} height={15} /> Schedule download
                    </>
                  )}
                </button>
              </div>
            )
          )}
        </div>
      </div>
    </div>
  )
}
