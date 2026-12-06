import { useRef, useState } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { api } from '../api'
import { CodeEditor, SCRIPT_TEMPLATE } from '../components/CodeEditor'
import { PlusIcon, RefreshIcon, SourceIcon, Spinner, UploadIcon } from '../components/Icons'
import { compactNumber, relativeTime } from '../format'
import { errorMessage, useApp } from '../state'

export function SourcesPage() {
  const { sources, refreshSources, toast } = useApp()
  const navigate = useNavigate()
  const [busy, setBusy] = useState<string | null>(null)
  const [uploadId, setUploadId] = useState('')
  const [uploadError, setUploadError] = useState<string | null>(null)
  const fileRef = useRef<HTMLInputElement>(null)

  const reload = async () => {
    setBusy('reload')
    try {
      await api.reload()
      await refreshSources()
      toast('Sources reloaded from disk', 'success')
    } catch (e) {
      toast(errorMessage(e), 'error')
    } finally {
      setBusy(null)
    }
  }

  const upload = async () => {
    const file = fileRef.current?.files?.[0]
    if (!file) return
    const form = new FormData()
    form.append('file', file)
    if (uploadId.trim()) form.append('id', uploadId.trim())
    setBusy('upload')
    setUploadError(null)
    try {
      const s = await api.upload(form)
      await refreshSources()
      toast(`Installed ${s.name}`, 'success')
      navigate(`/sources/${s.id}/configure`)
    } catch (e) {
      setUploadError(errorMessage(e))
    } finally {
      setBusy(null)
    }
  }

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-center gap-2">
        <h1 className="mr-auto text-xl font-semibold">Video sources</h1>
        <button className="btn" onClick={reload} disabled={!!busy}>
          {busy === 'reload' ? <Spinner /> : <RefreshIcon width={15} height={15} />} Reload from disk
        </button>
        <Link className="btn btn-primary" to="/sources/new">
          <PlusIcon width={15} height={15} /> New script
        </Link>
      </div>

      <div className="grid gap-3 md:grid-cols-2 2xl:grid-cols-3">
        {sources.map((s) => (
          <Link key={s.id} to={`/sources/${s.id}`} className="card flex flex-col gap-2 p-4 transition hover:border-indigo-400">
            <div className="flex items-center gap-2.5">
              <SourceIcon url={s.icon_url} name={s.name} size={28} />
              <div className="min-w-0 flex-1">
                <div className="truncate font-medium">{s.name}</div>
                <div className="truncate font-mono text-xs text-zinc-500">
                  {s.id}
                  {s.version ? ` · v${s.version}` : ''}
                </div>
              </div>
              {s.active_run && <Spinner className="text-indigo-500" />}
            </div>
            {s.description && <p className="line-clamp-2 text-sm text-zinc-600 dark:text-zinc-400">{s.description}</p>}
            {s.error && <pre className="code max-h-24 overflow-hidden text-red-700 dark:text-red-400">{s.error}</pre>}
            <div className="mt-auto flex flex-wrap gap-x-3 text-xs text-zinc-500">
              <span>{compactNumber(s.stats.total)} cataloged</span>
              <span>{compactNumber(s.stats.ignored)} ignored</span>
              <span>last run {relativeTime(s.last_run_at)}</span>
              {s.settings.schedule_enabled && <span>auto every {s.settings.schedule_interval_minutes} min</span>}
            </div>
          </Link>
        ))}
      </div>

      <section className="card flex flex-col gap-3 p-4 sm:p-5">
        <div>
          <h2 className="font-semibold">Install a source</h2>
          <p className="text-sm text-zinc-500">
            Upload a <code>.rn</code> script or a <code>.zip</code> containing <code>source.rn</code> plus assets (e.g.{' '}
            <code>config.schema.json</code>, icons). Sources can also be dropped into the sources directory on disk — they are
            picked up automatically.
          </p>
        </div>
        <div className="flex flex-col gap-2 sm:flex-row">
          <input ref={fileRef} type="file" accept=".rn,.zip" className="field" />
          <input
            className="field sm:w-56"
            placeholder="id (default: file name)"
            value={uploadId}
            onChange={(e) => setUploadId(e.target.value)}
          />
          <button className="btn btn-primary shrink-0" onClick={upload} disabled={!!busy}>
            {busy === 'upload' ? <Spinner /> : <UploadIcon width={15} height={15} />} Install
          </button>
        </div>
        {uploadError && <pre className="code text-red-700 dark:text-red-400">{uploadError}</pre>}
      </section>
    </div>
  )
}

export function NewSourcePage() {
  const { refreshSources, toast } = useApp()
  const navigate = useNavigate()
  const [id, setId] = useState('')
  const [content, setContent] = useState(SCRIPT_TEMPLATE)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const create = async () => {
    setBusy(true)
    setError(null)
    try {
      await api.saveScript(id.trim(), content)
      await refreshSources()
      toast('Source created', 'success')
      navigate(`/sources/${id.trim()}/configure`)
    } catch (e) {
      setError(errorMessage(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="flex flex-col gap-4">
      <h1 className="text-xl font-semibold">New source script</h1>
      <div className="flex flex-col gap-2 sm:flex-row">
        <input
          className="field font-mono sm:w-72"
          placeholder="source id, e.g. my-site"
          value={id}
          onChange={(e) => setId(e.target.value.toLowerCase())}
        />
        <button className="btn btn-primary" disabled={busy || !/^[a-z0-9_-]+$/.test(id.trim())} onClick={create}>
          {busy && <Spinner />} Create source
        </button>
      </div>
      {error && <pre className="code text-red-700 dark:text-red-400">{error}</pre>}
      <CodeEditor value={content} onChange={setContent} onSave={create} />
    </div>
  )
}
