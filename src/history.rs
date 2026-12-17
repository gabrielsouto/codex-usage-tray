//! Reads the Codex CLI's local session logs (`~/.codex/sessions/**/*.jsonl`
//! and `~/.codex/archived_sessions/*.jsonl`, or under `$CODEX_HOME`) and
//! turns them into the data behind the usage dashboard.
//!
//! Each rollout file starts with a `session_meta` line (session id, working
//! folder); `turn_context` lines carry the model in use, and every model
//! request ends with an `event_msg` of type `token_count` whose `info` holds
//! `last_token_usage` (this request) and `total_token_usage` (the session so
//! far). Codex can repeat a `token_count` with the same totals (for example
//! when only the rate limits changed): an event whose session total did not
//! move is skipped. A forked session copies its parent's lines, so records
//! are also deduplicated across files by timestamp + session total.
//!
//! OpenAI counts cached tokens inside `input_tokens` and reasoning tokens
//! inside `output_tokens`; we keep them apart for pricing and charts.
//!
//! The logs can add up to hundreds of MB, so parsed records are cached per
//! file (size + mtime) in the app's config dir and only files that changed
//! are read again.

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use crate::config::Config;

/// One model request.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rec {
    pub id: String,
    /// Unix seconds (UTC).
    pub ts: i64,
    pub model: String,
    pub session: String,
    pub project: String,
    /// Input tokens not served from the cache.
    pub input: u64,
    pub cached: u64,
    /// Output tokens, reasoning included.
    pub output: u64,
    pub reasoning: u64,
}

#[derive(Serialize, Deserialize)]
struct FileEntry {
    len: u64,
    mtime: u64,
    recs: Vec<Rec>,
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    version: u32,
    files: HashMap<String, FileEntry>,
}

const CACHE_VERSION: u32 = 1;

pub fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".codex")
        })
}

fn cache_path() -> PathBuf {
    Config::dir().join("history-cache.json")
}

/// Scans every session log (using the cache for unchanged files) and returns
/// all requests, deduplicated across files, plus the number of files read.
pub fn scan() -> (Vec<Rec>, usize) {
    let home = codex_home();
    let mut files = Vec::new();
    walk(&home.join("sessions"), &mut files);
    walk(&home.join("archived_sessions"), &mut files);

    let mut cache: Cache = std::fs::read_to_string(cache_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(|c: &Cache| c.version == CACHE_VERSION)
        .unwrap_or_default();

    let mut fresh: HashMap<String, FileEntry> = HashMap::new();
    let mut changed = false;
    for path in &files {
        let Ok(meta) = std::fs::metadata(path) else { continue };
        let len = meta.len();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let key = path.to_string_lossy().into_owned();
        let entry = match cache.files.remove(&key) {
            Some(e) if e.len == len && e.mtime == mtime => e,
            _ => {
                changed = true;
                FileEntry { len, mtime, recs: parse_file(path) }
            }
        };
        fresh.insert(key, entry);
    }
    // Files that disappeared also invalidate the cache.
    changed |= !cache.files.is_empty();

    if changed {
        let out = Cache { version: CACHE_VERSION, files: fresh };
        if let Ok(json) = serde_json::to_string(&out) {
            let _ = std::fs::create_dir_all(Config::dir());
            let _ = std::fs::write(cache_path(), json);
        }
        fresh = out.files;
    }

    // Sort files by name so the original session (older rollout) wins
    // over a fork that copied its lines.
    let mut entries: Vec<(String, FileEntry)> = fresh.into_iter().collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut seen = HashSet::new();
    let mut recs = Vec::new();
    for (_, entry) in entries {
        for r in entry.recs {
            if seen.insert(r.id.clone()) {
                recs.push(r);
            }
        }
    }
    recs.sort_by_key(|r| r.ts);
    (recs, files.len())
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&p, out),
            Ok(t) if t.is_file() && p.extension().is_some_and(|x| x == "jsonl") => out.push(p),
            _ => {}
        }
    }
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
struct Usage {
    input_tokens: u64,
    cached_input_tokens: u64,
    output_tokens: u64,
    reasoning_output_tokens: u64,
    total_tokens: u64,
}

impl Usage {
    fn minus(&self, o: &Usage) -> Usage {
        Usage {
            input_tokens: self.input_tokens.saturating_sub(o.input_tokens),
            cached_input_tokens: self.cached_input_tokens.saturating_sub(o.cached_input_tokens),
            output_tokens: self.output_tokens.saturating_sub(o.output_tokens),
            reasoning_output_tokens: self
                .reasoning_output_tokens
                .saturating_sub(o.reasoning_output_tokens),
            total_tokens: self.total_tokens.saturating_sub(o.total_tokens),
        }
    }

    fn is_empty(&self) -> bool {
        self.input_tokens == 0 && self.output_tokens == 0
    }
}

fn usage_of(v: Option<&Value>) -> Option<Usage> {
    v.filter(|v| v.is_object())
        .and_then(|v| serde_json::from_value(v.clone()).ok())
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn folder_name(cwd: &str) -> Option<String> {
    cwd.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_file(path: &Path) -> Vec<Rec> {
    let Ok(f) = std::fs::File::open(path) else { return Vec::new() };
    parse_lines(BufReader::new(f), path)
}

fn parse_lines(mut reader: impl BufRead, path: &Path) -> Vec<Rec> {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut session = stem.clone();
    let mut project = String::new();
    let mut model = String::new();
    let mut prev_total: Option<Usage> = None;
    let mut recs = Vec::new();

    let mut buf = Vec::new();
    let mut line_no = 0u64;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        line_no += 1;
        let Ok(line) = std::str::from_utf8(&buf) else { continue };
        // Cheap pre-filter: most lines (messages, tool calls…) are not
        // needed and some are very large.
        if !(line.contains("\"token_count\"")
            || line.contains("\"turn_context\"")
            || line.contains("\"session_meta\""))
        {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let Some(payload) = v.get("payload") else { continue };
        match v.get("type").and_then(Value::as_str) {
            Some("session_meta") => {
                // Newer builds nest the fields under `meta`.
                let meta = payload.get("meta").unwrap_or(payload);
                if let Some(id) = str_of(meta, "id") {
                    session = id.to_string();
                }
                if let Some(p) = str_of(meta, "cwd").and_then(folder_name) {
                    project = p;
                }
                if let Some(m) = str_of(meta, "model") {
                    model = m.to_string();
                }
            }
            Some("turn_context") => {
                if let Some(m) = str_of(payload, "model") {
                    model = m.to_string();
                }
                if let Some(p) = str_of(payload, "cwd").and_then(folder_name) {
                    project = p;
                }
            }
            Some("event_msg") if str_of(payload, "type") == Some("token_count") => {
                let Some(info) = payload.get("info").filter(|i| i.is_object()) else {
                    continue;
                };
                let total = usage_of(info.get("total_token_usage"));
                let last = usage_of(info.get("last_token_usage"));
                if let Some(t) = total {
                    // Repeated event: the session total did not move.
                    if prev_total.is_some_and(|p| p.total_tokens == t.total_tokens) {
                        continue;
                    }
                }
                let usage = match (last, total) {
                    (Some(l), _) if !l.is_empty() => l,
                    (_, Some(t)) => t.minus(&prev_total.unwrap_or_default()),
                    _ => continue,
                };
                if total.is_some() {
                    prev_total = total;
                }
                if usage.is_empty() {
                    continue;
                }
                let ts_str = v.get("timestamp").and_then(Value::as_str).unwrap_or("");
                let Some(ts) = DateTime::parse_from_rfc3339(ts_str)
                    .ok()
                    .map(|t| t.timestamp())
                else {
                    continue;
                };
                let id = match total {
                    Some(t) => format!("{ts_str}:{}", t.total_tokens),
                    None => format!("{stem}:{line_no}"),
                };
                let cached = usage.cached_input_tokens.min(usage.input_tokens);
                recs.push(Rec {
                    id,
                    ts,
                    model: if model.is_empty() { "unknown".into() } else { model.clone() },
                    session: session.clone(),
                    project: if project.is_empty() { "?".into() } else { project.clone() },
                    input: usage.input_tokens - cached,
                    cached,
                    output: usage.output_tokens,
                    reasoning: usage.reasoning_output_tokens.min(usage.output_tokens),
                });
            }
            _ => {}
        }
    }
    recs
}

/// API list prices in USD per million tokens: (input, cached input, output).
/// A model matches an entry when its id is the entry or starts with the
/// entry followed by `-` (e.g. "gpt-5.1-codex-max" or "gpt-5-2025-08-07");
/// the longest match wins. Unknown models are shown without a cost.
/// Short-context (standard tier) prices; edit here when OpenAI changes them.
const PRICES: &[(&str, [f64; 3])] = &[
    ("gpt-6.3-astra", [8.0, 0.40, 40.0]),
    ("gpt-6.2-astra", [8.0, 0.40, 40.0]),
    ("gpt-6.2-sol", [2.0, 0.10, 10.0]),
    ("gpt-6.1-sol", [2.0, 0.10, 10.0]),
    ("gpt-6.1-terra", [1.0, 0.05, 5.0]),
    ("gpt-6-astra", [10.0, 1.0, 50.0]),
    ("gpt-6-sol", [2.0, 0.20, 10.0]),
    ("gpt-6-luna", [0.10, 0.01, 0.50]),
    ("gpt-5.6-sol", [5.0, 0.50, 30.0]),
    ("gpt-5.6-terra", [2.0, 0.20, 12.0]),
    ("gpt-5.6-luna", [0.20, 0.02, 1.20]),
    ("gpt-5.5", [5.0, 0.50, 30.0]),
    ("gpt-5.4", [2.50, 0.25, 15.0]),
    ("gpt-5.4-mini", [0.75, 0.075, 4.50]),
    ("gpt-5.4-nano", [0.20, 0.02, 1.25]),
    ("gpt-5.3-codex", [1.75, 0.175, 14.0]),
    ("gpt-5.2", [1.75, 0.175, 14.0]),
    ("gpt-5.1", [1.25, 0.125, 10.0]),
    ("gpt-5.1-codex-mini", [0.25, 0.025, 2.0]),
    ("gpt-5", [1.25, 0.125, 10.0]),
    ("gpt-5-codex-mini", [0.25, 0.025, 2.0]),
    ("gpt-5-mini", [0.25, 0.025, 2.0]),
    ("gpt-5-nano", [0.05, 0.005, 0.40]),
    ("codex-mini-latest", [1.50, 0.375, 6.0]),
    ("o4-mini", [1.10, 0.275, 4.40]),
    ("o3", [2.0, 0.50, 8.0]),
];

fn prices(model: &str) -> Option<[f64; 3]> {
    PRICES
        .iter()
        .filter(|(p, _)| {
            model == *p || (model.starts_with(p) && model[p.len()..].starts_with('-'))
        })
        .max_by_key(|(p, _)| p.len())
        .map(|(_, v)| *v)
}

/// Estimated API cost of one request in USD; `None` for unknown models.
pub fn cost(r: &Rec) -> Option<f64> {
    let p = prices(&r.model)?;
    Some((r.input as f64 * p[0] + r.cached as f64 * p[1] + r.output as f64 * p[2]) / 1e6)
}

/// Builds the JSON embedded in the dashboard. Requests are grouped per
/// (UTC hour, model, session) to keep the page small; the page buckets the
/// hours into local days/hours itself.
pub fn dashboard_json(recs: &[Rec], files: usize, lang: &str) -> String {
    let mut model_cost: HashMap<&str, f64> = HashMap::new();
    for r in recs {
        *model_cost.entry(&r.model).or_default() += cost(r).unwrap_or(0.0);
    }
    // Models ordered by total cost, so colors stay with the same model
    // whatever the page filters.
    let mut models: Vec<&str> = model_cost.keys().copied().collect();
    models.sort_by(|a, b| {
        model_cost[b]
            .partial_cmp(&model_cost[a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.cmp(b))
    });
    let model_idx: HashMap<&str, usize> = models.iter().enumerate().map(|(i, m)| (*m, i)).collect();

    let mut projects: Vec<&str> = Vec::new();
    let mut project_idx: HashMap<&str, usize> = HashMap::new();
    let mut sessions: Vec<(String, usize)> = Vec::new();
    let mut session_idx: HashMap<(&str, &str), usize> = HashMap::new();

    // (hour, model, session) -> [requests, input, output, reasoning, cached, cost]
    let mut rows: BTreeMap<(i64, usize, usize), [f64; 6]> = BTreeMap::new();
    for r in recs {
        let p = *project_idx.entry(&r.project).or_insert_with(|| {
            projects.push(&r.project);
            projects.len() - 1
        });
        let s = *session_idx.entry((&r.session, &r.project)).or_insert_with(|| {
            sessions.push((r.session.clone(), p));
            sessions.len() - 1
        });
        let hour = r.ts - r.ts.rem_euclid(3600);
        let row = rows.entry((hour, model_idx[r.model.as_str()], s)).or_default();
        row[0] += 1.0;
        row[1] += r.input as f64;
        row[2] += r.output as f64;
        row[3] += r.reasoning as f64;
        row[4] += r.cached as f64;
        row[5] += cost(r).unwrap_or(0.0);
    }

    let data = serde_json::json!({
        "lang": lang,
        "generated": chrono::Utc::now().timestamp(),
        "files": files,
        "messages": recs.len(),
        "models": models.iter().map(|m| serde_json::json!({
            "id": m,
            "priced": prices(m).is_some(),
        })).collect::<Vec<_>>(),
        "projects": projects,
        "sessions": sessions.iter().map(|(id, p)| serde_json::json!([id, p])).collect::<Vec<_>>(),
        "rows": rows.iter().map(|((h, m, s), v)| serde_json::json!([
            h, m, s, v[0] as u64, v[1] as u64, v[2] as u64, v[3] as u64, v[4] as u64,
            (v[5] * 1e4).round() / 1e4,
        ])).collect::<Vec<_>>(),
    });
    serde_json::to_string(&data).unwrap_or_else(|_| "{}".into())
}

/// Scans the session logs, writes `usage.html` into the app's config dir
/// and returns its path.
pub fn write_dashboard(lang: &str) -> std::io::Result<PathBuf> {
    let (recs, files) = scan();
    // `</` inside the JSON would end the <script> element early.
    let json = dashboard_json(&recs, files, lang).replace("</", "<\\/");
    let html = include_str!("dashboard.html").replace("/*__DATA__*/null", &json);
    let path = Config::dir().join("usage.html");
    std::fs::create_dir_all(Config::dir())?;
    std::fs::write(&path, html)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = r#"{"timestamp":"2026-12-09T12:00:00.000Z","type":"session_meta","payload":{"id":"s-1","timestamp":"2026-12-09T12:00:00.000Z","cwd":"C:\\Users\\me\\code\\my-app","originator":"codex_cli_rs"}}
{"timestamp":"2026-12-09T12:00:01.000Z","type":"turn_context","payload":{"cwd":"C:\\Users\\me\\code\\my-app","model":"gpt-5.1-codex-max","effort":"medium"}}
{"timestamp":"2026-12-09T12:00:02.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]}}
{"timestamp":"2026-12-09T12:00:05.000Z","type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{}}}
{"timestamp":"2026-12-09T12:00:10.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":200,"output_tokens":300,"reasoning_output_tokens":100,"total_tokens":1300},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":200,"output_tokens":300,"reasoning_output_tokens":100,"total_tokens":1300}}}}
{"timestamp":"2026-12-09T12:00:11.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":1000,"cached_input_tokens":200,"output_tokens":300,"reasoning_output_tokens":100,"total_tokens":1300},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":200,"output_tokens":300,"reasoning_output_tokens":100,"total_tokens":1300}}}}
{"timestamp":"2026-12-09T13:30:00.000Z","type":"turn_context","payload":{"cwd":"C:\\Users\\me\\code\\my-app","model":"gpt-5.5"}}
{"timestamp":"2026-12-09T13:30:20.000Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":3000,"cached_input_tokens":1200,"output_tokens":500,"reasoning_output_tokens":150,"total_tokens":3500}}}}
"#;

    fn parse(log: &str) -> Vec<Rec> {
        parse_lines(log.as_bytes(), Path::new("rollout-x.jsonl"))
    }

    #[test]
    fn parses_requests_and_skips_repeats() {
        let recs = parse(LOG);
        assert_eq!(recs.len(), 2, "{recs:?}");
        let a = &recs[0];
        assert_eq!(a.session, "s-1");
        assert_eq!(a.project, "my-app");
        assert_eq!(a.model, "gpt-5.1-codex-max");
        assert_eq!((a.input, a.cached, a.output, a.reasoning), (800, 200, 300, 100));
        // Second request has only the cumulative total: use the delta.
        let b = &recs[1];
        assert_eq!(b.model, "gpt-5.5");
        assert_eq!((b.input, b.cached, b.output, b.reasoning), (1000, 1000, 200, 50));
    }

    #[test]
    fn forked_copy_dedups_by_id() {
        let a = parse(LOG);
        let b = parse(&LOG.replace("\"s-1\"", "\"s-2\""));
        assert_eq!(a[0].id, b[0].id);
        assert_eq!(a[1].id, b[1].id);
    }

    #[test]
    fn price_matching() {
        assert_eq!(prices("gpt-5.1-codex-max"), prices("gpt-5.1"));
        assert_eq!(prices("gpt-5.1-codex-mini").unwrap()[0], 0.25);
        assert_eq!(prices("gpt-5-2025-08-07"), prices("gpt-5"));
        assert_eq!(prices("gpt-6.2-sol").unwrap()[2], 10.0);
        // A newer model must not borrow an older family's price.
        assert!(prices("gpt-5.9").is_none());
        assert!(prices("gpt-6.9-sol").is_none());
        assert!(prices("unknown").is_none());
    }

    #[test]
    fn cost_uses_cached_and_output_rates() {
        let r = Rec {
            id: "x".into(),
            ts: 0,
            model: "gpt-5".into(),
            session: "s".into(),
            project: "p".into(),
            input: 1_000_000,
            cached: 1_000_000,
            output: 1_000_000,
            reasoning: 0,
        };
        assert!((cost(&r).unwrap() - (1.25 + 0.125 + 10.0)).abs() < 1e-9);
    }

    #[test]
    fn dashboard_json_has_rows() {
        let recs = parse(LOG);
        let v: Value = serde_json::from_str(&dashboard_json(&recs, 1, "pt")).unwrap();
        assert_eq!(v["messages"], 2);
        assert_eq!(v["rows"].as_array().unwrap().len(), 2);
        assert_eq!(v["projects"][0], "my-app");
    }
}
