use crate::core::config::Project;
use regex::Regex;
use serde_json::Value;
use std::path::PathBuf;

pub use crate::agents::{antigravity, claude};

pub trait Agent: Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn home(&self) -> PathBuf;
    fn sessions_dir(&self) -> PathBuf;
    fn transcripts_dir(&self) -> PathBuf;
    fn credentials_file(&self) -> PathBuf;
    fn transcript_folder(&self, root: &str) -> String;
    fn env_variables(&self) -> &'static Regex;
    fn token_variable(&self) -> &'static str;
    fn cli(&self) -> String;
    fn command(&self, args: &[String], fallback: Option<&str>) -> (String, Vec<String>);
    fn editor_binary(&self) -> Option<String>;
    fn hosted_args(&self, options: &Value) -> Vec<String>;
    fn create_args(&self, options: &Value) -> Vec<String>;
    fn wake_args(&self, prompt: &str) -> Vec<String>;
    fn one_shot_args(&self, options: &Value) -> Vec<String>;
    fn is_hosted_command_line(&self, line: &str) -> bool;
    fn editor_url(&self, conversation: Option<&str>) -> String;
    fn folder_of_conversation(&self, id: &str) -> Option<String>;
    fn live_entries(&self) -> Option<Vec<Value>>;
}

pub static AGENTS: [(&str, &dyn Agent); 1] = [("claude", &claude::Claude)];
pub static SESSION_AGENTS: [(&str, &dyn Agent); 2] = [("claude", &claude::Claude), ("antigravity", &antigravity::Antigravity)];

pub fn agent_for(project: Option<&Project>) -> &'static dyn Agent {
    let id = project.map(|p| p.agent.as_str()).unwrap_or("");
    AGENTS.iter().find(|(k, _)| *k == id).map(|(_, a)| *a).unwrap_or(&claude::Claude)
}

pub fn for_project(id: &str) -> &'static dyn Agent {
    agent_for(crate::core::config::project(id).as_ref())
}

pub fn main() -> &'static dyn Agent {
    agent_for(Some(crate::core::config::main_project()))
}

pub fn by_id(id: &str) -> Option<&'static dyn Agent> {
    SESSION_AGENTS.iter().find(|(k, _)| *k == id).map(|(_, a)| *a)
}

pub fn of_entry(entry: &Value) -> &'static dyn Agent {
    entry.get("agent").and_then(Value::as_str).and_then(by_id).unwrap_or_else(main)
}

pub fn recorded(conversation: &str) -> Option<Value> {
    let pick = |x: &Value| x.get("agent").and_then(Value::as_str).filter(|a| by_id(a).is_some()).map(|a| serde_json::json!({ "agent": a, "model": x.get("model").cloned().unwrap_or(Value::Null) }));
    let same = |x: &Value| x.get("conversation").and_then(Value::as_str) == Some(conversation);
    if conversation.is_empty() {
        return None;
    }
    if let Some(found) = crate::sessions::host::read_config().iter().find(|x| same(x)).and_then(pick) {
        return Some(found);
    }
    let routes = crate::sessions::registry::load_routes();
    routes.get("areas").and_then(Value::as_object).and_then(|a| a.values().find(|x| same(x))).and_then(pick)
}

pub fn of_conversation(conversation: &str) -> &'static dyn Agent {
    recorded(conversation).and_then(|r| r.get("agent").and_then(Value::as_str).and_then(by_id)).unwrap_or_else(main)
}

pub fn is_antigravity(conversation: &str) -> bool {
    of_conversation(conversation).id() == antigravity::ID
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_project_uses_claude_code_unless_it_says_otherwise() {
        crate::testkit::sandbox();
        assert_eq!(main().id(), "claude");
        let mut p = crate::core::config::main_project().clone();
        p.agent = "nope".into();
        assert_eq!(agent_for(Some(&p)).id(), "claude");
        p.agent = "antigravity".into();
        assert_eq!(agent_for(Some(&p)).id(), "claude");
    }

    #[test]
    fn a_conversation_is_gemini_only_when_its_host_entry_or_its_area_says_so() {
        let _g = crate::testkit::fresh();
        let host = "11111111-2222-4333-8444-000000000101";
        let area = "11111111-2222-4333-8444-000000000102";
        let plain = "11111111-2222-4333-8444-000000000103";
        std::fs::write(crate::core::data::DATA_DIR.join("host-sessions.json"), crate::core::json::stringify(&serde_json::json!([{ "conversation": host, "name": "G", "agent": "antigravity", "model": "gemini-4-carbon-medium" }, { "conversation": plain, "name": "C" }]))).unwrap();
        crate::sessions::registry::change_routes(|r| r["areas"]["gem"] = serde_json::json!({ "title": "Gem", "conversation": area, "agent": "antigravity", "model": "gemini-4-neon-medium" }));
        assert_eq!(of_conversation(host).id(), "antigravity");
        assert_eq!(recorded(host).unwrap()["model"], "gemini-4-carbon-medium");
        assert!(is_antigravity(area));
        assert_eq!(recorded(area).unwrap()["model"], "gemini-4-neon-medium");
        assert_eq!(of_conversation(plain).id(), "claude");
        assert_eq!(recorded(plain), None);
        assert!(!is_antigravity("nope"));
        assert_eq!(of_entry(&serde_json::json!({ "agent": "other" })).id(), "claude");
        let _ = std::fs::remove_file(crate::core::data::DATA_DIR.join("host-sessions.json"));
    }
}
