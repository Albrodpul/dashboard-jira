//! What happens in the projects left out of Telegram, as a short list with growing ids: whoever follows such a
//! project asks for what is new instead of reading the whole state or the terminals.

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde_json::{Value, json};

use crate::core::data::{DATA_DIR, load, now, read_json, write_json_pretty};
use crate::core::json::truthy;
use crate::features::telegram::{cut, muted_in, muted_projects};
use crate::features::telegram_buttons::Item;

const KEEP: usize = 200;
const KEEP_SEEN: usize = 1000;
const TEXT: usize = 3000;
/// A closing message says what it needs at the very end, so it is kept whole unless it is enormous.
const TURN_TEXT: usize = 30_000;
const TAIL: u64 = 512 * 1024;

static FILE: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("events.json"));
static LOCK: Mutex<()> = Mutex::new(());

pub struct Draft {
    key: String,
    at: Option<String>,
    body: Value,
}

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_string()
}

/// The closing message of the last finished turn: its id, when, and what it says.
pub fn last_turn(file: &Path) -> Option<(String, String, String)> {
    let (body, _) = crate::sessions::conversation::read_tail(file, TAIL)?;
    body.lines().rev().filter_map(crate::core::json::parse).find_map(|e| {
        if text(e.get("type")) != "assistant" || truthy(e.get("isSidechain")) || e["message"]["stop_reason"].as_str() != Some("end_turn") {
            return None;
        }
        let said: Vec<&str> = e["message"]["content"].as_array()?.iter().filter_map(|b| b.get("text").and_then(Value::as_str)).collect();
        (!said.is_empty()).then(|| (text(e.get("uuid")), text(e.get("timestamp")), said.join("\n")))
    })
}

/// The same for a Gemini session: it has finished when its last step is an answer that calls no tool.
pub fn last_gemini_turn(file: &Path, conversation: &str) -> Option<(String, String, String)> {
    let (body, _) = crate::sessions::conversation::read_tail(file, TAIL)?;
    let e = body.lines().rev().find_map(crate::core::json::parse)?;
    let said = text(e.get("content"));
    let closing = text(e.get("type")) == "PLANNER_RESPONSE" && text(e.get("status")) == "DONE" && !e["tool_calls"].as_array().is_some_and(|t| !t.is_empty()) && !said.trim().is_empty();
    closing.then(|| (format!("{conversation}:{}", e["step_index"]), text(e.get("created_at")), said))
}

/// It stopped only to wait for a subagent of its own that has not reported back yet.
pub fn waits_for_subagent(file: &Path) -> bool {
    static BORN: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r#""conversationId":\s*"([0-9a-f-]{36})""#).unwrap());
    let Some((body, _)) = crate::sessions::conversation::read_tail(file, TAIL) else { return false };
    let mut open: Vec<String> = Vec::new();
    for e in body.lines().filter_map(crate::core::json::parse) {
        let said = text(e.get("content"));
        match text(e.get("type")).as_str() {
            "GENERIC" if said.contains("Created the following subagent") => open.extend(BORN.captures_iter(&said).map(|c| c[1].to_string())),
            "SYSTEM_MESSAGE" => open.retain(|id| !said.contains(&format!("sender={id}"))),
            _ => {}
        }
    }
    !open.is_empty()
}

fn stopped(s: &Value) -> bool {
    let status = text(s.get("status"));
    status == "idle" || (status.is_empty() && text(s.get("activity")) == "idle")
}

fn of_items(items: &[Item]) -> Vec<Draft> {
    items
        .iter()
        .map(|i| {
            let kind = if i.kind == "permission" { "permission" } else { "question" };
            let mut body = json!({ "type": kind, "session": i.who, "conversation": i.conversation, "text": cut(if i.kind == "permission" { &i.label } else { &i.detail }, TEXT) });
            if i.kind == "permission" {
                body["detail"] = json!(cut(&i.detail, TEXT));
                body["permission"] = json!(i.permission);
            }
            if let Some(q) = i.questions.as_array() {
                body["questions"] = json!(q);
                body["text"] = json!(q.iter().map(|q| text(q.get("question"))).collect::<Vec<_>>().join("\n"));
            }
            let key = if i.kind == "notice" { format!("{}:{}", i.key, crate::features::telegram_buttons::short_of(&i.detail)) } else { i.key.clone() };
            Draft { key, at: None, body }
        })
        .collect()
}

fn of_tasks(tasks: &Value, project: &str) -> Vec<Draft> {
    tasks
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, t)| crate::core::projects::project_of(t) == project && truthy(t.get("notice")))
        .map(|(key, t)| {
            let n = &t["notice"];
            let at = text(n.get("at"));
            Draft { key: format!("task:{key}:{at}"), at: Some(at), body: json!({ "type": n["type"], "task": key, "title": t["title"], "area": t["area"], "text": n["text"] }) }
        })
        .collect()
}

/// The board opens every session asking it to answer just «ok»: nobody needs to hear that.
fn born(said: &str) -> bool {
    said.trim().trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case("ok")
}

fn of_sessions(live: &[Value], project: &str, turn: &dyn Fn(&str) -> Option<(String, String, String)>) -> Vec<Draft> {
    live.iter()
        .filter(|s| text(s.get("project")) == project && stopped(s))
        .filter_map(|s| {
            let conversation = text(s.get("conversation"));
            let (id, at, said) = turn(&conversation)?;
            if born(&said) {
                return None;
            }
            let helper = || crate::agents::antigravity::log_of(&conversation).is_some_and(|f| waits_for_subagent(&f));
            let working = (truthy(s.get("background")) && !truthy(s.get("onlyServers"))) || helper();
            Some(Draft { key: format!("turn:{id}"), at: Some(at), body: json!({ "type": "turn", "session": s["name"], "conversation": conversation, "text": cut(&said, TURN_TEXT), "background": working }) })
        })
        .collect()
}

/// Adds what was not there yet. Ids are times, so they keep growing even if the file is lost.
pub fn record(store: &mut Value, project: &str, drafts: Vec<Draft>, now_ms: i64) -> bool {
    let mut changed = false;
    if !truthy(store.get(project)) {
        store[project] = json!({ "from": crate::core::time::iso(now_ms), "last": 0, "events": [], "seen": [] });
        changed = true;
    }
    let p = &mut store[project];
    let from = text(p.get("from"));
    let mut seen: Vec<String> = p["seen"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    let before = seen.len();
    seen.retain(|k| !k.starts_with("stuck:") || drafts.iter().any(|d| &d.key == k));
    changed |= seen.len() != before;
    for d in drafts {
        if seen.contains(&d.key) || d.at.as_deref().is_some_and(|at| at < from.as_str()) {
            continue;
        }
        let id = now_ms.max(p["last"].as_i64().unwrap_or(0) + 1);
        let mut e = json!({ "id": id, "at": d.at.unwrap_or_else(now) });
        for (k, v) in d.body.as_object().into_iter().flatten() {
            e[k.as_str()] = v.clone();
        }
        p["last"] = json!(id);
        if let Some(list) = p["events"].as_array_mut() {
            list.push(e);
            let extra = list.len().saturating_sub(KEEP);
            list.drain(..extra);
        }
        seen.push(d.key);
        changed = true;
    }
    let extra = seen.len().saturating_sub(KEEP_SEEN);
    p["seen"] = json!(seen[extra..]);
    changed
}

fn items_of(project: &str) -> Vec<Item> {
    crate::features::telegram_buttons::current_items().into_iter().filter(|i| crate::features::telegram::project_of(&i.conversation).as_deref() == Some(project)).collect()
}

pub fn tick() {
    if !crate::cluster::role::primary_now() {
        return;
    }
    let d = load();
    let projects = muted_projects(&d);
    if projects.is_empty() {
        return;
    }
    let live = crate::sessions::registry::live_sessions().unwrap_or_default();
    let turn = |c: &str| match crate::agents::index::is_antigravity(c) {
        true => crate::agents::antigravity::log_of(c).and_then(|f| last_gemini_turn(&f, c)),
        false => crate::sessions::registry::transcript_of(c).and_then(|f| last_turn(&f)),
    };
    let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut store = read_json(&FILE, json!({}));
    let mut changed = false;
    for p in &projects {
        let mut drafts = of_items(&items_of(p));
        drafts.extend(of_tasks(d.get("tasks").unwrap_or(&Value::Null), p));
        drafts.extend(of_sessions(&live, p, &turn));
        changed |= record(&mut store, p, drafts, crate::core::time::now_ms());
    }
    if changed {
        let _ = write_json_pretty(&FILE, &store, 0);
    }
}

pub fn since(project: &str, since: i64) -> Option<Value> {
    if !muted_in(&load(), project) {
        return None;
    }
    let store = {
        let _g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        read_json(&FILE, json!({}))
    };
    let p = store.get(project).cloned().unwrap_or(Value::Null);
    let events: Vec<Value> = p["events"].as_array().into_iter().flatten().filter(|e| e["id"].as_i64().unwrap_or(0) > since).cloned().collect();
    let pending: Vec<Value> = of_items(&items_of(project)).into_iter().map(|d| d.body).collect();
    Some(json!({ "project": project, "last": p["last"].as_i64().unwrap_or(0), "events": events, "pending": pending }))
}

static READERS: LazyLock<Mutex<std::collections::BTreeMap<String, Value>>> = LazyLock::new(|| Mutex::new(Default::default()));

/// Who reads from another machine, what and up to where: the only way to tell a list nobody reads from one nobody acts on.
pub fn note_read(who: &str, path: &str, since: Option<&str>, agent: &str) {
    let mut all = READERS.lock().unwrap_or_else(|p| p.into_inner());
    let key = format!("{who} {path}");
    if all.len() >= 100 && !all.contains_key(&key) {
        return;
    }
    let e = all.entry(key).or_insert_with(|| json!({ "who": who, "path": path, "first": now(), "reads": 0 }));
    e["reads"] = json!(e["reads"].as_i64().unwrap_or(0) + 1);
    e["last"] = json!(now());
    e["since"] = json!(since.map(|s| cut(s, 30)));
    e["agent"] = json!(cut(agent, 80));
}

pub fn readers() -> Value {
    Value::Array(READERS.lock().unwrap_or_else(|p| p.into_inner()).values().cloned().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_798_800_000_000;

    fn at(ms: i64) -> String {
        crate::core::time::iso(T0 + ms)
    }

    #[test]
    fn each_thing_is_told_once_with_growing_ids_and_nothing_from_before() {
        let _g = crate::testkit::fresh();
        let mut store = json!({});
        let tasks = |notice_at: String, kind: &str| json!({ "B-1": { "key": "B-1", "title": "Una", "project": "blog", "area": "b", "notice": { "type": kind, "text": "listo", "at": notice_at } }, "W-1": { "key": "W-1", "notice": { "type": "done", "text": "x", "at": at(5000) } } });
        assert!(record(&mut store, "blog", of_tasks(&tasks(at(-1000), "done"), "blog"), T0));
        assert_eq!(store["blog"]["events"], json!([]));
        assert!(record(&mut store, "blog", of_tasks(&tasks(at(1000), "question"), "blog"), T0 + 2000));
        assert!(!record(&mut store, "blog", of_tasks(&tasks(at(1000), "question"), "blog"), T0 + 3000));
        let perm = Item { key: "perm:1".into(), kind: "permission", conversation: "c".into(), who: "S".into(), label: "git push".into(), permission: Some("1".into()), ..Item::default() };
        let ask = Item { key: "ask:t".into(), kind: "question", conversation: "c".into(), who: "S".into(), questions: json!([{ "question": "¿A o B?", "options": [{ "label": "A" }] }]), ..Item::default() };
        record(&mut store, "blog", of_items(&[perm, ask]), T0 + 2000);
        let e = store["blog"]["events"].as_array().unwrap().clone();
        assert_eq!(e.iter().map(|x| x["type"].as_str().unwrap()).collect::<Vec<_>>(), ["question", "permission", "question"]);
        assert!(e.windows(2).all(|w| w[0]["id"].as_i64() < w[1]["id"].as_i64()));
        assert_eq!((e[0]["task"].clone(), e[2]["text"].clone()), (json!("B-1"), json!("¿A o B?")));
        assert_eq!(store["blog"]["last"], e[2]["id"]);
    }

    #[test]
    fn a_dialog_that_comes_back_is_told_again_and_old_events_are_dropped() {
        let _g = crate::testkit::fresh();
        let mut store = json!({});
        let stuck = || of_items(&[Item { key: "stuck:c".into(), kind: "notice", conversation: "c".into(), who: "S".into(), detail: "¿Seguir?".into(), ..Item::default() }]);
        for i in 0..KEEP as i64 + 10 {
            record(&mut store, "blog", stuck(), T0 + i * 10);
            record(&mut store, "blog", stuck(), T0 + i * 10 + 1);
            record(&mut store, "blog", vec![], T0 + i * 10 + 2);
        }
        let e = store["blog"]["events"].as_array().unwrap();
        assert_eq!((e.len(), e[0]["id"].as_i64()), (KEEP, Some(T0 + 100)));
    }

    #[test]
    fn a_turn_is_told_when_the_session_stops_with_what_it_said_last() {
        let sb = crate::testkit::sandbox();
        let _g = crate::testkit::fresh();
        let f = sb.root.join("turn.jsonl");
        let line = |id: &str, stop: &str, kind: &str, side: bool| json!({ "type": "assistant", "uuid": id, "timestamp": at(10), "isSidechain": side, "message": { "stop_reason": stop, "content": [{ "type": kind, kind: format!("dice {id}") }] } }).to_string();
        std::fs::write(&f, [line("a", "end_turn", "text", false), line("b", "end_turn", "thinking", false), line("c", "tool_use", "text", false), line("d", "end_turn", "text", true), "roto".into()].join("\n")).unwrap();
        assert_eq!(last_turn(&f), Some(("a".into(), at(10), "dice a".into())));
        std::fs::remove_file(&f).unwrap();
        let live = |status: &str| vec![json!({ "name": "S", "conversation": "c", "project": "blog", "status": status, "background": true }), json!({ "name": "W", "conversation": "w", "project": "web", "status": "idle" })];
        let turn = |_: &str| Some(("a".to_string(), at(10), "Necesito la foto".to_string()));
        assert!(of_sessions(&live("busy"), "blog", &turn).is_empty());
        for said in ["ok", "Ok.", "«ok»"] {
            assert!(of_sessions(&live("idle"), "blog", &|_: &str| Some(("o".to_string(), at(10), said.to_string()))).is_empty(), "{said}");
        }
        let long = |_: &str| Some(("z".to_string(), at(10), format!("{}Necesito la foto", "a ".repeat(6000))));
        assert!(of_sessions(&live("idle"), "blog", &long)[0].body["text"].as_str().unwrap().ends_with("Necesito la foto"));
        let mut store = json!({});
        record(&mut store, "blog", vec![], T0);
        record(&mut store, "blog", of_sessions(&live("idle"), "blog", &turn), T0 + 20);
        record(&mut store, "blog", of_sessions(&live("idle"), "blog", &turn), T0 + 40);
        let e = store["blog"]["events"].as_array().unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!((e[0]["type"].clone(), e[0]["text"].clone(), e[0]["background"].clone()), (json!("turn"), json!("Necesito la foto"), json!(true)));
    }

    #[test]
    fn a_gemini_session_has_finished_when_its_last_step_answers_without_calling_a_tool() {
        let sb = crate::testkit::sandbox();
        let _g = crate::testkit::fresh();
        let f = sb.root.join("gemini.jsonl");
        let answer = json!({ "step_index": 4, "type": "PLANNER_RESPONSE", "status": "DONE", "created_at": at(10), "content": "Hecho" });
        let call = json!({ "step_index": 5, "type": "PLANNER_RESPONSE", "status": "DONE", "created_at": at(20), "content": "Miro", "tool_calls": [{ "name": "run_command" }] });
        std::fs::write(&f, format!("{answer}\n")).unwrap();
        assert_eq!(last_gemini_turn(&f, "g"), Some(("g:4".into(), at(10), "Hecho".into())));
        std::fs::write(&f, format!("{answer}\n{call}\n")).unwrap();
        assert_eq!(last_gemini_turn(&f, "g"), None);
        let id = "23c716e5-db7c-42ed-a8e5-80e4cab9800f";
        let born = json!({ "type": "GENERIC", "content": format!("Created the following subagent:\n{{\n  \"conversationId\": \"{id}\"}}") });
        std::fs::write(&f, format!("{born}\n{answer}\n")).unwrap();
        assert!(waits_for_subagent(&f));
        std::fs::write(&f, format!("{born}\n{}\n{answer}\n", json!({ "type": "SYSTEM_MESSAGE", "content": format!("[Message] sender={id} priority=HIGH") }))).unwrap();
        assert!(!waits_for_subagent(&f));
        std::fs::remove_file(&f).unwrap();
        assert!(stopped(&json!({ "status": null, "activity": "idle" })) && !stopped(&json!({ "status": null, "activity": "busy" })) && !stopped(&json!({ "status": "busy", "activity": "idle" })));
    }

    #[test]
    fn a_reader_is_remembered_with_how_far_it_got() {
        note_read("100.1.1.1", "/api/events", Some("5"), "x");
        note_read("100.1.1.1", "/api/events", Some("9"), "x");
        let all = readers();
        let r = all.as_array().unwrap().iter().find(|r| r["who"] == "100.1.1.1").unwrap();
        assert_eq!((r["reads"].clone(), r["since"].clone()), (json!(2), json!("9")));
    }

    #[test]
    fn only_projects_left_out_of_telegram_are_served() {
        let _g = crate::testkit::fresh();
        assert_eq!(since("blog", 0), None);
        crate::features::telegram::set_muted("blog", true);
        assert_eq!(since("blog", 0), Some(json!({ "project": "blog", "last": 0, "events": [], "pending": [] })));
    }
}
