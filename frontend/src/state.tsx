import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { api, type Source } from './api'

interface Toast {
  id: number
  kind: 'info' | 'success' | 'error'
  text: string
}

interface AppState {
  sources: Source[]
  sourcesLoaded: boolean
  refreshSources: () => Promise<void>
  toast: (text: string, kind?: Toast['kind']) => void
  /** bumped whenever cataloged videos may have changed */
  catalogVersion: number
  bumpCatalog: () => void
}

const Ctx = createContext<AppState | null>(null)

export function AppProvider({ children }: { children: ReactNode }) {
  const [sources, setSources] = useState<Source[]>([])
  const [sourcesLoaded, setLoaded] = useState(false)
  const [toasts, setToasts] = useState<Toast[]>([])
  const [catalogVersion, setCatalogVersion] = useState(0)
  const prevActive = useRef<Set<string>>(new Set())
  const nextId = useRef(1)

  const toast = useCallback((text: string, kind: Toast['kind'] = 'info') => {
    const id = nextId.current++
    setToasts((t) => [...t, { id, kind, text }])
    setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), kind === 'error' ? 8000 : 4000)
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

  const anyActive = sources.some((s) => s.active_run)
  useEffect(() => {
    void refreshSources()
    const t = setInterval(() => void refreshSources(), anyActive ? 1500 : 10000)
    return () => clearInterval(t)
  }, [refreshSources, anyActive])

  const value = useMemo(
    () => ({ sources, sourcesLoaded, refreshSources, toast, catalogVersion, bumpCatalog }),
    [sources, sourcesLoaded, refreshSources, toast, catalogVersion, bumpCatalog],
  )

  return (
    <Ctx.Provider value={value}>
      {children}
      <div className="pointer-events-none fixed inset-x-0 bottom-0 z-50 flex flex-col items-center gap-2 p-4 sm:items-end">
        {toasts.map((t) => (
          <div
            key={t.id}
            className={`pointer-events-auto max-w-md rounded-lg px-4 py-2 text-sm shadow-lg ${
              t.kind === 'error'
                ? 'bg-red-600 text-white'
                : t.kind === 'success'
                  ? 'bg-emerald-600 text-white'
                  : 'bg-zinc-800 text-white dark:bg-zinc-700'
            }`}
          >
            {t.text}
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
