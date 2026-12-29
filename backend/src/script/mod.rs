//! Rune script engine: compiles source scripts and calls their entry points.
//!
//! # Script contract
//!
//! A video source is a directory containing `source.rn` (plus optional
//! assets), or a single `<id>.rn` file. The script exports:
//!
//! * `pub fn meta()` -> object with `name`, `description`, `version`,
//!   `author`, `homepage`, `icon` (asset path), `user_agent`,
//!   `config_schema` (JSON schema), `ui_schema` (JSON Forms UI schema) and
//!   `default_config`. The schemas may alternatively be provided as the
//!   assets `config.schema.json` / `config.uischema.json` (recommended, since
//!   JSON files preserve property order).
//! * `pub fn fetch(ctx)` -> `#{ videos: [...], next_cursor, state }` (may be
//!   wrapped in `Ok(..)`). Called once per page.
//! * optionally `pub fn should_ignore(video, ctx)` -> `false`/`None` to keep,
//!   `true` or a reason string to ignore the video.
//! * optionally `pub fn recommend(video, ctx)` -> `false`/`None` for no
//!   recommendation, `true`, a group key string or `#{ group, reason }` to
//!   recommend the video (shown in a separate, grouped section of the list).

pub mod convert;
pub mod host;
pub mod modules;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::runtime::{RuntimeContext, Unit};
use rune::{Context, Diagnostics, Source, Sources, Vm};
use serde::Serialize;
use serde_json::Value as Json;

use convert::{json_to_rune, rune_to_json, unwrap_result};

/// JSON schema of the configuration form, optional asset of a source.
pub const CONFIG_SCHEMA_FILE: &str = "config.schema.json";
/// JSON Forms UI schema of the configuration form, optional asset of a source.
pub const UI_SCHEMA_FILE: &str = "config.uischema.json";
/// The optional schema assets, editable through the API.
pub const SCHEMA_FILES: [&str; 2] = [CONFIG_SCHEMA_FILE, UI_SCHEMA_FILE];

/// Max number of VM instructions per script call (protects against endless loops).
const INSTRUCTION_BUDGET: usize = 500_000_000;

pub struct Engine {
    context: Context,
    runtime: Arc<RuntimeContext>,
}

impl Engine {
    pub fn new() -> anyhow::Result<Self> {
        let mut context = Context::with_default_modules()?;
        modules::install(&mut context)?;
        let runtime = Arc::new(context.runtime()?);
        Ok(Self { context, runtime })
    }

    /// Compile a script. On failure returns the rendered diagnostics.
    pub fn compile(&self, path: &Path) -> Result<Compiled, String> {
        let content = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "source.rn".into());
        self.compile_str(&name, &content)
    }

    /// Compile script text. On failure returns the rendered diagnostics.
    pub fn compile_str(&self, name: &str, content: &str) -> Result<Compiled, String> {
        let source = Source::new(name, content).map_err(|e| e.to_string())?;
        let mut sources = Sources::new();
        sources.insert(source).map_err(|e| e.to_string())?;
        let mut diagnostics = Diagnostics::new();
        let result = rune::prepare(&mut sources)
            .with_context(&self.context)
            .with_diagnostics(&mut diagnostics)
            .build();
        match result {
            Ok(unit) => {
                if !diagnostics.is_empty() {
                    tracing::warn!("{}", render_diagnostics(&diagnostics, &sources));
                }
                Ok(Compiled {
                    unit: Arc::new(unit),
                    sources: Arc::new(sources),
                })
            }
            Err(_) => Err(render_diagnostics(&diagnostics, &sources)),
        }
    }

    pub fn vm(&self, compiled: &Compiled) -> ScriptVm {
        ScriptVm {
            vm: Vm::new(self.runtime.clone(), compiled.unit.clone()),
            sources: compiled.sources.clone(),
        }
    }
}

/// A compiled script together with its sources (needed for error diagnostics).
#[derive(Clone)]
pub struct Compiled {
    pub unit: Arc<Unit>,
    pub sources: Arc<Sources>,
}

fn render_diagnostics(diagnostics: &Diagnostics, sources: &Sources) -> String {
    let mut out = rune::termcolor::NoColor::new(Vec::new());
    if diagnostics.emit(&mut out, sources).is_err() {
        return "compilation failed".into();
    }
    String::from_utf8_lossy(&out.into_inner()).into_owned()
}

pub struct ScriptVm {
    vm: Vm,
    sources: Arc<Sources>,
}

impl ScriptVm {
    pub fn has_function(&self, name: &str) -> bool {
        self.vm.lookup_function([name]).is_ok()
    }

    /// Call a script function with JSON arguments and return its (unwrapped) JSON result.
    pub fn call(&mut self, name: &str, args: Vec<Json>) -> Result<Json, String> {
        let mut rune_args = Vec::with_capacity(args.len());
        for a in args {
            rune_args.push(json_to_rune(a)?);
        }
        let vm = &mut self.vm;
        let result = rune::runtime::budget::with(INSTRUCTION_BUDGET, || match rune_args.len() {
            0 => vm.call([name], ()),
            1 => {
                let a = rune_args.remove(0);
                vm.call([name], (a,))
            }
            _ => {
                let a = rune_args.remove(0);
                let b = rune_args.remove(0);
                vm.call([name], (a, b))
            }
        })
        .call();
        let value = result.map_err(|e| {
            let mut out = rune::termcolor::NoColor::new(Vec::new());
            match e.emit(&mut out, &self.sources) {
                Ok(()) => format!(
                    "`{name}` failed: {e}\n{}",
                    String::from_utf8_lossy(&out.into_inner()).trim_end()
                ),
                Err(_) => format!("`{name}` failed: {e}"),
            }
        })?;
        let value = unwrap_result(value).map_err(|e| format!("`{name}` returned an error: {e}"))?;
        rune_to_json(&value).map_err(|e| format!("`{name}` returned an invalid value: {e}"))
    }
}

/// Metadata of a source as declared by its script.
#[derive(Debug, Clone, Serialize)]
pub struct SourceMeta {
    pub name: String,
    pub description: String,
    pub version: String,
    pub author: Option<String>,
    pub homepage: Option<String>,
    pub icon: Option<String>,
    pub user_agent: Option<String>,
    pub config_schema: Json,
    pub ui_schema: Option<Json>,
    pub default_config: Json,
    pub has_filter: bool,
    pub has_recommend: bool,
}

fn str_field(j: &Json, key: &str) -> Option<String> {
    j.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn read_json_asset(dir: &Path, name: &str) -> Result<Option<Json>, String> {
    let p = dir.join(name);
    if !p.exists() {
        return Ok(None);
    }
    let s = std::fs::read_to_string(&p).map_err(|e| format!("cannot read {name}: {e}"))?;
    serde_json::from_str(&s)
        .map(Some)
        .map_err(|e| format!("invalid JSON in {name}: {e}"))
}

/// Collects `default` values of top level schema properties.
pub fn schema_defaults(schema: &Json) -> Json {
    let mut out = serde_json::Map::new();
    if let Some(props) = schema.get("properties").and_then(|p| p.as_object()) {
        for (k, v) in props {
            if let Some(d) = v.get("default") {
                out.insert(k.clone(), d.clone());
            } else if v.get("type").and_then(|t| t.as_str()) == Some("object") {
                let nested = schema_defaults(v);
                if nested.as_object().is_some_and(|o| !o.is_empty()) {
                    out.insert(k.clone(), nested);
                }
            }
        }
    }
    Json::Object(out)
}

/// A compiled and introspected source script.
pub struct LoadedScript {
    pub compiled: Compiled,
    pub meta: SourceMeta,
}

/// Compile a script and read its metadata. Must run on a blocking thread.
pub fn load_script(engine: &Engine, id: &str, dir: &Path, script: &Path) -> Result<LoadedScript, String> {
    let compiled = engine.compile(script)?;
    let mut vm = engine.vm(&compiled);
    if !vm.has_function("fetch") {
        return Err("script does not export `pub fn fetch(ctx)`".into());
    }
    let has_filter = vm.has_function("should_ignore");
    let has_recommend = vm.has_function("recommend");
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let host_ctx = host::HostCtx::new(id, dir, None, cancel).map_err(|e| e.to_string())?;
    let (meta_json, _) = host::with_installed(host_ctx, || {
        if vm.has_function("meta") {
            vm.call("meta", vec![])
        } else {
            Ok(Json::Object(Default::default()))
        }
    });
    let meta_json = meta_json?;
    if !meta_json.is_object() {
        return Err("`meta()` must return an object".into());
    }

    let config_schema = match read_json_asset(dir, CONFIG_SCHEMA_FILE)? {
        Some(s) => s,
        None => meta_json
            .get("config_schema")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({ "type": "object", "properties": {} })),
    };
    let ui_schema = match read_json_asset(dir, UI_SCHEMA_FILE)? {
        Some(s) => Some(s),
        None => meta_json.get("ui_schema").cloned().filter(|v| !v.is_null()),
    };
    let mut default_config = schema_defaults(&config_schema);
    if let (Some(Json::Object(explicit)), Json::Object(d)) = (meta_json.get("default_config"), &mut default_config) {
        for (k, v) in explicit {
            d.insert(k.clone(), v.clone());
        }
    }

    let meta = SourceMeta {
        name: str_field(&meta_json, "name").unwrap_or_else(|| id.to_string()),
        description: str_field(&meta_json, "description").unwrap_or_default(),
        version: str_field(&meta_json, "version").unwrap_or_else(|| "0.0.0".into()),
        author: str_field(&meta_json, "author"),
        homepage: str_field(&meta_json, "homepage"),
        icon: str_field(&meta_json, "icon"),
        user_agent: str_field(&meta_json, "user_agent"),
        config_schema,
        ui_schema,
        default_config,
        has_filter,
        has_recommend,
    };
    Ok(LoadedScript { compiled, meta })
}

/// Shallow merge: stored config values override defaults.
pub fn effective_config(defaults: &Json, stored: &Json) -> Json {
    let mut out = defaults.as_object().cloned().unwrap_or_default();
    if let Some(s) = stored.as_object() {
        for (k, v) in s {
            out.insert(k.clone(), v.clone());
        }
    }
    Json::Object(out)
}

pub fn script_file_in(dir: &Path) -> Option<PathBuf> {
    ["source.rn", "main.rn"]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_roundtrip_semantics() {
        let engine = Engine::new().unwrap();
        let unit = engine
            .compile_str(
                "t.rn",
                r#"
pub fn fetch(ctx) {
    let c = match ctx.cursor { None => "none", x => `some ${x}` };
    let missing = ctx.get("nope");
    let page = ctx.config.get("page").unwrap_or(1);
    let items = html::query("<ul><li><a href='/a'>A</a></li><li><a href='/b'> B  x</a></li></ul>", "li a")?;
    let hrefs = [];
    for i in items { hrefs.push(i.attrs.href); }
    let r = regex::captures("(\\d+):(\\d+)", "at 12:34")?;
    Ok(#{ c, is_none: missing.is_none(), page, hrefs, first_text: items[1].text, cap: r, dur: time::parse_duration("1:00"), human: time::parse_human("yesterday at 10:15"), joined: url::join("https://x.org/a/b", "../c")? })
}
"#,
            )
            .unwrap();
        let mut vm = engine.vm(&unit);
        let out = vm
            .call(
                "fetch",
                vec![serde_json::json!({ "cursor": null, "config": { "page": 3 } })],
            )
            .unwrap();
        assert_eq!(out["c"], "none");
        assert_eq!(out["is_none"], true);
        assert_eq!(out["page"], 3);
        assert_eq!(out["hrefs"], serde_json::json!(["/a", "/b"]));
        assert_eq!(out["first_text"], "B x");
        assert_eq!(out["cap"], serde_json::json!(["12:34", "12", "34"]));
        assert_eq!(out["dur"], 60);
        assert!(
            out["human"].as_str().unwrap().ends_with("T10:15:00Z"),
            "{}",
            out["human"]
        );
        assert_eq!(out["joined"], "https://x.org/c");
        let out = vm
            .call("fetch", vec![serde_json::json!({ "cursor": 5, "config": {} })])
            .unwrap();
        assert_eq!(out["c"], "some 5");
    }
}
