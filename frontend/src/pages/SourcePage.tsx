import { createAjv } from '@jsonforms/core'
import { useCallback, useEffect, useState } from 'react'
import { NavLink, Route, Routes, useNavigate, useParams } from 'react-router-dom'
import { api, type CookieInfo, type DryRunResult, type FormSchema, type Json, type SchemaFile, type SourceDetail } from '../api'
import { CodeEditor } from '../components/CodeEditor'
import { ExternalIcon, PlayIcon, RefreshIcon, SourceIcon, Spinner, StopIcon } from '../components/Icons'
import { RunList } from '../components/RunList'
import { SchemaForm } from '../components/SchemaForm'
import { VideoGrid } from '../components/VideoGrid'
import { compactNumber, relativeTime } from '../format'
import { errorMessage, useApp } from '../state'

function tabClass({ isActive }: { isActive: boolean }) {
  return `shrink-0 border-b-2 px-3 py-2 text-sm font-medium transition ${
    isActive
      ? 'border-indigo-600 text-indigo-700 dark:border-indigo-400 dark:text-indigo-300'
      : 'border-transparent text-zinc-600 hover:text-zinc-900 dark:text-zinc-400 dark:hover:text-zinc-100'
  }`
}

function Actions({ source, onDone }: { source: SourceDetail; onDone: () => void }) {
  const { sources, toast, refreshSources, bumpCatalog } = useApp()
  const live = sources.find((s) => s.id === source.id)
  const active = live?.active_run ?? null
  const [busy, setBusy] = useState<string | null>(null)
  const disabled = !source.loaded || !!active || !!busy

  const run = async (key: string, fn: () => Promise<string>) => {
    setBusy(key)
    try {
      toast(await fn(), 'success')
    } catch (e) {
      toast(errorMessage(e), 'error')
    } finally {
      setBusy(null)
      bumpCatalog()
      void refreshSources()
      onDone()
    }
  }

  const fetchOnce = (fromStart: boolean) =>
    run(fromStart ? 'first' : 'next', async () => {
      const r = await api.fetchOnce(source.id, fromStart)
      if (r.status === 'error') throw new Error(r.error?.split('\n')[0] ?? 'fetch failed')
      return `Fetched ${r.videos_seen} videos, ${r.videos_new} new${r.stop_reason === 'no more pages' ? ' (last page)' : ''}`
    })

  const crawl = (mode: 'update' | 'backfill') =>
    run(mode, async () => {
      await api.crawl(source.id, mode)
      return `${mode === 'update' ? 'Update' : 'Backfill'} crawl started`
    })

  return (
    <div className="flex flex-wrap items-center gap-2">
      <button className="btn" disabled={disabled} onClick={() => fetchOnce(false)} title="Call fetch once, continuing from the stored cursor">
        {busy === 'next' ? <Spinner /> : <PlayIcon width={15} height={15} />} Fetch next page
      </button>
      <button className="btn" disabled={disabled} onClick={() => fetchOnce(true)} title="Call fetch once for the first page">
        {busy === 'first' ? <Spinner /> : <PlayIcon width={15} height={15} />} Fetch first page
      </button>
      <button
        className="btn btn-primary"
        disabled={disabled}
        onClick={() => crawl('update')}
        title="Crawl from the newest videos until pages only contain known videos (or another threshold is reached)"
      >
        <RefreshIcon width={15} height={15} /> Update crawl
      </button>
      <button
        className="btn"
        disabled={disabled}
        onClick={() => crawl('backfill')}
        title="Continue crawling older videos from the stored cursor"
      >
        Backfill
      </button>
      {active && (
        <>
          <span className="flex items-center gap-2 text-sm text-indigo-600 dark:text-indigo-400">
            <Spinner /> {active.mode} run #{active.run_id} running
          </span>
          <button className="btn btn-danger" onClick={() => void api.cancel(source.id)}>
            <StopIcon width={15} height={15} /> Cancel
          </button>
        </>
      )}
    </div>
  )
}

function JsonBlock({ value }: { value: Json | unknown }) {
  return <pre className="code max-h-72 overflow-auto">{JSON.stringify(value, null, 2)}</pre>
}

function ConfigureTab({ source, reload }: { source: SourceDetail; reload: () => void }) {
  const { toast, refreshSources, bumpCatalog } = useApp()
  const navigate = useNavigate()
  const [config, setConfig] = useState<unknown>(source.config)
  const [configErrors, setConfigErrors] = useState(0)
  const [settings, setSettings] = useState<unknown>(source.settings)
  const [settingsSchema, setSettingsSchema] = useState<FormSchema | null>(null)
  const [saving, setSaving] = useState<string | null>(null)

  useEffect(() => {
    void api.settingsSchema().then(setSettingsSchema)
  }, [])
  useEffect(() => setConfig(source.config), [source.config])
  useEffect(() => setSettings(source.settings), [source.settings])

  const act = async (key: string, fn: () => Promise<string | void>) => {
    setSaving(key)
    try {
      const msg = await fn()
      if (msg) toast(msg, 'success')
      reload()
      void refreshSources()
    } catch (e) {
      toast(errorMessage(e), 'error')
    } finally {
      setSaving(null)
    }
  }

  return (
    <div className="grid gap-6 xl:grid-cols-2">
      <section className="card flex flex-col gap-4 p-4 sm:p-5">
        <div>
          <h2 className="font-semibold">Source configuration</h2>
          <p className="text-sm text-zinc-500">Defined by the script's config schema and passed to it as <code>ctx.config</code>.</p>
        </div>
        {source.config_schema ? (
          <SchemaForm
            schema={source.config_schema}
            uischema={source.ui_schema}
            data={config}
            onChange={(d, errs) => {
              setConfig(d)
              setConfigErrors(errs)
            }}
          />
        ) : (
          <p className="text-sm text-zinc-500">The script is not loaded.</p>
        )}
        <div className="flex flex-wrap gap-2">
          <button
            className="btn btn-primary"
            disabled={!!saving || configErrors > 0 || !source.config_schema}
            onClick={() => act('config', async () => {
                await api.saveConfig(source.id, config)
                return 'Configuration saved'
              })}
          >
            {saving === 'config' && <Spinner />} Save configuration
          </button>
          <button className="btn" disabled={!!saving} onClick={() => setConfig(source.default_config ?? {})}>
            Reset to defaults
          </button>
          {source.has_filter && (
            <button
              className="btn"
              disabled={!!saving}
              title="Run should_ignore() over all cataloged videos again (e.g. after changing ignore rules)"
              onClick={() =>
                act('filter', async () => {
                  const r = await api.reapplyFilter(source.id)
                  bumpCatalog()
                  return `Checked ${r.checked}: ${r.newly_ignored} newly ignored, ${r.newly_visible} visible again`
                })
              }
            >
              {saving === 'filter' && <Spinner />} Re-apply ignore rules
            </button>
          )}
          {source.has_recommend && (
            <button
              className="btn"
              disabled={!!saving}
              title="Run recommend() over all cataloged videos again (e.g. after changing recommendation rules)"
              onClick={() =>
                act('recommend', async () => {
                  const r = await api.reapplyRecommendations(source.id)
                  bumpCatalog()
                  return `Checked ${r.checked}: ${r.recommended} recommended (${r.changed} changed)`
                })
              }
            >
              {saving === 'recommend' && <Spinner />} Re-apply recommendations
            </button>
          )}
        </div>
      </section>

      <div className="flex flex-col gap-6">
        <section className="card flex flex-col gap-4 p-4 sm:p-5">
          <div>
            <h2 className="font-semibold">Crawling</h2>
            <p className="text-sm text-zinc-500">
              Thresholds for update/backfill crawls and the automatic schedule.
            </p>
          </div>
          {settingsSchema && (
            <SchemaForm schema={settingsSchema.schema} uischema={settingsSchema.uischema} data={settings} onChange={(d) => setSettings(d)} />
          )}
          <div className="flex flex-wrap items-center gap-2">
            <button
              className="btn btn-primary"
              disabled={!!saving}
              onClick={() => act('settings', async () => {
                  await api.saveSettings(source.id, settings)
                  return 'Crawl settings saved'
                })}
            >
              {saving === 'settings' && <Spinner />} Save crawl settings
            </button>
            <label className="ml-auto flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                className="h-4 w-4 accent-indigo-600"
                checked={source.enabled}
                onChange={(e) => act('enabled', async () => {
                    await api.setEnabled(source.id, e.target.checked)
                  })}
              />
              Source enabled (scheduled crawls)
            </label>
          </div>
        </section>

        <CookiesCard sourceId={source.id} />

        <section className="card flex flex-col gap-3 p-4 sm:p-5">
          <div>
            <h2 className="font-semibold">Script state</h2>
            <p className="text-sm text-zinc-500">
              <code>state</code> is persisted between calls; the cursor is where "Fetch next page" and backfills continue.
            </p>
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <div>
              <div className="mb-1 text-xs font-semibold text-zinc-500 uppercase">State</div>
              <JsonBlock value={source.state} />
            </div>
            <div>
              <div className="mb-1 text-xs font-semibold text-zinc-500 uppercase">Resume cursor</div>
              <JsonBlock value={source.resume_cursor} />
            </div>
          </div>
          <div className="flex flex-wrap gap-2">
            <button className="btn" disabled={!!saving} onClick={() => act('reset', async () => {
                  await api.resetState(source.id)
                  return 'State reset'
                })}>
              Reset state & cursor
            </button>
            <button
              className="btn btn-danger"
              disabled={!!saving}
              onClick={() =>
                confirm(`Delete all ${source.stats.total} cataloged videos of ${source.name}?`) &&
                act('videos', async () => {
                  const r = await api.deleteVideos(source.id)
                  bumpCatalog()
                  return `Deleted ${r.deleted} videos`
                })
              }
            >
              Delete cataloged videos
            </button>
            <button
              className="btn"
              disabled={!!saving || !!source.active_run}
              title={source.active_run ? 'Wait for the running job to finish' : undefined}
              onClick={async () => {
                const input = prompt(
                  `New id for "${source.id}" (lowercase letters, digits, - and _).\n` +
                    'Settings, videos, run history, cookies, thumbnails and downloaded files move along.',
                  source.id,
                )
                const newId = input?.trim()
                if (!newId || newId === source.id) return
                setSaving('rename')
                try {
                  const r = await api.renameSource(source.id, newId)
                  const files = r.moved_files === 1 ? '1 downloaded file' : `${r.moved_files} downloaded files`
                  toast(`Source renamed to ${r.id}${r.moved_download_dir ? `, moved ${files}` : ''}`, 'success')
                  await refreshSources()
                  bumpCatalog()
                  navigate(`/sources/${encodeURIComponent(r.id)}/configure`)
                } catch (e) {
                  toast(errorMessage(e), 'error')
                } finally {
                  setSaving(null)
                }
              }}
            >
              Rename source
            </button>
            <button
              className="btn btn-danger"
              disabled={!!saving}
              onClick={async () => {
                if (!confirm(`Delete the source "${source.name}" including its script files?`)) return
                const purge = confirm('Also delete its cataloged videos and run history?')
                try {
                  await api.deleteSource(source.id, purge)
                  toast('Source deleted', 'success')
                  await refreshSources()
                  bumpCatalog()
                  navigate('/sources')
                } catch (e) {
                  toast(errorMessage(e), 'error')
                }
              }}
            >
              Delete source
            </button>
          </div>
        </section>
      </div>
    </div>
  )
}

function CookiesCard({ sourceId }: { sourceId: string }) {
  const { toast } = useApp()
  const [info, setInfo] = useState<CookieInfo | null>(null)
  const [text, setText] = useState('')
  const [busy, setBusy] = useState(false)

  useEffect(() => {
    api.cookies(sourceId).then(setInfo, (e) => toast(errorMessage(e), 'error'))
  }, [sourceId, toast])

  const run = async (fn: () => Promise<CookieInfo>, msg: string) => {
    setBusy(true)
    try {
      setInfo(await fn())
      setText('')
      toast(msg, 'success')
    } catch (e) {
      toast(errorMessage(e), 'error')
    } finally {
      setBusy(false)
    }
  }

  return (
    <section className="card flex flex-col gap-3 p-4 sm:p-5">
      <div>
        <h2 className="font-semibold">Download login</h2>
        <p className="text-sm text-zinc-500">
          Some sites only offer HD to logged-in users. Export the site's cookies from a logged-in browser in the{' '}
          <code>cookies.txt</code> (Netscape) format, e.g. with a "Get cookies.txt" browser extension, and paste or upload
          them here. yt-dlp then downloads this source's videos with that login.
        </p>
      </div>
      <div className="text-sm">
        {info === null ? (
          <span className="text-zinc-500">Loading…</span>
        ) : info.exists ? (
          <span className="text-emerald-700 dark:text-emerald-400">
            Cookies stored ({info.size.toLocaleString()} bytes, updated {relativeTime(info.updated_at)})
          </span>
        ) : (
          <span className="text-zinc-500">No cookies stored: downloads run without a login.</span>
        )}
      </div>
      <textarea
        className="field min-h-24 font-mono text-xs"
        placeholder={'# Netscape HTTP Cookie File\n.example.com\tTRUE\t/\tTRUE\t1767225600\tsession\t…'}
        value={text}
        onChange={(e) => setText(e.target.value)}
        spellCheck={false}
      />
      <div className="flex flex-wrap items-center gap-2">
        <button
          className="btn btn-primary"
          disabled={busy || !text.trim()}
          onClick={() => run(() => api.saveCookies(sourceId, text), 'Cookies saved')}
        >
          {busy && <Spinner />} Save cookies
        </button>
        <label className="btn cursor-pointer">
          Upload cookies.txt
          <input
            type="file"
            accept=".txt,text/plain"
            className="hidden"
            onChange={async (e) => {
              const file = e.target.files?.[0]
              e.target.value = ''
              if (file) await run(async () => api.saveCookies(sourceId, await file.text()), 'Cookies saved')
            }}
          />
        </label>
        {info?.exists && (
          <button
            className="btn btn-danger"
            disabled={busy}
            onClick={() =>
              confirm('Delete the stored cookies of this source?') &&
              run(() => api.deleteCookies(sourceId), 'Cookies deleted')
            }
          >
            Delete cookies
          </button>
        )}
      </div>
    </section>
  )
}

function DryRunView({ result }: { result: DryRunResult }) {
  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <span className={`badge ${result.ok ? 'bg-emerald-100 text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300' : 'bg-red-100 text-red-700 dark:bg-red-950 dark:text-red-300'}`}>
          {result.ok ? 'ok' : 'failed'}
        </span>
        <span>{result.videos.length} videos</span>
        <span className="text-zinc-500">· {result.http_requests} HTTP request(s)</span>
      </div>
      {result.error && <pre className="code text-red-700 dark:text-red-400">{result.error}</pre>}
      {result.invalid.length > 0 && (
        <pre className="code text-amber-700 dark:text-amber-400">{result.invalid.join('\n')}</pre>
      )}
      {result.logs.length > 0 && (
        <pre className="code max-h-48 overflow-auto">
          {result.logs.map((l) => `${l.level.toUpperCase().padEnd(5)} ${l.message}`).join('\n')}
        </pre>
      )}
      <div className="grid gap-3 sm:grid-cols-2">
        <div>
          <div className="mb-1 text-xs font-semibold text-zinc-500 uppercase">next_cursor</div>
          <JsonBlock value={result.next_cursor} />
        </div>
        <div>
          <div className="mb-1 text-xs font-semibold text-zinc-500 uppercase">state</div>
          <JsonBlock value={result.state} />
        </div>
      </div>
      {result.videos.length > 0 && (
        <div className="overflow-x-auto">
          <table className="w-full text-left text-xs">
            <thead className="text-zinc-500">
              <tr>
                <th className="py-1 pr-3">Title</th>
                <th className="py-1 pr-3">Published</th>
                <th className="py-1 pr-3">Duration</th>
                <th className="py-1">Ignored</th>
              </tr>
            </thead>
            <tbody>
              {result.videos.map((v, i) => (
                <tr key={i} className="border-t border-zinc-200 dark:border-zinc-800">
                  <td className="max-w-xs truncate py-1 pr-3">
                    <a href={String(v.url)} target="_blank" rel="noreferrer" className="hover:underline">
                      {String(v.title)}
                    </a>
                  </td>
                  <td className="py-1 pr-3 whitespace-nowrap">{String(v.published_at ?? '—')}</td>
                  <td className="py-1 pr-3">{String(v.duration_seconds ?? '—')}</td>
                  <td className="py-1">{v.ignored ? String(v.ignore_reason ?? 'yes') : ''}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <details>
        <summary className="cursor-pointer text-sm text-zinc-500">Raw result</summary>
        <JsonBlock value={result.raw} />
      </details>
    </div>
  )
}

const SCRIPT_FILE = 'source.rn'
const SCHEMA_FILES: SchemaFile[] = ['config.schema.json', 'config.uischema.json']
type EditorFile = typeof SCRIPT_FILE | SchemaFile

/** Text in the editor and on disk, null if the file does not exist. */
interface FileState {
  content: string | null
  saved: string | null
}

/** Throws if a schema file could not be used to render the configuration form. */
function checkSchema(file: SchemaFile, content: string) {
  let json: unknown
  try {
    json = JSON.parse(content)
  } catch (e) {
    throw new Error(`Invalid JSON: ${errorMessage(e)}`)
  }
  if (typeof json !== 'object' || json === null || Array.isArray(json)) throw new Error(`${file} must contain a JSON object`)
  if (file === 'config.schema.json') createAjv().compile(json)
  else if (typeof (json as { type?: unknown }).type !== 'string') {
    throw new Error('The UI schema needs a "type", e.g. "VerticalLayout"')
  }
}

/** Initial content of a new schema file: what the form currently uses. */
function schemaTemplate(file: SchemaFile, source: SourceDetail): string {
  const schema = source.config_schema ?? { type: 'object', properties: {} }
  const json =
    file === 'config.schema.json'
      ? schema
      : (source.ui_schema ?? {
          type: 'VerticalLayout',
          elements: Object.keys((schema.properties as object | undefined) ?? {}).map((key) => ({
            type: 'Control',
            scope: `#/properties/${key}`,
          })),
        })
  return JSON.stringify(json, null, 2) + '\n'
}

function ScriptTab({ source, reload }: { source: SourceDetail; reload: () => void }) {
  const { toast, refreshSources } = useApp()
  const [files, setFiles] = useState<Record<EditorFile, FileState> | null>(null)
  const [file, setFile] = useState<EditorFile>(SCRIPT_FILE)
  const [busy, setBusy] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [result, setResult] = useState<DryRunResult | null>(null)
  const [cursor, setCursor] = useState('')

  useEffect(() => {
    Promise.all([api.script(source.id), api.schemas(source.id)])
      .then(([script, schemas]) => {
        const state = (text: string | null): FileState => ({ content: text, saved: text })
        setFiles({
          'source.rn': state(script.content),
          'config.schema.json': state(schemas['config.schema.json']),
          'config.uischema.json': state(schemas['config.uischema.json']),
        })
      })
      .catch((e) => setError(errorMessage(e)))
  }, [source.id])

  const current = files?.[file]
  const update = (name: EditorFile, change: Partial<FileState>) =>
    setFiles((f) => f && { ...f, [name]: { ...f[name], ...change } })

  const act = async (key: string, fn: () => Promise<void>) => {
    if (busy) return
    setBusy(key)
    setError(null)
    try {
      await fn()
      reload()
      void refreshSources()
    } catch (e) {
      setError(errorMessage(e))
    } finally {
      setBusy(null)
    }
  }

  const save = () =>
    act('save', async () => {
      const content = current?.content
      if (content == null) return
      if (file === SCRIPT_FILE) {
        await api.saveScript(source.id, content)
      } else {
        checkSchema(file, content)
        await api.saveSchema(source.id, file, content)
      }
      update(file, { saved: content })
      toast(`${file === SCRIPT_FILE ? 'Script' : file} saved and reloaded`, 'success')
    })

  const remove = (name: SchemaFile) => {
    if (files?.[name].saved == null) {
      // never saved: just drop the draft
      update(name, { content: null })
      setError(null)
      return
    }
    if (!confirm(`Delete ${name}? The form then uses what the script's meta() declares, if anything.`)) return
    void act('delete', async () => {
      await api.deleteSchema(source.id, name)
      update(name, { content: null, saved: null })
      toast(`${name} deleted`, 'success')
    })
  }

  const test = async () => {
    setBusy('test')
    setResult(null)
    try {
      let c: Json | undefined
      if (cursor.trim() !== '') {
        try {
          c = JSON.parse(cursor)
        } catch {
          c = cursor
        }
      }
      setResult(await api.test(source.id, c))
    } catch (e) {
      toast(errorMessage(e), 'error')
    } finally {
      setBusy(null)
    }
  }

  return (
    <div className="grid grid-cols-1 gap-6 2xl:grid-cols-2">
      <section className="card flex min-w-0 flex-col gap-3 p-4 sm:p-5">
        <div className="flex flex-wrap items-center gap-2">
          <div role="tablist" aria-label="Source files" className="flex max-w-full overflow-x-auto">
            {[SCRIPT_FILE, ...SCHEMA_FILES].map((name) => {
              const f = files?.[name as EditorFile]
              return (
                <button
                  key={name}
                  role="tab"
                  aria-selected={file === name}
                  className={`${tabClass({ isActive: file === name })} font-mono`}
                  onClick={() => {
                    setFile(name as EditorFile)
                    setError(null)
                  }}
                >
                  {name}
                  {f && f.content !== f.saved && (
                    <span className="ml-1 text-amber-600 dark:text-amber-400" title="Unsaved changes">
                      ●
                    </span>
                  )}
                </button>
              )
            })}
          </div>
          {current && current.content !== current.saved && <span className="badge bg-amber-100 text-amber-700 dark:bg-amber-950 dark:text-amber-300">unsaved</span>}
          <div className="ml-auto flex gap-2">
            {file !== SCRIPT_FILE && current?.content != null && (
              <button className="btn btn-danger" disabled={!!busy} onClick={() => remove(file)}>
                {busy === 'delete' && <Spinner />} {current.saved === null ? 'Discard' : 'Delete file'}
              </button>
            )}
            <button className="btn btn-primary" disabled={current?.content == null || !!busy} onClick={save}>
              {busy === 'save' && <Spinner />} Save & reload
            </button>
          </div>
        </div>
        {source.files && (
          <div className="text-xs text-zinc-500">
            Files: {source.files.join(', ')}
          </div>
        )}
        {error && <pre className="code text-red-700 dark:text-red-400">{error}</pre>}
        {!current ? (
          !error && <Spinner />
        ) : current.content !== null ? (
          <CodeEditor key={file} value={current.content} onChange={(content) => update(file, { content })} onSave={save} />
        ) : (
          file !== SCRIPT_FILE && (
            <div className="flex flex-col items-start gap-3 py-4 text-sm text-zinc-500">
              <p>
                {file === 'config.schema.json'
                  ? "This source has no config.schema.json. Its configuration form is defined by config_schema in the script's meta(), if set. A file takes precedence over that."
                  : "This source has no config.uischema.json. The form's layout comes from ui_schema in the script's meta() or is generated from the schema. A file takes precedence over that."}
              </p>
              <button className="btn" onClick={() => update(file, { content: schemaTemplate(file, source) })}>
                Create {file}
              </button>
            </div>
          )
        )}
      </section>
      <section className="card flex min-w-0 flex-col gap-3 p-4 sm:p-5">
        <div>
          <h2 className="font-semibold">Test fetch</h2>
          <p className="text-sm text-zinc-500">
            Calls <code>fetch(ctx)</code> once with the saved script and configuration. Nothing is stored.
          </p>
        </div>
        <div className="flex flex-col gap-2 sm:flex-row">
          <input
            className="field font-mono"
            placeholder="cursor (JSON, empty = stored resume cursor)"
            value={cursor}
            onChange={(e) => setCursor(e.target.value)}
          />
          <button className="btn shrink-0" disabled={!!busy || !source.loaded} onClick={test}>
            {busy === 'test' ? <Spinner /> : <PlayIcon width={15} height={15} />} Run test
          </button>
        </div>
        {result && <DryRunView result={result} />}
      </section>
    </div>
  )
}

export function SourcePage() {
  const { id = '' } = useParams()
  const { sources } = useApp()
  const [source, setSource] = useState<SourceDetail | null>(null)
  const [error, setError] = useState<string | null>(null)
  const live = sources.find((s) => s.id === id)

  const reload = useCallback(() => {
    api
      .source(id)
      .then((s) => {
        setSource(s)
        setError(null)
      })
      .catch((e) => setError(errorMessage(e)))
  }, [id])

  useEffect(() => {
    setSource(null)
    reload()
  }, [reload])

  // refresh details (state, cursor, stats) when a run finishes
  const activeId = live?.active_run?.run_id
  useEffect(() => {
    if (activeId === undefined) reload()
  }, [activeId, reload])

  if (error) return <div className="card p-6 text-sm text-red-600">{error}</div>
  if (!source) return <Spinner className="text-indigo-500" />

  const stats = live?.stats ?? source.stats
  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-3">
        <div className="flex items-start gap-3">
          <SourceIcon url={source.icon_url} name={source.name} size={40} />
          <div className="min-w-0 flex-1">
            <h1 className="flex flex-wrap items-center gap-2 text-xl font-semibold">
              {source.name}
              {source.version && <span className="badge bg-zinc-100 text-zinc-600 dark:bg-zinc-800 dark:text-zinc-400">v{source.version}</span>}
              {!source.enabled && <span className="badge bg-zinc-200 text-zinc-700 dark:bg-zinc-800">disabled</span>}
              {source.settings.schedule_enabled && (
                <span className="badge bg-sky-100 text-sky-700 dark:bg-sky-950 dark:text-sky-300">
                  auto every {source.settings.schedule_interval_minutes} min
                </span>
              )}
            </h1>
            <p className="text-sm text-zinc-500">
              {source.description}
              {source.homepage && (
                <a href={source.homepage} target="_blank" rel="noreferrer" className="ml-1 inline-flex items-center gap-0.5 hover:underline">
                  <ExternalIcon width={12} height={12} /> website
                </a>
              )}
            </p>
            <p className="mt-1 text-xs text-zinc-500">
              {compactNumber(stats.new)} to review · {compactNumber(stats.scheduled)} scheduled ·{' '}
              {compactNumber(stats.later)} watch later ·{' '}
              {compactNumber(stats.dismissed)} hidden · {compactNumber(stats.ignored)} ignored · last run{' '}
              {relativeTime(live?.last_run_at ?? source.last_run_at)}
            </p>
          </div>
        </div>
        {source.error && (
          <pre className="code border border-red-300 text-red-700 dark:border-red-900 dark:text-red-400">{source.error}</pre>
        )}
        <Actions source={source} onDone={reload} />
      </div>

      <nav className="-mx-3 flex overflow-x-auto border-b border-zinc-200 px-3 sm:mx-0 sm:px-0 dark:border-zinc-800">
        <NavLink end to={`/sources/${id}`} className={tabClass}>
          Videos
        </NavLink>
        <NavLink to={`/sources/${id}/configure`} className={tabClass}>
          Configure
        </NavLink>
        <NavLink to={`/sources/${id}/script`} className={tabClass}>
          Script
        </NavLink>
        <NavLink to={`/sources/${id}/runs`} className={tabClass}>
          Runs
        </NavLink>
      </nav>

      <Routes>
        <Route index element={<VideoGrid source={id} />} />
        <Route path="configure" element={<ConfigureTab source={source} reload={reload} />} />
        <Route path="script" element={source.loaded || source.files ? <ScriptTab source={source} reload={reload} /> : <p className="text-sm text-zinc-500">Script file missing.</p>} />
        <Route path="runs" element={<RunList source={id} />} />
      </Routes>
    </div>
  )
}
