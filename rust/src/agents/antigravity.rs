use crate::agents::index::Agent;
use regex::Regex;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::LazyLock;

pub const ID: &str = "antigravity";
pub const NAME: &str = "Antigravity CLI";
pub const DEFAULT_MODEL: &str = "gemini-4-neon-medium";
pub const MODELS: [&str; 11] = ["gemini-4-neon-low", "gemini-4-neon-medium", "gemini-4-neon-high", "gemini-4-neon-xhigh", "gemini-4-carbon-low", "gemini-4-carbon-medium", "gemini-4-carbon-high", "gemini-4-hydrogen-low", "gemini-4-hydrogen-medium", "gemini-4-hydrogen-high", "gemini-4-hydrogen-xhigh"];
pub const MODE: &str = "accept-edits";
pub static ENV_VARIABLES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(CLAUDE_CODE_|CLAUDECODE|CLAUDE_PID|CLAUDE_ENV_FILE|CLAUDE_AGENT_SDK|CLAUDE_EFFORT|AI_AGENT|ELECTRON_RUN_AS_NODE|MCP_TIMEOUT)").unwrap());
static UUID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$").unwrap());
static HOSTED_BIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(antigravity|\bagy)(\.exe)?\b").unwrap());

fn text(options: &Value, key: &str) -> String {
    match options.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => crate::core::json::stringify(other),
    }
}

pub fn home() -> PathBuf {
    crate::core::platform::home_dir().join(".gemini").join("antigravity-cli")
}

pub fn conversations_dir() -> PathBuf {
    home().join("conversations")
}

pub fn is_model(model: &str) -> bool {
    MODELS.contains(&model)
}

pub fn binary() -> Option<String> {
    if let Ok(b) = std::env::var("AGY_BIN")
        && !b.is_empty()
    {
        return std::path::Path::new(&b).is_file().then_some(b);
    }
    let name = format!("agy{}", crate::core::platform::EXE);
    let mut places: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    places.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin"), crate::core::platform::home_dir().join(".local").join("bin")]);
    places.into_iter().map(|d| d.join(&name)).find(|f| f.is_file()).map(|f| f.to_string_lossy().to_string())
}

pub fn cli() -> String {
    binary().unwrap_or_else(|| format!("agy{}", crate::core::platform::EXE))
}

#[cfg(test)]
const FULL_SCREEN: &str = r#"{"altScreenMode":"always"}"#;

const TRUST_RULES: [(&str, &[&str], &[&str]); 8] = [
    (
        "aws",
        &["aws"],
        &["aws secretsmanager", "aws ssm get-parameter", "aws ssm get-parameters", "aws ssm start-session", "aws ssm send-command", "aws kms", "aws ecr get-login", "aws ecr get-login-password", "aws ecr get-authorization-token", "aws sts get-session-token"],
    ),
    ("gh", &["gh"], &["gh secret", "gh variable"]),
    ("git commit", &["git commit"], &[]),
    ("git push", &["git push"], &[]),
    ("git merge", &["git merge"], &[]),
    ("git tag", &["git tag"], &[]),
    ("servidor cambio", &["ssh"], &[]),
    ("servidor copia", &["scp", "rsync", "sftp"], &[]),
];

pub fn trust_permissions(trust: &Value, saved: &Value) -> Option<Value> {
    let keys: Vec<&str> = match trust {
        Value::Array(keys) => keys.iter().filter_map(Value::as_str).collect(),
        Value::Bool(true) => TRUST_RULES.iter().map(|(k, _, _)| *k).collect(),
        _ => return None,
    };
    let mut allow: Vec<Value> = saved.get("allow").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut ask: Vec<Value> = saved.get("ask").and_then(Value::as_array).cloned().unwrap_or_default();
    let before = (allow.len(), ask.len());
    for (_, allows, asks) in TRUST_RULES.iter().filter(|(k, _, _)| keys.contains(k)) {
        allow.extend(allows.iter().map(|c| json!(format!("command({c})"))));
        ask.extend(asks.iter().map(|c| json!(format!("command({c})"))));
    }
    if (allow.len(), ask.len()) == before {
        return None;
    }
    let mut out = saved.as_object().cloned().unwrap_or_default();
    out.insert("allow".into(), Value::Array(allow));
    out.insert("ask".into(), Value::Array(ask));
    Some(Value::Object(out))
}

fn saved_permissions() -> Value {
    std::fs::read_to_string(home().join("settings.json")).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v.get("permissions").cloned()).unwrap_or(Value::Null)
}

pub fn session_settings(trust: &Value, saved: &Value) -> String {
    let mut s = json!({ "altScreenMode": "always" });
    if let Some(p) = trust_permissions(trust, saved) {
        s["permissions"] = p;
    }
    s.to_string()
}

pub fn hosted_args(options: &Value) -> Vec<String> {
    let model = Some(text(options, "model")).filter(|m| is_model(m)).unwrap_or_else(|| DEFAULT_MODEL.to_string());
    let trust = options.get("trust").cloned().unwrap_or(Value::Null);
    let settings = session_settings(&trust, &if trust.is_null() { Value::Null } else { saved_permissions() });
    let mut out = vec!["--conversation".to_string(), text(options, "conversation"), "--model".into(), model, "--mode".into(), MODE.into(), "--settings".into(), settings];
    if trust.as_str() == Some("all") {
        out.push("--dangerously-skip-permissions".into());
    }
    out
}

pub fn create_args(options: &Value) -> Vec<String> {
    vec!["-p".into(), text(options, "prompt"), "--output-format".into(), "json".into(), "--model".into(), text(options, "model")]
}

pub fn one_shot_args(options: &Value) -> Vec<String> {
    vec!["-p".into(), text(options, "prompt"), "--model".into(), text(options, "model")]
}

pub fn created_conversation(output: &str) -> Option<String> {
    let line = output.lines().rev().find(|l| l.trim_start().starts_with('{'))?;
    let v = crate::core::json::parse(line.trim())?;
    if v.get("status").and_then(Value::as_str) != Some("SUCCESS") {
        return None;
    }
    v.get("conversation_id").and_then(Value::as_str).filter(|c| UUID.is_match(c)).map(str::to_string)
}

/// It keeps what is typed while it works in its own queue, and writes it in the conversation only when the turn ends.
pub fn queues(conversation: &str) -> bool {
    live_entries().unwrap_or_default().iter().any(|e| text(e, "conversation") == conversation && text(e, "activity") != "idle")
}

pub fn log_of(conversation: &str) -> Option<PathBuf> {
    let f = home().join("brain").join(conversation).join(".system_generated").join("logs").join("transcript.jsonl");
    (UUID.is_match(conversation) && f.is_file()).then_some(f)
}

pub fn conversation_exists(conversation: &str) -> bool {
    UUID.is_match(conversation) && conversations_dir().join(format!("{conversation}.db")).is_file()
}

pub fn seen(conversation: &str, token: &str) -> bool {
    if !UUID.is_match(conversation) || token.is_empty() {
        return false;
    }
    let dir = conversations_dir();
    let needle = token.as_bytes();
    [format!("{conversation}.db-wal"), format!("{conversation}.db")].iter().any(|f| std::fs::read(dir.join(f)).is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle)))
}

pub fn is_hosted_command_line(line: &str) -> bool {
    HOSTED_BIN.is_match(line) && line.contains("--conversation")
}

fn runs(pid: u32, conversation: &str) -> bool {
    if cfg!(windows) {
        return true;
    }
    let line = crate::core::platform::command_line(pid);
    is_hosted_command_line(&line) && line.contains(conversation)
}

pub fn live_entries() -> Option<Vec<Value>> {
    let mut out = Vec::new();
    let activity: std::collections::HashMap<String, Value> = crate::sessions::host::host_request("GET", "/sessions", None)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|h| Some((h.get("conversation")?.as_str()?.to_string(), h.get("activity")?.clone())))
        .collect();
    for e in crate::sessions::host::read_config() {
        let conversation = text(&e, "conversation");
        let agent = match e.get("agent").and_then(Value::as_str) {
            Some(a) => Some(a.to_string()),
            None => crate::agents::index::recorded(&conversation).and_then(|r| r.get("agent").and_then(Value::as_str).map(str::to_string)),
        };
        if agent.as_deref() != Some(ID) {
            continue;
        }
        let Some(pid) = e.get("pid").and_then(Value::as_u64).filter(|p| *p > 0) else { continue };
        let Some(started) = e.get("startedMs").and_then(Value::as_f64) else { continue };
        if conversation.is_empty() || !runs(pid as u32, &conversation) {
            continue;
        }
        out.push(json!({
            "name": e.get("name").cloned().unwrap_or(Value::Null),
            "conversation": conversation,
            "cwd": e.get("cwd").cloned().unwrap_or(Value::Null),
            "pid": pid,
            "startedMs": started,
            "background": false,
            "statusSinceMs": null,
            "agent": ID,
            "activity": activity.get(&conversation).cloned().unwrap_or(Value::Null),
            "model": e.get("model").filter(|m| m.is_string()).cloned().or_else(|| crate::agents::index::recorded(&conversation).and_then(|r| r.get("model").cloned())).unwrap_or(Value::Null),
        }));
    }
    Some(out)
}

pub struct Antigravity;

impl Agent for Antigravity {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        NAME
    }
    fn home(&self) -> PathBuf {
        home()
    }
    fn sessions_dir(&self) -> PathBuf {
        home().join("presence")
    }
    fn transcripts_dir(&self) -> PathBuf {
        conversations_dir()
    }
    fn credentials_file(&self) -> PathBuf {
        home().join("settings.json")
    }
    fn transcript_folder(&self, _root: &str) -> String {
        String::new()
    }
    fn env_variables(&self) -> &'static Regex {
        &ENV_VARIABLES
    }
    fn token_variable(&self) -> &'static str {
        ""
    }
    fn cli(&self) -> String {
        cli()
    }
    fn command(&self, args: &[String], _fallback: Option<&str>) -> (String, Vec<String>) {
        (cli(), args.to_vec())
    }
    fn editor_binary(&self) -> Option<String> {
        None
    }
    fn hosted_args(&self, options: &Value) -> Vec<String> {
        hosted_args(options)
    }
    fn create_args(&self, options: &Value) -> Vec<String> {
        create_args(options)
    }
    fn wake_args(&self, prompt: &str) -> Vec<String> {
        one_shot_args(&json!({ "prompt": prompt, "model": DEFAULT_MODEL }))
    }
    fn one_shot_args(&self, options: &Value) -> Vec<String> {
        one_shot_args(options)
    }
    fn is_hosted_command_line(&self, line: &str) -> bool {
        is_hosted_command_line(line)
    }
    fn editor_url(&self, _conversation: Option<&str>) -> String {
        String::new()
    }
    fn folder_of_conversation(&self, id: &str) -> Option<String> {
        conversation_exists(id).then(|| conversations_dir().to_string_lossy().to_string())
    }
    fn live_entries(&self) -> Option<Vec<Value>> {
        live_entries()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_keys_become_rules_for_the_session_on_top_of_the_saved_ones() {
        let saved = json!({ "allow": ["command(ls)"] });
        let p = trust_permissions(&json!(["aws"]), &saved).unwrap();
        let allow: Vec<&str> = p["allow"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        let ask: Vec<&str> = p["ask"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(allow, vec!["command(ls)", "command(aws)"]);
        assert!(ask.contains(&"command(aws secretsmanager)"));
        assert!(!allow.contains(&"command(gh)"));
        assert!(trust_permissions(&json!(true), &Value::Null).unwrap()["allow"].as_array().unwrap().contains(&json!("command(git push)")));
        assert_eq!(trust_permissions(&json!("all"), &saved), None);
        assert_eq!(trust_permissions(&Value::Null, &saved), None);
        assert_eq!(session_settings(&Value::Null, &saved), FULL_SCREEN);
    }

    #[test]
    fn the_antigravity_adapter_resumes_by_conversation_with_its_model_and_accepts_edits() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(hosted_args(&json!({ "conversation": "c1", "model": "gemini-4-carbon-medium", "fresh": true, "profile": ["--model", "opus"] })), v(&["--conversation", "c1", "--model", "gemini-4-carbon-medium", "--mode", "accept-edits", "--settings", FULL_SCREEN]));
        assert_eq!(hosted_args(&json!({ "conversation": "c1", "model": "opus" })), v(&["--conversation", "c1", "--model", "gemini-4-neon-medium", "--mode", "accept-edits", "--settings", FULL_SCREEN]));
        assert_eq!(hosted_args(&json!({ "conversation": "c1", "model": "gemini-4-neon-medium", "trust": "all" })), v(&["--conversation", "c1", "--model", "gemini-4-neon-medium", "--mode", "accept-edits", "--settings", FULL_SCREEN, "--dangerously-skip-permissions"]));
        assert_eq!(create_args(&json!({ "prompt": "p", "model": "gemini-4-neon-medium" })), v(&["-p", "p", "--output-format", "json", "--model", "gemini-4-neon-medium"]));
        assert!(is_model("gemini-4-neon-xhigh") && !is_model("gemini-4-carbon-xhigh") && !is_model("opus"));
        assert!(is_hosted_command_line("/opt/homebrew/Caskroom/antigravity-cli/1.6.0/antigravity --conversation c1 --model m"));
        assert!(is_hosted_command_line("agy --conversation c1"));
        assert!(!is_hosted_command_line("/Users/a/.local/bin/claude --resume c1"));
        assert!(!is_hosted_command_line("agy -p hola"));
    }

    #[test]
    fn the_conversation_id_is_read_from_the_json_that_print_mode_returns() {
        let ok = r#"{"conversation_id":"645d31d1-c2b5-4993-a997-c4f3c302957e","status":"SUCCESS","response":"ok\n","num_turns":1}"#;
        assert_eq!(created_conversation(ok).as_deref(), Some("645d31d1-c2b5-4993-a997-c4f3c302957e"));
        assert_eq!(created_conversation(&format!("aviso\n{ok}\n")).as_deref(), Some("645d31d1-c2b5-4993-a997-c4f3c302957e"));
        assert_eq!(created_conversation(r#"{"conversation_id":"645d31d1-c2b5-4993-a997-c4f3c302957e","status":"ERROR"}"#), None);
        assert_eq!(created_conversation(r#"{"conversation_id":"x","status":"SUCCESS"}"#), None);
        assert_eq!(created_conversation(""), None);
    }

    #[test]
    fn a_delivery_mark_is_found_in_the_conversation_database_or_its_write_ahead_log() {
        let sb = crate::testkit::sandbox();
        let dir = sb.home.join(".gemini").join("antigravity-cli").join("conversations");
        std::fs::create_dir_all(&dir).unwrap();
        let id = "645d31d1-c2b5-4993-a997-c4f3c3029000";
        std::fs::write(dir.join(format!("{id}.db")), b"SQLite format 3\x00\x01Tablero: hola [env\xc3\xado E1]\x00").unwrap();
        std::fs::write(dir.join(format!("{id}.db-wal")), b"\x00\x02Tablero: otra [env\xc3\xado E2]").unwrap();
        assert!(conversation_exists(id));
        assert!(seen(id, "[envío E1]"));
        assert!(seen(id, "[envío E2]"));
        assert!(!seen(id, "[envío E3]"));
        assert!(!seen("645d31d1-c2b5-4993-a997-c4f3c3029001", "[envío E1]"));
        assert!(!conversation_exists("../x"));
    }
}
