import type { KeyboardEvent } from 'react'

interface Props {
  value: string
  onChange: (v: string) => void
  onSave?: () => void
  minRows?: number
}

/** Minimal code editor: monospace textarea with tab indentation and Ctrl/Cmd+S. */
export function CodeEditor({ value, onChange, onSave, minRows = 24 }: Props) {
  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if ((e.ctrlKey || e.metaKey) && e.key === 's') {
      e.preventDefault()
      onSave?.()
      return
    }
    if (e.key === 'Tab') {
      e.preventDefault()
      const el = e.currentTarget
      const { selectionStart: s, selectionEnd: end } = el
      const next = value.slice(0, s) + '    ' + value.slice(end)
      onChange(next)
      requestAnimationFrame(() => {
        el.selectionStart = el.selectionEnd = s + 4
      })
    }
  }
  return (
    <textarea
      className="field min-h-[50vh] resize-y font-mono text-[13px] leading-relaxed whitespace-pre"
      spellCheck={false}
      autoCapitalize="off"
      autoCorrect="off"
      rows={minRows}
      value={value}
      onChange={(e) => onChange(e.target.value)}
      onKeyDown={onKeyDown}
    />
  )
}

export const SCRIPT_TEMPLATE = `// A video source script. See SCRIPTING.md for the full API.

pub fn meta() {
    #{
        name: "My source",
        description: "Describe where the videos come from",
        version: "0.1.0",
        config_schema: #{
            "type": "object",
            properties: #{
                url: #{ "type": "string", title: "Listing URL", "default": "https://example.com/videos" },
            },
        },
    }
}

/// Called once per page. \`ctx.cursor\` is None for the first page and
/// whatever you returned as \`next_cursor\` afterwards.
pub fn fetch(ctx) {
    let page = match ctx.cursor { None => 1, p => p };
    let body = http::get(\`\${ctx.config.url}?page=\${page}\`)?;

    let videos = [];
    for item in html::query(body, "article")? {
        let link = match html::query_first(item.html, "a[href]")? { Some(a) => a, None => continue };
        videos.push(#{
            id: link.attrs.href,
            url: url::join(ctx.config.url, link.attrs.href)?,
            title: link.text,
        });
    }

    Ok(#{
        videos,
        next_cursor: if videos.len() > 0 { Some(page + 1) } else { None },
    })
}

/// Optional: return true or a reason string to hide a video.
pub fn should_ignore(video, ctx) {
    false
}
`
