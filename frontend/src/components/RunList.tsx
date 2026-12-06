import { useEffect, useState } from 'react'
import { api, type Run } from '../api'
import { dateTime, relativeTime } from '../format'
import { useApp } from '../state'
import { Spinner } from './Icons'

const statusStyle: Record<Run['status'], string> = {
  running: 'bg-indigo-100 text-indigo-700 dark:bg-indigo-950 dark:text-indigo-300',
  success: 'bg-emerald-100 text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300',
  error: 'bg-red-100 text-red-700 dark:bg-red-950 dark:text-red-300',
  cancelled: 'bg-amber-100 text-amber-700 dark:bg-amber-950 dark:text-amber-300',
}

export function RunStatus({ status }: { status: Run['status'] }) {
  return <span className={`badge ${statusStyle[status]}`}>{status}</span>
}

function RunDetail({ id, running }: { id: number; running: boolean }) {
  const [run, setRun] = useState<Run | null>(null)
  useEffect(() => {
    let alive = true
    const load = () => api.run(id).then((r) => alive && setRun(r))
    void load()
    if (!running) return () => void (alive = false)
    const t = setInterval(load, 1500)
    return () => {
      alive = false
      clearInterval(t)
    }
  }, [id, running])
  if (!run) return <Spinner />
  return (
    <div className="flex flex-col gap-2">
      {run.error && <pre className="code text-red-700 dark:text-red-400">{run.error}</pre>}
      <pre className="code max-h-96 overflow-auto">{run.log || 'no log output'}</pre>
    </div>
  )
}

export function RunList({ source }: { source: string }) {
  const { sources } = useApp()
  const active = sources.find((s) => s.id === source)?.active_run
  const [runs, setRuns] = useState<Run[]>([])
  const [open, setOpen] = useState<number | null>(null)

  useEffect(() => {
    let alive = true
    const load = () => api.runs(source, 50).then((r) => alive && setRuns(r))
    void load()
    const t = setInterval(load, active ? 1500 : 10000)
    return () => {
      alive = false
      clearInterval(t)
    }
  }, [source, active])

  if (runs.length === 0) return <div className="card p-6 text-center text-sm text-zinc-500">No runs yet.</div>

  return (
    <div className="card divide-y divide-zinc-200 dark:divide-zinc-800">
      {runs.map((r) => (
        <div key={r.id}>
          <button
            className="flex w-full flex-wrap items-center gap-x-3 gap-y-1 px-4 py-3 text-left text-sm hover:bg-zinc-50 dark:hover:bg-zinc-800/50"
            onClick={() => setOpen(open === r.id ? null : r.id)}
          >
            <RunStatus status={r.status} />
            <span className="font-medium">{r.mode}</span>
            <span className="text-zinc-500" title={dateTime(r.started_at)}>
              {relativeTime(r.started_at)}
              {r.trigger === 'schedule' ? ' · scheduled' : ''}
            </span>
            <span className="ml-auto text-zinc-600 dark:text-zinc-400">
              {r.pages} page{r.pages === 1 ? '' : 's'} · {r.videos_seen} seen · <b>{r.videos_new} new</b>
              {r.videos_ignored > 0 ? ` · ${r.videos_ignored} ignored` : ''}
            </span>
            {(r.stop_reason || r.error) && (
              <span className="w-full truncate text-xs text-zinc-500">
                {r.error ? r.error.split('\n')[0] : `stopped: ${r.stop_reason}`}
              </span>
            )}
          </button>
          {open === r.id && (
            <div className="px-4 pb-4">
              <RunDetail id={r.id} running={r.status === 'running'} />
            </div>
          )}
        </div>
      ))}
    </div>
  )
}
