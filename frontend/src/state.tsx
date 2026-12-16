import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { api, DEFAULT_APP_SETTINGS, type AppSettings, type DownloadCounts, type Source } from './api'

interface ToastAction {
  label: string
  onClick: () => void
}

interface Toast {
  id: number
  kind: 'info' | 'success' | 'error'
  text: string
  action?: ToastAction
}

interface AppState {
  sources: Source[]
  sourcesLoaded: boolean
  refreshSources: () => Promise<void>
  toast: (text: string, kind?: Toast['kind'], action?: ToastAction) => void
  /** bumped whenever cataloged videos may have changed */
  catalogVersion: number
  bumpCatalog: () => void
  /** global settings (defaults until loaded) */
  appSettings: AppSettings
  setAppSettings: (s: AppSettings) => void
  /** number of download jobs per state (null until loaded) */
  downloadCounts: DownloadCounts | null
  refreshDownloadCounts: () => Promise<void>
}

const Ctx = createContext<AppState | null>(null)

export function AppProvider({ children }: { children: ReactNode }) {
  const [sources, setSources] = useState<Source[]>([])
  const [sourcesLoaded, setLoaded] = useState(false)
  const [toasts, setToasts] = useState<Toast[]>([])
  const [catalogVersion, setCatalogVersion] = useState(0)
  const [appSettings, setAppSettings] = useState<AppSettings>(DEFAULT_APP_SETTINGS)
  const [downloadCounts, setDownloadCounts] = useState<DownloadCounts | null>(null)
  const prevActive = useRef<Set<string>>(new Set())
  const nextId = useRef(1)

  const toast = useCallback((text: string, kind: Toast['kind'] = 'info', action?: ToastAction) => {
    const id = nextId.current++
    setToasts((t) => [...t, { id, kind, text, action }])
    const ms = kind === 'error' ? 8000 : action ? 10000 : 4000
    setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), ms)
  }, [])

  const bumpCatalog = useCallback(() => setCatalogVersion((v) => v + 1), [])

  const refreshSources = useCallback(async () => {
    try {
      const s = await api.sources()
      setSources(s)
      setLoaded(true)
      // a run finished since the last poll -> catalog changed
      const active = new Set(s.filter((x) => x.active_run).map((x) => x.id))
      for (const id of prevActive.current) {
        if (!active.has(id)) {
          setCatalogVersion((v) => v + 1)
          break
        }
      }
      prevActive.current = active
    } catch (e) {
      setLoaded(true)
      console.error(e)
    }
  }, [])

  const refreshDownloadCounts = useCallback(async () => {
    try {
      setDownloadCounts((await api.downloads('active', 1)).counts)
    } catch (e) {
      console.error(e)
    }
  }, [])

  const downloading = (downloadCounts?.downloading ?? 0) + (downloadCounts?.queued ?? 0) > 0
  useEffect(() => {
    void refreshDownloadCounts()
    const t = setInterval(() => void refreshDownloadCounts(), downloading ? 3000 : 10000)
    return () => clearInterval(t)
  }, [refreshDownloadCounts, downloading])

  useEffect(() => {
    api.appSettings().then(setAppSettings, (e) => console.error(e))
  }, [])

  const anyActive = sources.some((s) => s.active_run)
  useEffect(() => {
    void refreshSources()
    const t = setInterval(() => void refreshSources(), anyActive ? 1500 : 10000)
    return () => clearInterval(t)
  }, [refreshSources, anyActive])

  const value = useMemo(
    () => ({
      sources,
      sourcesLoaded,
      refreshSources,
      toast,
      catalogVersion,
      bumpCatalog,
      appSettings,
      setAppSettings,
      downloadCounts,
      refreshDownloadCounts,
    }),
    [
      sources,
      sourcesLoaded,
      refreshSources,
      toast,
      catalogVersion,
      bumpCatalog,
      appSettings,
      downloadCounts,
      refreshDownloadCounts,
    ],
  )

  return (
    <Ctx.Provider value={value}>
      {children}
      <div className="pointer-events-none fixed inset-x-0 top-14 z-50 flex flex-col items-center gap-2 p-4 sm:top-auto sm:bottom-20 sm:items-end lg:top-auto">
        {toasts.map((t) => (
          <div
            key={t.id}
            className={`pointer-events-auto flex max-w-md items-center gap-3 rounded-lg px-4 py-2 text-sm shadow-lg ${
              t.kind === 'error'
                ? 'bg-red-600 text-white'
                : t.kind === 'success'
                  ? 'bg-emerald-600 text-white'
                  : 'bg-zinc-800 text-white dark:bg-zinc-700'
            }`}
          >
            <span>{t.text}</span>
            {t.action && (
              <button
                className="shrink-0 rounded px-2 py-0.5 font-semibold underline-offset-2 hover:underline"
                onClick={() => {
                  t.action!.onClick()
                  setToasts((all) => all.filter((x) => x.id !== t.id))
                }}
              >
                {t.action.label}
              </button>
            )}
          </div>
        ))}
      </div>
    </Ctx.Provider>
  )
}

export function useApp(): AppState {
  const c = useContext(Ctx)
  if (!c) throw new Error('useApp outside provider')
  return c
}

export function errorMessage(e: unknown): string {
  return e instanceof Error ? e.message : String(e)
}
