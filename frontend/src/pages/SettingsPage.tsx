import { useEffect, useState, type ReactNode } from 'react'
import {
  api,
  CONCURRENCY_MAX,
  DEFAULT_APP_SETTINGS,
  MAX_ATTEMPTS_MAX,
  SECTION_SIZE_MAX,
  SECTION_SIZE_MIN,
  type AppSettings,
  type DownloadTool,
} from '../api'
import { RefreshIcon, Spinner } from '../components/Icons'
import { errorMessage, useApp } from '../state'

/** Form values are kept as strings so number fields can be edited freely. */
type Draft = { [K in keyof AppSettings]: AppSettings[K] extends boolean ? boolean : string }

function toDraft(s: AppSettings): Draft {
  return {
    video_section_size: String(s.video_section_size),
    downloads_enabled: s.downloads_enabled,
    download_concurrency: String(s.download_concurrency),
    download_max_attempts: String(s.download_max_attempts),
    download_format: s.download_format,
    download_output_template: s.download_output_template,
    download_extra_args: s.download_extra_args,
  }
}

function intIn(value: string, min: number, max: number): number | null {
  const n = Number(value)
  return value.trim() !== '' && Number.isInteger(n) && n >= min && n <= max ? n : null
}

function Field({ label, hint, error, children }: { label: string; hint: ReactNode; error?: boolean; children: ReactNode }) {
  return (
    <label className="flex flex-col gap-1">
      <span className="text-sm font-medium text-zinc-700 dark:text-zinc-300">{label}</span>
      {children}
      <span className={`text-xs ${error ? 'text-red-600 dark:text-red-400' : 'text-zinc-500'}`}>{hint}</span>
    </label>
  )
}

function ToolCard() {
  const { toast } = useApp()
  const [tool, setTool] = useState<DownloadTool | null>(null)
  const [updating, setUpdating] = useState(false)

  useEffect(() => {
    api.downloadTool().then(setTool, (e) => toast(errorMessage(e), 'error'))
  }, [toast])

  const update = async () => {
    setUpdating(true)
    try {
      const r = await api.updateDownloadTool()
      setTool(r.tool)
      const last = r.output.trim().split('\n').pop()
      toast(last || 'yt-dlp updated', 'success')
    } catch (e) {
      toast(errorMessage(e), 'error')
    } finally {
      setUpdating(false)
    }
  }

  return (
    <section className="card flex flex-col gap-3 p-4">
      <h2 className="text-sm font-semibold">yt-dlp</h2>
      {!tool ? (
        <div className="flex items-center gap-2 text-sm text-zinc-500">
          <Spinner /> Checking…
        </div>
      ) : (
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
          <dt className="text-zinc-500">Version</dt>
          <dd className={tool.version ? '' : 'text-red-600 dark:text-red-400'}>{tool.version ?? 'not available'}</dd>
          <dt className="text-zinc-500">Executable</dt>
          <dd className="font-mono text-xs break-all">{tool.path}</dd>
          <dt className="text-zinc-500">Download folder</dt>
          <dd className="font-mono text-xs break-all">
            {tool.download_dir}
            {tool.download_dir_error && (
              <div className="mt-1 font-sans break-words text-red-600 dark:text-red-400">{tool.download_dir_error}</div>
            )}
          </dd>
          {tool.error && (
            <>
              <dt className="text-zinc-500">Error</dt>
              <dd className="text-xs break-words text-red-600 dark:text-red-400">{tool.error}</dd>
            </>
          )}
        </dl>
      )}
      <p className="text-xs text-zinc-500">
        Sites change often, so a failing download is often fixed by a newer yt-dlp. Updating replaces the executable in
        place; a new Docker image brings its own pinned version.
      </p>
      <div>
        <button className="btn" onClick={update} disabled={updating || !tool?.version}>
          {updating ? <Spinner /> : <RefreshIcon width={15} height={15} />} Update yt-dlp
        </button>
      </div>
    </section>
  )
}

export function SettingsPage() {
  const { appSettings, setAppSettings, toast } = useApp()
  // null = not edited: show the loaded values (they arrive asynchronously on first load)
  const [edited, setEdited] = useState<Draft | null>(null)
  const draft = edited ?? toDraft(appSettings)
  const [saving, setSaving] = useState(false)
  const set = <K extends keyof Draft>(key: K, value: Draft[K]) => setEdited({ ...draft, [key]: value })

  const sectionSize = intIn(draft.video_section_size, SECTION_SIZE_MIN, SECTION_SIZE_MAX)
  const concurrency = intIn(draft.download_concurrency, 1, CONCURRENCY_MAX)
  const maxAttempts = intIn(draft.download_max_attempts, 1, MAX_ATTEMPTS_MAX)
  const template = draft.download_output_template.trim()
  const templateValid = template !== '' && !template.startsWith('/') && !template.split(/[/\\]/).includes('..')
  const valid = sectionSize !== null && concurrency !== null && maxAttempts !== null && templateValid

  const next: AppSettings | null = valid
    ? {
        video_section_size: sectionSize,
        downloads_enabled: draft.downloads_enabled,
        download_concurrency: concurrency,
        download_max_attempts: maxAttempts,
        download_format: draft.download_format.trim(),
        download_output_template: template,
        download_extra_args: draft.download_extra_args.trim(),
      }
    : null
  const dirty = next !== null && (Object.keys(next) as Array<keyof AppSettings>).some((k) => next[k] !== appSettings[k])

  const save = async () => {
    if (!next) return
    setSaving(true)
    try {
      setAppSettings(await api.saveAppSettings(next))
      setEdited(null)
      toast('Settings saved', 'success')
    } catch (e) {
      toast(errorMessage(e), 'error')
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="flex max-w-2xl flex-col gap-4">
      <h1 className="text-xl font-semibold">Settings</h1>
      <form
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault()
          if (dirty) void save()
        }}
      >
        <section className="card flex flex-col gap-4 p-4">
          <h2 className="text-sm font-semibold">Video list</h2>
          <Field
            label="Videos per section"
            error={sectionSize === null}
            hint={
              <>
                The video list starts a new section after this many videos. Each section ends with a footer to hide all
                of its videos (and optionally those of all previous sections) at once. Between {SECTION_SIZE_MIN} and{' '}
                {SECTION_SIZE_MAX.toLocaleString()}, default {DEFAULT_APP_SETTINGS.video_section_size}.
              </>
            }
          >
            <input
              className="field sm:w-40"
              type="number"
              inputMode="numeric"
              min={SECTION_SIZE_MIN}
              max={SECTION_SIZE_MAX}
              step={1}
              value={draft.video_section_size}
              onChange={(e) => set('video_section_size', e.target.value)}
            />
          </Field>
        </section>

        <section className="card flex flex-col gap-4 p-4">
          <h2 className="text-sm font-semibold">Downloads</h2>
          <label className="flex items-center gap-2 text-sm">
            <input
              type="checkbox"
              className="h-4 w-4 accent-indigo-600"
              checked={draft.downloads_enabled}
              onChange={(e) => set('downloads_enabled', e.target.checked)}
            />
            Download scheduled videos automatically
          </label>
          <div className="grid gap-4 sm:grid-cols-2">
            <Field
              label="Parallel downloads"
              error={concurrency === null}
              hint={`Between 1 and ${CONCURRENCY_MAX}, default ${DEFAULT_APP_SETTINGS.download_concurrency}.`}
            >
              <input
                className="field sm:w-40"
                type="number"
                inputMode="numeric"
                min={1}
                max={CONCURRENCY_MAX}
                value={draft.download_concurrency}
                onChange={(e) => set('download_concurrency', e.target.value)}
              />
            </Field>
            <Field
              label="Attempts per video"
              error={maxAttempts === null}
              hint={`Failed downloads are retried after 1, 4, 16 and then every 60 minutes. Default ${DEFAULT_APP_SETTINGS.download_max_attempts}.`}
            >
              <input
                className="field sm:w-40"
                type="number"
                inputMode="numeric"
                min={1}
                max={MAX_ATTEMPTS_MAX}
                value={draft.download_max_attempts}
                onChange={(e) => set('download_max_attempts', e.target.value)}
              />
            </Field>
          </div>
          <Field
            label="File name template"
            error={!templateValid}
            hint={
              <>
                yt-dlp output template inside the download folder; <code>{'{source}'}</code> is the source id. Default{' '}
                <code>{DEFAULT_APP_SETTINGS.download_output_template}</code>.
              </>
            }
          >
            <input
              className="field font-mono text-sm"
              value={draft.download_output_template}
              onChange={(e) => set('download_output_template', e.target.value)}
            />
          </Field>
          <Field
            label="Format"
            hint={
              <>
                yt-dlp format selector (<code>-f</code>). Leave empty for the best available quality, e.g. HD over SD.
              </>
            }
          >
            <input
              className="field font-mono text-sm"
              placeholder="best quality"
              value={draft.download_format}
              onChange={(e) => set('download_format', e.target.value)}
            />
          </Field>
          <Field
            label="Extra yt-dlp arguments"
            hint={
              <>
                Separated by spaces, e.g. <code>--limit-rate 5M</code>. Login cookies are set per source on its page.
              </>
            }
          >
            <input
              className="field font-mono text-sm"
              value={draft.download_extra_args}
              onChange={(e) => set('download_extra_args', e.target.value)}
            />
          </Field>
        </section>

        <div className="flex gap-2">
          <button className="btn btn-primary" type="submit" disabled={!dirty || saving}>
            {saving && <Spinner />} Save
          </button>
          {edited && (
            <button className="btn" type="button" onClick={() => setEdited(null)} disabled={saving}>
              Discard changes
            </button>
          )}
        </div>
      </form>

      <ToolCard />
    </div>
  )
}
