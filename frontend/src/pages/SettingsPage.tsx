import { useState } from 'react'
import { api, DEFAULT_APP_SETTINGS, SECTION_SIZE_MAX, SECTION_SIZE_MIN } from '../api'
import { Spinner } from '../components/Icons'
import { errorMessage, useApp } from '../state'

export function SettingsPage() {
  const { appSettings, setAppSettings, toast } = useApp()
  // null = not edited: show the loaded value (it arrives asynchronously on first load)
  const [draft, setDraft] = useState<string | null>(null)
  const sectionSize = draft ?? String(appSettings.video_section_size)
  const [saving, setSaving] = useState(false)

  const parsed = Number(sectionSize)
  const valid = Number.isInteger(parsed) && parsed >= SECTION_SIZE_MIN && parsed <= SECTION_SIZE_MAX
  const dirty = valid && parsed !== appSettings.video_section_size

  const save = async () => {
    setSaving(true)
    try {
      setAppSettings(await api.saveAppSettings({ video_section_size: parsed }))
      setDraft(null)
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
        className="card flex flex-col gap-4 p-4"
        onSubmit={(e) => {
          e.preventDefault()
          if (dirty) void save()
        }}
      >
        <h2 className="text-sm font-semibold">Video list</h2>
        <label className="flex flex-col gap-1">
          <span className="text-sm font-medium text-zinc-700 dark:text-zinc-300">Videos per section</span>
          <input
            className="field sm:w-40"
            type="number"
            inputMode="numeric"
            min={SECTION_SIZE_MIN}
            max={SECTION_SIZE_MAX}
            step={1}
            value={sectionSize}
            onChange={(e) => setDraft(e.target.value)}
          />
          <span className={`text-xs ${valid ? 'text-zinc-500' : 'text-red-600 dark:text-red-400'}`}>
            The video list starts a new section after this many videos. Each section ends with a footer to hide all of
            its videos (and optionally those of all previous sections) at once. Between {SECTION_SIZE_MIN} and{' '}
            {SECTION_SIZE_MAX.toLocaleString()}, default {DEFAULT_APP_SETTINGS.video_section_size}.
          </span>
        </label>
        <div>
          <button className="btn btn-primary" type="submit" disabled={!dirty || saving}>
            {saving && <Spinner />} Save
          </button>
        </div>
      </form>
    </div>
  )
}
