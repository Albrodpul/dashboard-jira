use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::UNIX_EPOCH;

use regex::Regex;
use serde_json::{Value, json};

use crate::core::json::{self, truthy};

pub const DEFAULT_LIMIT: usize = 150;
pub const MAX_LIMIT: usize = 500;
const TAIL_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TAIL_BYTES: u64 = 16 * 1024 * 1024;
const TOOL_RESULT_CHARS: usize = 600;
const SUBAGENT_RESULT_CHARS: usize = 800;
const SUMMARY_CHARS: usize = 160;
const INPUT_CHARS: usize = 120;
const TRAILER: &str = "<artifact-content-authored-by-others/>";
const HINT_BYTES: u64 = 64 * 1024;

static REMINDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<system-reminder>.*?</system-reminder>").unwrap());
static PASTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?pasted_content[^>]*>").unwrap());
static FROM_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"from-name="([^"]*)""#).unwrap());
static AGENT_NOISE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<tools-used-before-summary>.*?</tools-used-before-summary>|<usage>.*?</usage>|(?m)^\s*\[Harness note[^\]]*\]|(?m)^\s*\[harness:[^\n]*|(?m)^\s*(?:&lt;|<)artifact-content-authored-by-others/(?:&gt;|>)\s*$|(?m)^This agent read Artifact content written by people other than you[^\n]*").unwrap());
static BACKGROUND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"moved to the background as task|moved to the background \(ID:|running in background with ID:|^Async agent launched").unwrap());
static CACHE: LazyLock<Mutex<HashMap<PathBuf, Tail>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static AGENT_FILES: LazyLock<Mutex<HashMap<PathBuf, HashMap<String, PathBuf>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static AGENT_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{6,80}$").unwrap());

fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    format!("{}…", s.chars().take(max).collect::<String>().trim_end())
}

fn between<'a>(s: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = s.find(open)? + open.len();
    let rest = &s[start..];
    Some(rest.find(close).map(|end| &rest[..end]).unwrap_or(rest))
}

fn block_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

fn before_trailer(s: &str) -> &str {
    s.find(TRAILER).map(|i| &s[..i]).unwrap_or(s)
}

fn first_line(s: &str) -> &str {
    s.trim().lines().next().unwrap_or("")
}

fn input_str<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| input.get(*k).and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
}

pub fn summary(name: &str, input: &Value) -> String {
    let picked = match name {
        "Bash" | "PowerShell" | "Monitor" => input_str(input, &["command"]).map(first_line),
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => input_str(input, &["file_path", "notebook_path", "path"]),
        "Grep" | "Glob" => input_str(input, &["pattern"]),
        "WebSearch" => input_str(input, &["query"]),
        "WebFetch" => input_str(input, &["url"]),
        "Skill" => input_str(input, &["skill", "command"]),
        "AskUserQuestion" => input.get("questions").and_then(Value::as_array).and_then(|q| q.first()).and_then(|q| input_str(q, &["question"])),
        _ => None,
    };
    if let Some(p) = picked {
        return clip(p, SUMMARY_CHARS);
    }
    if let Some(rest) = name.strip_prefix("mcp__") {
        return rest.splitn(2, "__").collect::<Vec<_>>().join(" · ");
    }
    if let Some(c) = input_str(input, &["command"]) {
        return clip(first_line(c), SUMMARY_CHARS);
    }
    clip(&json::stringify(input), INPUT_CHARS)
}

fn questions(input: &Value) -> Value {
    let list = input.get("questions").and_then(Value::as_array).cloned().unwrap_or_default();
    Value::Array(
        list.iter()
            .map(|q| {
                let options: Vec<Value> = q.get("options").and_then(Value::as_array).into_iter().flatten().map(|o| json!({ "label": input_str(o, &["label"]).unwrap_or(""), "description": input_str(o, &["description"]).unwrap_or("") })).collect();
                json!({ "question": input_str(q, &["question"]).unwrap_or(""), "header": input_str(q, &["header"]).unwrap_or(""), "multiSelect": truthy(q.get("multiSelect")), "options": options })
            })
            .collect(),
    )
}

fn agent_report(text: &str) -> String {
    let body = text.split("\nagentId: ").next().unwrap_or("");
    let body = if body.starts_with("agentId: ") { "" } else { body };
    let body = match body.find("[Subagent hand-back]").and_then(|i| body[i..].find("The report follows:").map(|j| i + j)) {
        Some(at) => body[at..].split_once('\n').map(|(_, r)| r).unwrap_or("").lines().map(|l| l.strip_prefix("  ").unwrap_or(l)).collect::<Vec<_>>().join("\n"),
        None => body.to_string(),
    };
    clip(&AGENT_NOISE.replace_all(&body, ""), SUBAGENT_RESULT_CHARS)
}

struct Builder {
    items: Vec<Value>,
    uses: HashMap<String, usize>,
    sidechain: bool,
}

impl Builder {
    fn user(&mut self, text: &str, at: &Value, meta: bool) {
        if text.contains("<task-notification>") {
            return self.notification(text);
        }
        if meta {
            if text.trim_start().starts_with("Another Claude session sent a message:") {
                let inner = text.find("<cross-session-message").and_then(|i| between(&text[i..], ">", "</cross-session-message>")).unwrap_or("");
                let inner = REMINDER.replace_all(before_trailer(inner), "");
                if !inner.trim().is_empty() {
                    let from = FROM_NAME.captures(text).map(|c| c[1].to_string());
                    let mut item = json!({ "kind": "user", "text": inner.trim(), "at": at });
                    if let Some(from) = from {
                        item["from"] = json!(from);
                    }
                    self.items.push(item);
                }
            }
            return;
        }
        let t = text.trim_start();
        if ["<local-command-caveat>", "<local-command-stdout>", "<local-command-stderr>", "<bash-stdout>", "<bash-stderr>"].iter().any(|p| t.starts_with(p)) {
            return;
        }
        let shown = if let Some(name) = between(t, "<command-name>", "</command-name>").filter(|_| t.starts_with("<command-")) {
            let args = between(t, "<command-args>", "</command-args>").unwrap_or("").trim();
            if args.is_empty() { name.trim().to_string() } else { format!("{} {args}", name.trim()) }
        } else if let Some(cmd) = between(t, "<bash-input>", "</bash-input>").filter(|_| t.starts_with("<bash-input>")) {
            format!("! {}", cmd.trim())
        } else {
            PASTED.replace_all(&REMINDER.replace_all(before_trailer(text), ""), "").trim().to_string()
        };
        if !shown.is_empty() {
            self.items.push(json!({ "kind": "user", "text": shown, "at": at }));
        }
    }

    fn notification(&mut self, text: &str) {
        let Some(id) = between(text, "<tool-use-id>", "</tool-use-id>").map(str::trim) else { return };
        let Some(&i) = self.uses.get(id) else { return };
        let status = between(text, "<status>", "</status>").map(str::trim).unwrap_or("");
        let item = &mut self.items[i];
        item["status"] = json!(if status == "completed" { "ok" } else { "error" });
        if item["kind"] == "subagent"
            && let Some(result) = between(text, "<result>", "</result>")
        {
            let report = agent_report(result);
            if !report.is_empty() {
                item["result"] = json!(report);
            }
        }
    }

    fn tool_use(&mut self, c: &Value) {
        let id = c.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let name = c.get("name").and_then(Value::as_str).unwrap_or("");
        let input = c.get("input").cloned().unwrap_or(Value::Null);
        let item = if name == "Task" || name == "Agent" {
            json!({ "kind": "subagent", "id": id, "description": input_str(&input, &["description"]).map(|d| clip(d, SUMMARY_CHARS)).unwrap_or_default(), "agentType": input_str(&input, &["subagent_type"]).unwrap_or("general-purpose"), "status": "running" })
        } else {
            let mut tool = json!({ "kind": "tool", "id": id, "name": name, "summary": summary(name, &input), "status": "running" });
            if name == "AskUserQuestion" {
                tool["questions"] = questions(&input);
            }
            tool
        };
        if !id.is_empty() {
            self.uses.insert(id, self.items.len());
        }
        self.items.push(item);
    }

    fn tool_result(&mut self, c: &Value) {
        let Some(&i) = c.get("tool_use_id").and_then(Value::as_str).and_then(|id| self.uses.get(id)) else { return };
        let text = block_text(c.get("content").unwrap_or(&Value::Null));
        let error = truthy(c.get("is_error"));
        let item = &mut self.items[i];
        if !error && BACKGROUND.is_match(text.trim_start()) {
            return;
        }
        item["status"] = json!(if error { "error" } else { "ok" });
        if item["kind"] == "subagent" {
            let report = agent_report(&text);
            if !report.is_empty() {
                item["result"] = json!(report);
            }
        } else if error || item["name"] == "Bash" || item["name"] == "PowerShell" || item["name"] == "AskUserQuestion" {
            let out = clip(&text, TOOL_RESULT_CHARS);
            if !out.is_empty() {
                item["result"] = json!(out);
            }
        }
    }

    fn entry(&mut self, j: &Value) {
        if (!self.sidechain && truthy(j.get("isSidechain"))) || truthy(j.get("isCompactSummary")) || truthy(j.get("isVisibleInTranscriptOnly")) {
            return;
        }
        let kind = j.get("type").and_then(Value::as_str).unwrap_or("");
        let at = j.get("timestamp").cloned().unwrap_or(Value::Null);
        let meta = truthy(j.get("isMeta"));
        let Some(content) = j.get("message").and_then(|m| m.get("content")) else { return };
        match (kind, content) {
            ("user", Value::String(s)) => self.user(s, &at, meta),
            ("user", Value::Array(blocks)) => {
                for c in blocks {
                    match c.get("type").and_then(Value::as_str) {
                        Some("tool_result") => self.tool_result(c),
                        Some("text") => self.user(c.get("text").and_then(Value::as_str).unwrap_or(""), &at, meta),
                        _ => {}
                    }
                }
            }
            ("assistant", Value::Array(blocks)) => {
                for c in blocks {
                    match c.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            let text = REMINDER.replace_all(c.get("text").and_then(Value::as_str).unwrap_or(""), "");
                            if !text.trim().is_empty() {
                                self.items.push(json!({ "kind": "assistant", "text": text.trim(), "at": at }));
                            }
                        }
                        Some("thinking") => {
                            let text = c.get("thinking").and_then(Value::as_str).unwrap_or("").trim();
                            if !text.is_empty() {
                                self.items.push(json!({ "kind": "thinking", "text": text, "at": at }));
                            }
                        }
                        Some("tool_use") => self.tool_use(c),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

pub fn normalize(body: &str) -> Vec<Value> {
    normalize_with(body, false)
}

pub fn normalize_with(body: &str, sidechain: bool) -> Vec<Value> {
    let mut b = Builder { items: Vec::new(), uses: HashMap::new(), sidechain };
    for line in body.split('\n') {
        if !(line.contains("\"type\":\"user\"") || line.contains("\"type\":\"assistant\"")) {
            continue;
        }
        let Some(j) = json::parse(line) else { continue };
        b.entry(&j);
    }
    b.items
}

pub fn tail(buf: &[u8], cut: bool) -> String {
    let from = if cut { buf.iter().position(|b| *b == b'\n').map(|p| p + 1).unwrap_or(buf.len()) } else { 0 };
    String::from_utf8_lossy(&buf[from..]).into_owned()
}

pub fn read_tail(file: &Path, max: u64) -> Option<(String, bool)> {
    let size = std::fs::metadata(file).ok()?.len();
    let start = size.saturating_sub(max);
    let mut f = std::fs::File::open(file).ok()?;
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some((tail(&buf, start > 0), start > 0))
}

pub fn last(items: &[Value], limit: usize) -> &[Value] {
    &items[items.len().saturating_sub(limit)..]
}

#[derive(Clone)]
struct Tail {
    size: u64,
    mtime: f64,
    window: u64,
    items: Vec<Value>,
    cut: bool,
}

impl Tail {
    fn enough(&self, limit: usize) -> bool {
        self.items.len() >= limit || !self.cut || self.window >= MAX_TAIL_BYTES
    }
}

pub fn of_file(file: &Path, limit: usize) -> Value {
    of_file_with(file, limit, false)
}

fn of_file_with(file: &Path, limit: usize, sidechain: bool) -> Value {
    let Ok(meta) = std::fs::metadata(file) else { return json!({ "items": [], "missing": true }) };
    let size = meta.len();
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
    let cached = CACHE.lock().unwrap().get(file).filter(|r| r.size == size && r.mtime == mtime).cloned();
    let read = match cached {
        Some(r) if r.enough(limit) => r,
        previous => {
            let mut window = previous.map(|r| r.window * 2).unwrap_or(TAIL_BYTES).min(MAX_TAIL_BYTES);
            loop {
                let Some((body, cut)) = read_tail(file, window) else { return json!({ "items": [], "missing": true }) };
                let r = Tail { size, mtime, window, items: normalize_with(&body, sidechain), cut };
                if r.enough(limit) {
                    CACHE.lock().unwrap().insert(file.to_path_buf(), r.clone());
                    break r;
                }
                window = (window * 2).min(MAX_TAIL_BYTES);
            }
        }
    };
    let shown = last(&read.items, limit);
    json!({ "items": shown, "cut": read.cut || shown.len() < read.items.len() })
}

pub fn valid_agent(id: &str) -> bool {
    AGENT_ID.is_match(id)
}

fn subagents_dir(transcript: &Path, conversation: &str) -> PathBuf {
    transcript.parent().unwrap_or(Path::new("")).join(conversation).join("subagents")
}

fn scan_agents(dir: &Path) -> HashMap<String, PathBuf> {
    let mut found = HashMap::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(stem) = name.strip_suffix(".meta.json") else { continue };
        let Some(meta) = std::fs::read_to_string(entry.path()).ok().and_then(|t| json::parse(&t)) else { continue };
        if let Some(id) = meta.get("toolUseId").and_then(Value::as_str) {
            found.insert(id.to_string(), dir.join(format!("{stem}.jsonl")));
        }
    }
    found
}

pub fn agent_file(dir: &Path, tool_use_id: &str) -> Option<PathBuf> {
    let mut known = AGENT_FILES.lock().unwrap();
    if let Some(f) = known.get(dir).and_then(|m| m.get(tool_use_id)) {
        return Some(f.clone());
    }
    let scanned = scan_agents(dir);
    let found = scanned.get(tool_use_id).cloned();
    known.insert(dir.to_path_buf(), scanned);
    found
}

pub fn hint_of(file: &Path) -> Option<String> {
    let (body, _) = read_tail(file, HINT_BYTES)?;
    let items = normalize_with(&body, true);
    items.iter().rev().find_map(|i| match i["kind"].as_str() {
        Some("tool") if i["name"].as_str().is_some_and(|n| n.starts_with("mcp__")) => i["summary"].as_str().map(str::to_string),
        Some("tool") => Some(format!("{} {}", i["name"].as_str().unwrap_or(""), i["summary"].as_str().unwrap_or("")).trim().to_string()),
        Some("subagent") => i["description"].as_str().map(str::to_string),
        Some("assistant") => i["text"].as_str().map(|t| clip(first_line(t), SUMMARY_CHARS)),
        _ => None,
    })
}

pub fn with_hints(mut out: Value, dir: &Path) -> Value {
    if let Some(items) = out.get_mut("items").and_then(Value::as_array_mut) {
        for item in items.iter_mut().filter(|i| i["kind"] == "subagent" && i["status"] == "running") {
            let hint = item["id"].as_str().and_then(|id| agent_file(dir, id)).and_then(|f| hint_of(&f));
            if let Some(h) = hint {
                item["hint"] = json!(h);
            }
        }
    }
    out
}

pub fn of_agent(dir: &Path, tool_use_id: &str, limit: usize) -> Value {
    match agent_file(dir, tool_use_id) {
        Some(file) => with_hints(of_file_with(&file, limit, true), dir),
        None => json!({ "items": [], "missing": true }),
    }
}

pub fn of_conversation(conversation: &str, agent: Option<&str>, limit: usize) -> Value {
    if crate::agents::index::is_antigravity(conversation) {
        return json!({ "unsupported": true });
    }
    let Some(file) = crate::sessions::registry::transcript_of(conversation) else { return json!({ "items": [], "missing": true }) };
    let dir = subagents_dir(&file, conversation);
    match agent {
        Some(id) => of_agent(&dir, id, limit),
        None => with_hints(of_file(&file, limit), &dir),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_report_drops_harness_preamble() {
        let text = "&lt;artifact-content-authored-by-others/&gt;\nThis agent read Artifact content written by people other than you, and its report below may relay it.\n\n[harness: subagent output matched instruction-shaped pattern(s): x]\n\nDone: all good.";
        assert_eq!(agent_report(text), "Done: all good.");
    }

    #[test]
    fn agent_report_unwraps_hand_back_frame() {
        let text = "[Subagent hand-back] The text below is the final report. The report follows:\n  Line one.\n  \n  - item";
        assert_eq!(agent_report(text), "Line one.\n\n- item");
    }

    fn line(v: Value) -> String {
        json::stringify(&v)
    }

    fn user(content: Value) -> String {
        line(json!({ "type": "user", "timestamp": "2026-12-21T10:00:00.000Z", "message": { "role": "user", "content": content } }))
    }

    fn assistant(content: Value) -> String {
        line(json!({ "type": "assistant", "timestamp": "2026-12-21T10:00:01.000Z", "message": { "role": "assistant", "content": content } }))
    }

    fn fixture() -> String {
        [
            line(json!({ "type": "custom-title", "customTitle": "Demo" })),
            user(json!("Fix the login, please")),
            line(json!({ "type": "user", "isMeta": true, "message": { "content": "<local-command-caveat>Caveat</local-command-caveat>" } })),
            user(json!("<command-name>/review</command-name>\n<command-message>review</command-message>\n<command-args>now</command-args>")),
            assistant(json!([{ "type": "thinking", "thinking": "", "signature": "secret plan" }])),
            assistant(json!([{ "type": "text", "text": "Looking at it." }, { "type": "tool_use", "id": "t1", "name": "Bash", "input": { "command": "npm test\nnpm run lint" } }])),
            user(json!([{ "type": "tool_result", "tool_use_id": "t1", "content": "3 passing" }])),
            assistant(json!([{ "type": "tool_use", "id": "t2", "name": "Read", "input": { "file_path": "/repo/src/login.js" } }])),
            user(json!([{ "type": "tool_result", "tool_use_id": "t2", "content": [{ "type": "text", "text": "File does not exist." }], "is_error": true }])),
            assistant(json!([{ "type": "tool_use", "id": "t3", "name": "Agent", "input": { "description": "Review the fix", "subagent_type": "reviewer", "prompt": "Review it" } }])),
            line(json!({ "type": "assistant", "isSidechain": true, "message": { "content": [{ "type": "text", "text": "subagent inner text" }] } })),
            user(json!([{ "type": "tool_result", "tool_use_id": "t3", "content": [{ "type": "text", "text": "Looks good.\nagentId: abc (use SendMessage)\n<usage>tokens: 1</usage>" }] }])),
            assistant(json!([{ "type": "tool_use", "id": "t4", "name": "Agent", "input": { "description": "Background check", "subagent_type": "tester", "run_in_background": true } }])),
            user(json!([{ "type": "tool_result", "tool_use_id": "t4", "content": [{ "type": "text", "text": "Async agent launched successfully.\nagentId: def" }] }])),
            assistant(json!([{ "type": "tool_use", "id": "t5", "name": "mcp__browser__click", "input": { "ref": "e1" } }, { "type": "tool_use", "id": "t6", "name": "Grep", "input": { "pattern": "loginUser" } }])),
            user(json!([{ "type": "text", "text": "<system-reminder>ignore me</system-reminder>" }])),
            line(json!({ "type": "user", "isCompactSummary": true, "message": { "content": "This session is being continued, summary" } })),
            line(json!({ "type": "user", "isMeta": true, "message": { "content": "Another Claude session sent a message:\n<cross-session-message from=\"x\" from-name=\"Board\" from-mode=\"prompting\">\nNew task for you\n\n<artifact-content-authored-by-others/>\nHarness trailer\n</cross-session-message>" } })),
        ]
        .join("\n")
    }

    #[test]
    fn tools_are_joined_with_their_results_and_noise_is_left_out() {
        let items = normalize(&fixture());
        let kinds: Vec<&str> = items.iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, vec!["user", "user", "assistant", "tool", "tool", "subagent", "subagent", "tool", "tool", "user"]);
        assert_eq!(items[0]["text"], "Fix the login, please");
        assert_eq!(items[0]["at"], "2026-12-21T10:00:00.000Z");
        assert_eq!(items[1]["text"], "/review now");
        assert_eq!(items[2]["text"], "Looking at it.");
        assert_eq!((items[3]["name"].as_str(), items[3]["summary"].as_str(), items[3]["status"].as_str(), items[3]["result"].as_str()), (Some("Bash"), Some("npm test"), Some("ok"), Some("3 passing")));
        assert_eq!((items[4]["summary"].as_str(), items[4]["status"].as_str(), items[4]["result"].as_str()), (Some("/repo/src/login.js"), Some("error"), Some("File does not exist.")));
        assert_eq!((items[5]["description"].as_str(), items[5]["agentType"].as_str(), items[5]["status"].as_str(), items[5]["result"].as_str()), (Some("Review the fix"), Some("reviewer"), Some("ok"), Some("Looks good.")));
        assert_eq!(items[6]["status"], "running");
        assert!(items[6].get("result").is_none());
        assert_eq!((items[7]["summary"].as_str(), items[7]["status"].as_str()), (Some("browser · click"), Some("running")));
        assert_eq!(items[8]["summary"], "loginUser");
        assert_eq!((items[9]["text"].as_str(), items[9]["from"].as_str()), (Some("New task for you"), Some("Board")));
        let all = json::stringify(&Value::Array(items));
        assert!(!all.contains("secret plan") && !all.contains("subagent inner text") && !all.contains("ignore me") && !all.contains("Caveat") && !all.contains("being continued") && !all.contains("Harness trailer"));
    }

    #[test]
    fn a_task_notification_finishes_a_background_subagent() {
        let body = [
            assistant(json!([{ "type": "tool_use", "id": "t9", "name": "Task", "input": { "description": "Long job", "subagent_type": "researcher" } }])),
            user(json!([{ "type": "tool_result", "tool_use_id": "t9", "content": "Async agent launched successfully." }])),
            user(json!("<task-notification>\n<task-id>a1</task-id>\n<tool-use-id>t9</tool-use-id>\n<status>completed</status>\n<result>Found it.\nagentId: a1</result>\n</task-notification>")),
            assistant(json!([{ "type": "tool_use", "id": "t10", "name": "Bash", "input": { "command": "sleep 99", "run_in_background": true } }])),
            user(json!([{ "type": "tool_result", "tool_use_id": "t10", "content": "Command running in background with ID: b7" }])),
            user(json!("<task-notification>\n<task-id>b7</task-id>\n<tool-use-id>t10</tool-use-id>\n<status>failed</status>\n</task-notification>")),
        ]
        .join("\n");
        let items = normalize(&body);
        assert_eq!(items.len(), 2);
        assert_eq!((items[0]["status"].as_str(), items[0]["result"].as_str()), (Some("ok"), Some("Found it.")));
        assert_eq!(items[1]["status"], "error");
    }

    #[test]
    fn other_tools_are_summarised_by_their_input() {
        assert_eq!(summary("WebFetch", &json!({ "url": "https://example.com" })), "https://example.com");
        assert_eq!(summary("TodoWrite", &json!({ "todos": [] })), r#"{"todos":[]}"#);
        assert_eq!(summary("Other", &json!({ "x": "y".repeat(300) })).chars().count(), INPUT_CHARS + 1);
    }

    #[test]
    fn the_tail_starts_at_the_first_whole_line_and_keeps_the_last_items() {
        let body = format!("{}\n{}\n{}", "\"type\":\"user\",\"message\":{\"content\":\"cut", user(json!("first")), user(json!("second")));
        let items = normalize(&tail(body.as_bytes(), true));
        assert_eq!(items.iter().map(|i| i["text"].as_str().unwrap()).collect::<Vec<_>>(), vec!["first", "second"]);
        assert_eq!(normalize(&tail(user(json!("whole")).as_bytes(), false))[0]["text"], "whole");
        assert_eq!(last(&items, 1)[0]["text"], "second");
        assert_eq!(last(&items, 9).len(), 2);
    }

    #[test]
    fn a_file_is_read_from_its_tail_with_a_limit() {
        let dir = std::env::temp_dir().join(format!("conversation-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("c.jsonl");
        std::fs::write(&file, (0..5).map(|n| user(json!(format!("m{n}")))).collect::<Vec<_>>().join("\n")).unwrap();
        let r = of_file(&file, 2);
        assert_eq!(r["items"].as_array().unwrap().iter().map(|i| i["text"].as_str().unwrap()).collect::<Vec<_>>(), vec!["m3", "m4"]);
        assert_eq!(r["cut"], true);
        assert_eq!(of_file(&file, 10)["cut"], false);
        assert_eq!(of_file(&dir.join("none.jsonl"), 10)["missing"], true);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn thinking_with_text_is_kept_and_empty_or_signed_only_thinking_is_not() {
        let body = [
            assistant(json!([{ "type": "thinking", "thinking": "", "signature": "SIG123" }])),
            assistant(json!([{ "type": "redacted_thinking", "data": "xyz" }])),
            assistant(json!([{ "type": "thinking", "thinking": "  Plan: read the file.  ", "signature": "SIG456" }])),
        ]
        .join("\n");
        let items = normalize(&body);
        assert_eq!(items.len(), 1);
        assert_eq!((items[0]["kind"].as_str(), items[0]["text"].as_str()), (Some("thinking"), Some("Plan: read the file.")));
        assert!(!json::stringify(&Value::Array(items)).contains("SIG"));
    }

    #[test]
    fn a_question_with_options_keeps_its_questions_and_its_answer() {
        let input = json!({ "questions": [
            { "question": "Which color?", "header": "Color", "multiSelect": false, "options": [{ "label": "Red", "description": "Warm" }, { "label": "Green" }] },
            { "question": "Sizes?", "header": "Size", "multiSelect": true, "options": [{ "label": "S" }, { "label": "L" }] },
        ] });
        let body = [
            assistant(json!([{ "type": "tool_use", "id": "q1", "name": "AskUserQuestion", "input": input }])),
            assistant(json!([{ "type": "tool_use", "id": "q2", "name": "AskUserQuestion", "input": { "questions": [{ "question": "Go?", "options": [{ "label": "Yes" }] }] } }])),
            user(json!([{ "type": "tool_result", "tool_use_id": "q2", "content": "User answered: \"Go?\"=\"Yes\"" }])),
        ]
        .join("\n");
        let items = normalize(&body);
        assert_eq!((items[0]["summary"].as_str(), items[0]["status"].as_str()), (Some("Which color?"), Some("running")));
        assert_eq!(items[0]["questions"][0]["options"][0], json!({ "label": "Red", "description": "Warm" }));
        assert_eq!(items[0]["questions"][0]["options"][1]["description"], "");
        assert_eq!((items[0]["questions"][0]["multiSelect"].as_bool(), items[0]["questions"][1]["multiSelect"].as_bool()), (Some(false), Some(true)));
        assert_eq!((items[1]["status"].as_str(), items[1]["result"].as_str()), (Some("ok"), Some("User answered: \"Go?\"=\"Yes\"")));
    }

    #[test]
    fn a_subagent_is_found_by_its_tool_use_id_and_shows_its_own_work_and_a_hint_while_running() {
        let root = std::env::temp_dir().join(format!("conversation-agents-{}", std::process::id()));
        let dir = root.join("subagents");
        std::fs::create_dir_all(&dir).unwrap();
        let side = |v: Value| {
            let mut v = v;
            v["isSidechain"] = json!(true);
            line(v)
        };
        std::fs::write(dir.join("agent-abc123.meta.json"), r#"{"agentType":"reviewer","description":"Review","toolUseId":"toolu_PARENT1"}"#).unwrap();
        let agent_body = [
            side(json!({ "type": "user", "message": { "content": "Review the diff" } })),
            side(json!({ "type": "assistant", "message": { "content": [{ "type": "thinking", "thinking": "Look at git diff" }, { "type": "text", "text": "Checking." }, { "type": "tool_use", "id": "s1", "name": "Bash", "input": { "command": "git diff --stat" } }] } })),
        ]
        .join("\n");
        std::fs::write(dir.join("agent-abc123.jsonl"), &agent_body).unwrap();
        let detail = of_agent(&dir, "toolu_PARENT1", 50);
        let kinds: Vec<&str> = detail["items"].as_array().unwrap().iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, vec!["user", "thinking", "assistant", "tool"]);
        assert_eq!(of_agent(&dir, "toolu_OTHER", 50)["missing"], true);
        let parent = json!({ "items": [{ "kind": "subagent", "id": "toolu_PARENT1", "status": "running" }, { "kind": "subagent", "id": "toolu_DONE", "status": "ok" }] });
        let hinted = with_hints(parent, &dir);
        assert_eq!(hinted["items"][0]["hint"], "Bash git diff --stat");
        assert!(hinted["items"][1].get("hint").is_none());
        assert!(valid_agent("toolu_PARENT1") && !valid_agent("../etc") && !valid_agent("a b"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
