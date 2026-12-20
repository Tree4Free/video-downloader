import { useEffect, useState, type ReactNode } from 'react'
import { Link, NavLink, useLocation } from 'react-router-dom'
import { useApp } from '../state'
import { compactNumber } from '../format'
import {
  ClockIcon,
  CloseIcon,
  CodeIcon,
  DownloadIcon,
  EyeOffIcon,
  GridIcon,
  InboxIcon,
  MenuIcon,
  SettingsIcon,
  SourceIcon,
  Spinner,
} from './Icons'

function navClass({ isActive }: { isActive: boolean }) {
  return `flex items-center gap-2.5 rounded-lg px-2.5 py-2 text-sm transition ${
    isActive
      ? 'bg-indigo-50 font-medium text-indigo-700 dark:bg-indigo-950/60 dark:text-indigo-300'
      : 'text-zinc-700 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-800/70'
  }`
}

/** Link to a view of the global video list (the view lives in the query string). */
function ViewLink({ view, icon, label, count }: { view: string; icon: ReactNode; label: string; count: number }) {
  const location = useLocation()
  const current = location.pathname === '/' ? (new URLSearchParams(location.search).get('view') ?? 'review') : null
  return (
    <Link to={view === 'review' ? '/' : `/?view=${view}`} className={navClass({ isActive: current === view })}>
      {icon}
      <span className="flex-1">{label}</span>
      {count > 0 && <span className="text-xs text-zinc-500">{compactNumber(count)}</span>}
    </Link>
  )
}

function Sidebar() {
  const { sources, sourcesLoaded, downloadCounts } = useApp()
  const dc = downloadCounts
  const sum = (f: (s: (typeof sources)[number]) => number) => sources.reduce((n, s) => n + f(s), 0)
  return (
    <nav className="flex h-full flex-col gap-1 overflow-y-auto p-3">
      <ViewLink view="review" icon={<GridIcon />} label="To review" count={sum((s) => s.stats.new)} />
      <ViewLink view="scheduled" icon={<DownloadIcon />} label="Download queue" count={sum((s) => s.stats.scheduled)} />
      <ViewLink view="later" icon={<ClockIcon />} label="Watch later" count={sum((s) => s.stats.later)} />
      <ViewLink view="dismissed" icon={<EyeOffIcon />} label="Hidden" count={sum((s) => s.stats.dismissed)} />
      <NavLink to="/downloads" end className={navClass}>
        {dc && dc.downloading > 0 ? <Spinner className="text-indigo-500" /> : <InboxIcon />}
        <span className="flex-1">Downloads</span>
        {dc && dc.failed > 0 && (
          <span className="badge bg-red-100 text-red-700 dark:bg-red-950 dark:text-red-300" title={`${dc.failed} failed`}>
            {compactNumber(dc.failed)}
          </span>
        )}
        {dc && dc.queued + dc.downloading > 0 && (
          <span className="text-xs text-zinc-500" title={`${dc.downloading} running, ${dc.queued} waiting`}>
            {compactNumber(dc.queued + dc.downloading)}
          </span>
        )}
      </NavLink>
      <NavLink to="/sources" end className={navClass}>
        <CodeIcon />
        <span className="flex-1">Manage sources</span>
      </NavLink>
      <NavLink to="/settings" end className={navClass}>
        <SettingsIcon />
        <span className="flex-1">Settings</span>
      </NavLink>
      <div className="mt-4 mb-1 px-2.5 text-xs font-semibold tracking-wide text-zinc-500 uppercase">Sources</div>
      {!sourcesLoaded && <div className="px-2.5 text-sm text-zinc-500">Loading…</div>}
      {sourcesLoaded && sources.length === 0 && (
        <div className="px-2.5 text-sm text-zinc-500">No sources yet.</div>
      )}
      {sources.map((s) => (
        <NavLink key={s.id} to={`/sources/${s.id}`} className={navClass} title={s.description}>
          <SourceIcon url={s.icon_url} name={s.name} />
          <span className={`min-w-0 flex-1 truncate ${!s.enabled ? 'opacity-50' : ''}`}>{s.name}</span>
          {s.active_run ? (
            <Spinner className="text-indigo-500" />
          ) : !s.loaded ? (
            <span className="badge bg-red-100 text-red-700 dark:bg-red-950 dark:text-red-300">error</span>
          ) : s.stats.new > 0 ? (
            <span
              className="badge bg-indigo-100 text-indigo-700 dark:bg-indigo-950 dark:text-indigo-300"
              title={`${s.stats.new} to review`}
            >
              {compactNumber(s.stats.new)}
            </span>
          ) : null}
        </NavLink>
      ))}
    </nav>
  )
}

export function Layout({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false)
  const location = useLocation()
  useEffect(() => setOpen(false), [location.pathname])

  return (
    <div className="flex min-h-dvh">
      {/* desktop sidebar */}
      <aside className="sticky top-0 hidden h-dvh w-64 shrink-0 flex-col border-r border-zinc-200 bg-white lg:flex dark:border-zinc-800 dark:bg-zinc-900">
        <div className="flex h-14 items-center gap-2 border-b border-zinc-200 px-4 font-semibold dark:border-zinc-800">
          <img src="/favicon.svg" alt="" width={22} height={22} />
          Video Catalog
        </div>
        <Sidebar />
      </aside>

      {/* mobile drawer */}
      {open && (
        <div className="fixed inset-0 z-40 lg:hidden">
          <div className="absolute inset-0 bg-black/40" onClick={() => setOpen(false)} />
          <aside className="absolute inset-y-0 left-0 flex w-72 max-w-[85vw] flex-col bg-white shadow-xl dark:bg-zinc-900">
            <div className="flex h-14 items-center justify-between border-b border-zinc-200 px-4 font-semibold dark:border-zinc-800">
              <span className="flex items-center gap-2">
                <img src="/favicon.svg" alt="" width={22} height={22} />
                Video Catalog
              </span>
              <button className="btn border-0 shadow-none" onClick={() => setOpen(false)} aria-label="Close menu">
                <CloseIcon />
              </button>
            </div>
            <Sidebar />
          </aside>
        </div>
      )}

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="sticky top-0 z-30 flex h-14 items-center gap-3 border-b border-zinc-200 bg-white/90 px-3 backdrop-blur lg:hidden dark:border-zinc-800 dark:bg-zinc-900/90">
          <button className="btn border-0 shadow-none" onClick={() => setOpen(true)} aria-label="Open menu">
            <MenuIcon />
          </button>
          <span className="flex items-center gap-2 font-semibold">
            <img src="/favicon.svg" alt="" width={20} height={20} />
            Video Catalog
          </span>
        </header>
        <main className="flex-1 px-3 py-4 sm:px-6 sm:py-6">{children}</main>
      </div>
    </div>
  )
}
