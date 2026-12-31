//! What a task has to show before `done` closes it. Off unless `closing` is in board.config.json.
use crate::core::config;
use crate::core::json::truthy;
use crate::core::time::parse;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const MIN_TEXT: usize = 15;
const MAX_TEXT: usize = 400;
const MAX_PLACES: usize = 60;

pub struct Chat {
    pub prefixes: Vec<String>,
    pub agent: String,
    pub variants: usize,
    pub runs: i64,
    pub languages: Vec<String>,
    /// One rare, minor failure is tolerated for every this many runs of both reports; 0 tolerates none.
    pub runs_per_minor: i64,
}

pub struct Rules {
    pub guide: String,
    pub agent: String,
    pub min_places: usize,
    pub chat: Option<Chat>,
    pub deep: Option<Deep>,
    pub at_once: usize,
}

/// Areas whose tasks always get the full recheck; anywhere else it is short unless the reviewer sent the task back.
pub struct Deep {
    pub areas: Vec<String>,
    pub short_places: usize,
}

fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").trim().to_string()
}

fn cut(s: &str) -> String {
    s.chars().take(MAX_TEXT).collect()
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default()
}

fn rules_from(c: &Value) -> Rules {
    let number = |v: Option<&Value>, fallback: i64| v.and_then(Value::as_i64).unwrap_or(fallback).max(0);
    Rules {
        guide: text(c.get("guide")),
        agent: text(c.get("agent")),
        min_places: number(c.get("minPlaces"), 3) as usize,
        chat: c.get("chat").filter(|x| x.is_object()).map(|x| Chat {
            prefixes: strings(x.get("prefixes")),
            agent: text(x.get("agent")),
            variants: number(x.get("variants"), 20) as usize,
            runs: number(x.get("runs"), 3),
            languages: strings(x.get("languages")),
            runs_per_minor: number(x.get("runsPerMinor"), 0),
        }),
        deep: c.get("deepAreas").filter(|x| x.is_array()).map(|x| Deep { areas: strings(Some(x)), short_places: number(c.get("shortPlaces"), 1) as usize }),
        at_once: number(c.get("atOnce"), 0) as usize,
    }
}

pub fn rules() -> Option<Rules> {
    config::common("closing").filter(|c| c.is_object()).map(rules_from)
}

/// The rules that apply to this task: only the main project's tickets, which are the ones the reviewer looks at.
pub fn rules_for(t: &Value) -> Option<Rules> {
    if crate::features::manual_tasks::is_manual(t) || crate::core::projects::project_of(t) != config::main_project().id {
        return None;
    }
    rules()
}

fn is_chat(r: &Rules, key: &str) -> bool {
    r.chat.as_ref().is_some_and(|c| c.prefixes.iter().any(|p| key.split('-').next() == Some(p.as_str())))
}

pub fn is_deep(r: &Rules, t: &Value) -> bool {
    let Some(deep) = &r.deep else { return true };
    let kind = text(t.get("kind"));
    is_chat(r, &text(t.get("key"))) || kind == "returned" || kind == "comment" || returns(t) > 0 || deep.areas.contains(&text(t.get("area")))
}

/// How thorough each task of a delivery has to be, for the message that carries it.
pub fn depth_line(tasks: &[Value]) -> String {
    let ruled: Vec<(String, bool)> = tasks.iter().filter_map(|t| rules_for(t).filter(|r| r.deep.is_some()).map(|r| (text(t.get("key")), is_deep(&r, t)))).collect();
    let keys = |deep: bool| ruled.iter().filter(|(_, d)| *d == deep).map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ");
    [(keys(true), "Repaso a fondo"), (keys(false), "Repaso corto")].iter().filter(|(k, _)| !k.is_empty()).map(|(k, l)| format!("{l}: {k}.")).collect::<Vec<_>>().join(" ")
}

const SEAT_MS: i64 = 12 * 3600_000;

/// Marks a session as rechecking. Over the limit it waits its turn, but it still counts as work in progress.
pub fn take_seat(list: &mut serde_json::Map<String, Value>, id: &str, what: &str, at: &str, limit: usize) -> bool {
    let now = parse(at).unwrap_or(0);
    let seated = list.get(id).is_some_and(|w| !truthy(w.get("waiting")));
    let free = limit == 0 || seated || taken(list, now) < limit;
    let since = list.get(id).and_then(|w| w.get("at")).cloned().unwrap_or_else(|| Value::from(at));
    let mut entry = json!({ "what": what, "at": since });
    if !free {
        entry["waiting"] = Value::from(true);
    }
    list.insert(id.to_string(), entry);
    free
}

fn taken(list: &serde_json::Map<String, Value>, now: i64) -> usize {
    list.values().filter(|w| !truthy(w.get("waiting")) && fresh(w.get("at"), now - SEAT_MS)).count()
}

/// Gives the free places to whoever has waited longest, and says to whom.
pub fn next_seats(list: &mut serde_json::Map<String, Value>, at: &str, limit: usize) -> Vec<String> {
    let now = parse(at).unwrap_or(0);
    let mut out = Vec::new();
    while limit == 0 || taken(list, now) < limit {
        let Some(id) = list.iter().filter(|(_, w)| truthy(w.get("waiting"))).min_by_key(|(_, w)| text(w.get("at"))).map(|(id, _)| id.clone()) else { break };
        list.insert(id.clone(), json!({ "what": list[&id]["what"].clone(), "at": at }));
        out.push(id);
    }
    out
}

/// When the current round began: whatever was checked before that belongs to an earlier delivery.
pub fn since(t: &Value) -> i64 {
    ["sentAt", "returnedAt", "commentedAt"].iter().filter_map(|k| t.get(*k).and_then(Value::as_str)).filter_map(parse).max().unwrap_or(0)
}

fn fresh(at: Option<&Value>, since: i64) -> bool {
    at.and_then(Value::as_str).and_then(parse).is_some_and(|ms| ms >= since)
}

pub fn returns(t: &Value) -> i64 {
    t.get("returns").and_then(Value::as_i64).unwrap_or(0)
}

pub fn needs_common_cause(t: &Value) -> bool {
    t.get("kind").and_then(Value::as_str) == Some("returned") && returns(t) >= 2
}

pub fn common_cause_line(t: &Value) -> String {
    if !needs_common_cause(t) || rules_for(t).is_none() {
        return String::new();
    }
    let key = text(t.get("key"));
    format!(" Es la {}.ª vez que vuelve: antes de tocar código, busca la causa común a todas sus devoluciones, arregla esa sin añadir otra excepción y apúntala con «board.js common-cause {key} \"<causa común, y qué casos parecidos cubre>\"».", returns(t))
}

fn projects_dirs() -> Vec<PathBuf> {
    let own = crate::cluster::transcripts::project_dir();
    let Some(base) = own.parent() else { return Vec::new() };
    std::fs::read_dir(base).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

fn names_key(line: &str, key: &Regex, since: i64) -> bool {
    if !line.contains("\"type\":\"user\"") || !key.is_match(line) {
        return false;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else { return false };
    if !fresh(v.get("timestamp"), since) {
        return false;
    }
    match v.get("message").and_then(|m| m.get("content")) {
        Some(Value::String(s)) => key.is_match(s),
        Some(Value::Array(a)) => a.iter().any(|b| b.get("type").and_then(Value::as_str) == Some("text") && key.is_match(b.get("text").and_then(Value::as_str).unwrap_or(""))),
        _ => false,
    }
}

fn agent_ran_in(dirs: &[PathBuf], agent: &str, key: &str, since: i64) -> bool {
    let Ok(key) = Regex::new(&format!(r"\b{}\b", regex::escape(key))) else { return false };
    let recent = |f: &Path| {
        std::fs::metadata(f).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|d| d.as_millis() as i64 >= since)
    };
    for conversation in dirs.iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()) {
        for f in std::fs::read_dir(conversation.path().join("subagents")).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            let Some(stem) = name.strip_suffix(".meta.json") else { continue };
            let transcript = f.path().with_file_name(format!("{stem}.jsonl"));
            if !recent(&transcript) {
                continue;
            }
            let meta: Value = std::fs::read_to_string(f.path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            if meta.get("agentType").and_then(Value::as_str) != Some(agent) {
                continue;
            }
            if std::fs::read_to_string(&transcript).unwrap_or_default().lines().any(|l| names_key(l, &key, since)) {
                return true;
            }
        }
    }
    false
}

pub fn agent_ran(agent: &str, key: &str, since: i64) -> bool {
    agent_ran_in(&projects_dirs(), agent, key, since)
}

fn has_subagents(t: &Value) -> bool {
    let area = text(t.get("area"));
    let routes = crate::sessions::registry::load_routes();
    let conversation = text(routes.get("areas").and_then(|a| a.get(area.as_str())).and_then(|a| a.get("conversation")));
    conversation.is_empty() || !crate::agents::index::is_antigravity(&conversation)
}

fn read_report(input: &Value, field: &str, base: &Path) -> Result<Value, String> {
    let path = text(input.get(field));
    if path.is_empty() {
        return Err(format!("falta «{field}»: la ruta del informe que escribe la batería"));
    }
    let file = if Path::new(&path).is_absolute() { PathBuf::from(&path) } else { base.join(&path) };
    let content = std::fs::read_to_string(&file).map_err(|_| format!("«{field}»: no se puede leer {}", file.display()))?;
    serde_json::from_str(&content).map_err(|_| format!("«{field}»: {} no es el JSON que escribe la batería", file.display()))
}

fn scored(report: &Value) -> Vec<&Value> {
    report.get("cases").and_then(Value::as_array).map(|a| a.iter().filter(|c| !truthy(c.get("skipped"))).collect()).unwrap_or_default()
}

fn passed_all(c: &Value) -> bool {
    let n = |k: &str| c.get(k).and_then(Value::as_i64).unwrap_or(0);
    n("runs") > 0 && n("passed") >= n("runs")
}

fn total_runs(report: &Value) -> i64 {
    scored(report).iter().map(|c| c.get("runs").and_then(Value::as_i64).unwrap_or(0)).sum()
}

/// Answers the judge first rejected and accepted on a second reading: they pass, but a person has to read them.
fn doubtful(report: &Value) -> usize {
    scored(report).iter().filter_map(|c| c.get("doubtful").and_then(Value::as_array)).map(Vec::len).sum()
}

fn failed_once(c: &Value) -> bool {
    let n = |k: &str| c.get(k).and_then(Value::as_i64).unwrap_or(0);
    n("runs") >= 3 && n("passed") == n("runs") - 1
}

fn check_variants(report: &Value, input: &Value, key: &str, chat: &Chat, since: i64, runs: i64) -> Result<Value, Vec<String>> {
    let mut wrong = Vec::new();
    if text(report.get("kind")) != "donatella-variants" || text(report.get("task")) != key {
        wrong.push(format!("«variants»: ese informe no es el de las variantes de {key}"));
    }
    if !fresh(report.get("startedAt"), since) {
        wrong.push("«variants»: el informe es anterior a este envío; vuelve a pasarlas con el código de ahora".into());
    }
    let cases = scored(report);
    let phrases: BTreeSet<String> = cases.iter().map(|c| text(c.get("message")).to_lowercase()).filter(|m| !m.is_empty()).collect();
    if phrases.len() < chat.variants {
        wrong.push(format!("«variants»: hay {} frases distintas y hacen falta {}", phrases.len(), chat.variants));
    }
    let langs: BTreeSet<String> = cases.iter().map(|c| text(c.get("lang"))).collect();
    let missing: Vec<&str> = chat.languages.iter().filter(|l| !langs.contains(*l)).map(String::as_str).collect();
    if !missing.is_empty() {
        wrong.push(format!("«variants»: falta probar en {}", missing.join(", ")));
    }
    if cases.iter().any(|c| c.get("runs").and_then(Value::as_i64).unwrap_or(0) < chat.runs) {
        wrong.push(format!("«variants»: cada frase se prueba al menos {} veces", chat.runs));
    }
    let mut minor = serde_json::Map::new();
    let mut failed: Vec<String> = Vec::new();
    for c in cases.iter().filter(|c| !passed_all(c)) {
        let id = text(c.get("id"));
        let why = text(input.get("minorFailures").and_then(|m| m.get(id.as_str())));
        if failed_once(c) && why.chars().count() >= MIN_TEXT { minor.insert(id, Value::from(cut(&why))); } else { failed.push(id); }
    }
    let allowed = if chat.runs_per_minor > 0 { runs / chat.runs_per_minor } else { 0 };
    if minor.len() as i64 > allowed {
        wrong.push(format!("«minorFailures»: con {runs} pruebas se admiten {allowed} fallos raros y leves, y hay {}", minor.len()));
    }
    if !failed.is_empty() {
        wrong.push(format!("«variants»: no pasan siempre {}", failed.join(", ")));
    }
    if wrong.is_empty() { Ok(json!({ "phrases": phrases.len(), "languages": langs.len(), "runs": report.get("runs").cloned().unwrap_or(Value::Null), "minor": minor, "doubtful": doubtful(report) })) } else { Err(wrong) }
}

fn check_returns(report: &Value, input: &Value, key: &str, since: i64) -> Result<Value, Vec<String>> {
    let mut wrong = Vec::new();
    if text(report.get("kind")) != "donatella-returns" {
        wrong.push("«returns»: ese informe no es el de las frases de devoluciones".into());
    }
    if !fresh(report.get("startedAt"), since) {
        wrong.push("«returns»: el informe es anterior a este envío; vuelve a pasarlo con el código de ahora".into());
    }
    let cases = scored(report);
    if cases.is_empty() {
        wrong.push("«returns»: el informe no trae ningún caso".into());
    }
    let own = format!("{}-", key.to_lowercase());
    let mut known = serde_json::Map::new();
    for c in cases.iter().filter(|c| !passed_all(c)) {
        let id = text(c.get("id"));
        let why = text(input.get("knownFailures").and_then(|k| k.get(id.as_str())));
        if id.to_lowercase().starts_with(&own) {
            wrong.push(format!("«returns»: falla {id}, que es de esta misma tarea"));
        } else if why.chars().count() < MIN_TEXT {
            wrong.push(format!("«returns»: falla {id}; arréglalo o, si no lo ha roto esta tarea, di por qué falla en «knownFailures»"));
        } else {
            known.insert(id, Value::from(cut(&why)));
        }
    }
    if wrong.is_empty() { Ok(json!({ "cases": cases.len(), "known": known, "doubtful": doubtful(report) })) } else { Err(wrong) }
}

fn check_places(input: &Value, min: usize) -> Result<Vec<Value>, Vec<String>> {
    let mut wrong = Vec::new();
    let mut out: Vec<Value> = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, p) in input.get("places").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let (place, case, how, result) = (text(p.get("where")), text(p.get("case")), text(p.get("how")), text(p.get("result")));
        if place.is_empty() || case.is_empty() || how.is_empty() {
            wrong.push(format!("«places» {}: faltan «where» (sitio), «case» (tipo o estado) o «how» (cómo se comprobó)", i + 1));
        } else if result != "ok" {
            wrong.push(format!("«places» {} ({place} · {case}): solo se cierra con «result»: \"ok\"", i + 1));
        } else if seen.insert(format!("{place}|{case}").to_lowercase()) {
            out.push(json!({ "where": cut(&place), "case": cut(&case), "how": cut(&how) }));
        }
    }
    if wrong.is_empty() && out.len() < min {
        wrong.push(format!("«places»: hay {} sitios o estados distintos y hacen falta al menos {min}: el del ticket y los que se le parecen", out.len()));
    }
    out.truncate(MAX_PLACES);
    if wrong.is_empty() { Ok(out) } else { Err(wrong) }
}

pub fn evaluate(input: &Value, t: &Value, rules: &Rules, base: &Path, ran: &dyn Fn(&str) -> bool) -> Result<Value, Vec<String>> {
    let key = text(t.get("key"));
    let since = since(t);
    let no_code = text(input.get("noCode"));
    if !no_code.is_empty() {
        return if no_code.chars().count() >= MIN_TEXT { Ok(json!({ "noCode": cut(&no_code) })) } else { Err(vec!["«noCode»: explica en una frase por qué esta tarea no cambia código".into()]) };
    }
    let mut wrong = Vec::new();
    let deep = is_deep(rules, t);
    let mut out = if deep { json!({}) } else { json!({ "short": true }) };
    match check_places(input, if deep { rules.min_places } else { rules.deep.as_ref().map_or(rules.min_places, |d| d.short_places) }) {
        Ok(places) => out["places"] = Value::from(places),
        Err(e) => wrong.extend(e),
    }
    for (field, what) in [("searched", "cómo buscaste los demás sitios (qué texto o componente, en qué carpetas)"), ("reopened", "qué pasó al volver a abrir lo guardado, o «no aplica: por qué»"), ("after", "qué pasos posteriores probaste, o «no aplica: por qué»")] {
        let value = text(input.get(field));
        if !deep && field != "searched" && value.is_empty() {
            continue;
        }
        if value.chars().count() < MIN_TEXT {
            wrong.push(format!("falta «{field}»: {what}"));
        } else {
            out[field] = Value::from(cut(&value));
        }
    }
    if !rules.agent.is_empty() && has_subagents(t) && !ran(&rules.agent) {
        wrong.push(format!("no consta que el agente «{}» haya mirado {key} desde que llegó este envío (su encargo tiene que nombrar la clave)", rules.agent));
    }
    if let Some(chat) = rules.chat.as_ref().filter(|_| is_chat(rules, &key)) {
        let skip = text(input.get("noChat"));
        if skip.chars().count() >= MIN_TEXT {
            out["noChat"] = Value::from(cut(&skip));
        } else {
            if !chat.agent.is_empty() && has_subagents(t) && !ran(&chat.agent) {
                wrong.push(format!("no consta que el agente «{}», distinto del que la programó, haya inventado las variantes de {key}", chat.agent));
            }
            let returns = read_report(input, "returns", base);
            match read_report(input, "variants", base) {
                Ok(r) => match check_variants(&r, input, &key, chat, since, total_runs(&r) + returns.as_ref().map_or(0, total_runs)) {
                    Ok(v) => out["variants"] = v,
                    Err(e) => wrong.extend(e),
                },
                Err(e) => wrong.push(e),
            }
            match returns {
                Ok(r) => match check_returns(&r, input, &key, since) {
                    Ok(v) => out["returns"] = v,
                    Err(e) => wrong.extend(e),
                },
                Err(e) => wrong.push(e),
            }
        }
    }
    if wrong.is_empty() { Ok(out) } else { Err(wrong) }
}

/// Why `done` cannot close this task yet, as sentences for the session.
pub fn refusal(t: &Value) -> Vec<String> {
    let Some(rules) = rules_for(t) else { return Vec::new() };
    let key = text(t.get("key"));
    let since = since(t);
    let guide = if rules.guide.is_empty() { String::new() } else { format!(" Cómo se hace: {}.", rules.guide) };
    let mut out = Vec::new();
    if needs_common_cause(t) && !fresh(t.get("commonCause").and_then(|c| c.get("at")), since) {
        out.push(format!("{key}: no se da por hecha porque ha vuelto {} veces y no tiene apuntada la causa común. Apúntala con «board.js common-cause {key} \"<causa común, y qué casos parecidos cubre el arreglo>\"».{guide}", returns(t)));
    }
    if !fresh(t.get("closing").and_then(|c| c.get("at")), since) {
        out.push(format!("{key}: no se da por hecha porque faltan las comprobaciones de cierre. Escríbelas en un JSON y pásalo con «board.js check {key} <fichero>».{guide}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat_rules() -> Rules {
        rules_from(&json!({ "guide": "docs/closing.md", "agent": "reviewer", "minPlaces": 2, "chat": { "prefixes": ["CHAT"], "agent": "asker", "variants": 2, "runs": 3, "languages": ["es", "en"] } }))
    }

    fn task(key: &str) -> Value {
        json!({ "key": key, "kind": "new", "sentAt": "2026-12-30T10:00:00.000Z" })
    }

    fn places() -> Value {
        json!({
            "places": [
                { "where": "Checkout", "case": "card", "how": "browser", "result": "ok" },
                { "where": "Checkout", "case": "transfer", "how": "browser", "result": "ok" }
            ],
            "searched": "grep of the text key in components",
            "reopened": "saved, reloaded and still there",
            "after": "paid and saw the closing screen"
        })
    }

    fn report(kind: &str, cases: Value) -> Value {
        json!({ "kind": kind, "task": "CHAT-1", "startedAt": "2026-12-30T11:00:00.000Z", "runs": 3, "cases": cases })
    }

    fn phrase(id: &str, lang: &str, passed: i64) -> Value {
        json!({ "id": id, "lang": lang, "message": format!("phrase {id}"), "passed": passed, "runs": 3, "skipped": false })
    }

    #[test]
    fn a_task_closes_with_its_places_and_a_reviewer_that_really_ran() {
        let _g = crate::testkit::fresh();
        let base = Path::new("/");
        assert!(evaluate(&places(), &task("WEB-1"), &chat_rules(), base, &|a| a == "reviewer").is_ok());
        let wrong = evaluate(&places(), &task("WEB-1"), &chat_rules(), base, &|_| false).unwrap_err();
        assert!(wrong[0].contains("«reviewer»"), "{wrong:?}");
    }

    #[test]
    fn a_short_recheck_asks_for_less_but_never_where_it_matters() {
        let _g = crate::testkit::fresh();
        let mut config = json!({ "agent": "reviewer", "minPlaces": 3, "deepAreas": ["payments"], "shortPlaces": 1, "chat": { "prefixes": ["CHAT"] } });
        let rules = rules_from(&config);
        let with = |key: &str, more: Value| {
            let mut t = task(key);
            for (k, v) in more.as_object().unwrap() {
                t[k] = v.clone();
            }
            t
        };
        assert!(!is_deep(&rules, &with("WEB-1", json!({ "area": "tours" }))));
        for t in [with("WEB-1", json!({ "area": "payments" })), with("CHAT-1", json!({})), with("WEB-1", json!({ "kind": "returned" })), with("WEB-1", json!({ "kind": "comment" })), with("WEB-1", json!({ "returns": 1 }))] {
            assert!(is_deep(&rules, &t), "{t}");
        }
        let input = json!({ "places": [{ "where": "Tour page", "case": "no dates", "how": "browser", "result": "ok" }], "searched": "grep of the text key in components" });
        assert_eq!(evaluate(&input, &task("WEB-1"), &rules, Path::new("/"), &|_| true).unwrap()["short"], true);
        assert!(evaluate(&input, &task("WEB-1"), &rules, Path::new("/"), &|_| false).is_err());
        assert_eq!(evaluate(&input, &with("WEB-1", json!({ "area": "payments" })), &rules, Path::new("/"), &|_| true).unwrap_err().len(), 3);
        config.as_object_mut().unwrap().remove("deepAreas");
        assert!(is_deep(&rules_from(&config), &task("WEB-1")));
    }

    #[test]
    fn only_a_few_sessions_recheck_at_once_and_the_rest_go_in_order() {
        let mut list = serde_json::Map::new();
        let at = |h: u32| format!("2026-12-30T{h:02}:00:00.000Z");
        assert!(take_seat(&mut list, "a", "x", &at(1), 2) && take_seat(&mut list, "b", "x", &at(2), 2));
        assert!(!take_seat(&mut list, "c", "x", &at(3), 2) && !take_seat(&mut list, "d", "x", &at(4), 2));
        assert!(take_seat(&mut list, "a", "more", &at(5), 2));
        assert!(!take_seat(&mut list, "c", "more", &at(5), 2));
        assert!(next_seats(&mut list, &at(5), 2).is_empty());
        list.shift_remove("b");
        assert_eq!(next_seats(&mut list, &at(6), 2), ["c"]);
        assert_eq!(next_seats(&mut list, &at(14), 2), ["d"]);
    }

    #[test]
    fn one_place_or_a_wrong_result_or_an_empty_answer_is_not_enough() {
        let _g = crate::testkit::fresh();
        let check = |edit: &dyn Fn(&mut Value)| {
            let mut input = places();
            edit(&mut input);
            evaluate(&input, &task("WEB-1"), &chat_rules(), Path::new("/"), &|_| true)
        };
        assert!(check(&|i| i["places"][1]["case"] = json!("card")).unwrap_err()[0].contains("hay 1 sitios"));
        assert!(check(&|i| i["places"][1]["result"] = json!("pending")).unwrap_err()[0].contains("«result»"));
        assert!(check(&|i| i["reopened"] = json!("sí")).unwrap_err()[0].contains("«reopened»"));
        assert!(check(&|i| *i = json!({ "noCode": "only a text of the guide changes" })).is_ok());
        assert!(check(&|i| *i = json!({ "noCode": "no" })).is_err());
    }

    #[test]
    fn a_chat_task_also_needs_both_reports_all_green() {
        let _g = crate::testkit::fresh();
        let dir = crate::testkit::sandbox().dir.join("closing");
        std::fs::create_dir_all(&dir).unwrap();
        let run = |variants: Value, returns: Value, known: Value| {
            std::fs::write(dir.join("v.json"), report("donatella-variants", variants).to_string()).unwrap();
            std::fs::write(dir.join("r.json"), report("donatella-returns", returns).to_string()).unwrap();
            let mut input = places();
            input["variants"] = json!("v.json");
            input["returns"] = json!("r.json");
            input["knownFailures"] = known;
            evaluate(&input, &task("CHAT-1"), &chat_rules(), &dir, &|_| true)
        };
        let good = json!([phrase("a", "es", 3), phrase("b", "en", 3)]);
        assert_eq!(run(good.clone(), json!([phrase("chat-9-x", "es", 3)]), json!({})).unwrap()["variants"]["phrases"], 2);
        let short = run(json!([phrase("a", "es", 2)]), json!([phrase("chat-9-x", "es", 3)]), json!({})).unwrap_err().join("\n");
        assert!(short.contains("hay 1 frases") && short.contains("falta probar en en") && short.contains("no pasan siempre a"), "{short}");
        let red = json!([phrase("chat-9-x", "es", 1)]);
        assert!(run(good.clone(), red.clone(), json!({})).is_err());
        assert!(run(good.clone(), red, json!({ "chat-9-x": "another session is changing that tool today" })).is_ok());
        assert!(run(good, json!([phrase("chat-1-x", "es", 1)]), json!({ "chat-1-x": "another session is changing that tool today" })).is_err());
        assert!(evaluate(&places(), &task("CHAT-1"), &chat_rules(), &dir, &|_| true).is_err());
        let mut look = places();
        look["noChat"] = json!("only the colour of a button changes");
        assert!(evaluate(&look, &task("CHAT-1"), &chat_rules(), &dir, &|a| a == "reviewer").is_ok());
    }

    #[test]
    fn one_rare_minor_failure_is_tolerated_but_never_in_what_the_reviewer_returned() {
        let mut chat = chat_rules().chat.unwrap();
        let since = since(&task("CHAT-1"));
        let why = json!({ "minorFailures": { "a": "it said the date twice in one of the answers" } });
        let once = report("donatella-variants", json!([phrase("a", "es", 2), phrase("b", "en", 3)]));
        let twice = report("donatella-variants", json!([phrase("a", "es", 1), phrase("b", "en", 3)]));
        let ok = |r: &Value, i: &Value, c: &Chat, runs: i64| check_variants(r, i, "CHAT-1", c, since, runs);
        assert!(ok(&once, &why, &chat, 9000).is_err());
        chat.runs_per_minor = 300;
        assert_eq!(ok(&once, &why, &chat, 300).unwrap()["minor"]["a"], why["minorFailures"]["a"]);
        assert!(ok(&once, &why, &chat, 299).is_err());
        assert!(ok(&once, &json!({}), &chat, 300).is_err());
        assert!(ok(&twice, &why, &chat, 9000).is_err());
        let bank = report("donatella-returns", json!([phrase("chat-9-x", "es", 2)]));
        assert!(check_returns(&bank, &json!({ "minorFailures": { "chat-9-x": "it said the date twice in one of the answers" } }), "CHAT-1", since).is_err());
    }

    #[test]
    fn answers_accepted_on_a_second_reading_are_counted_for_the_card() {
        let mut a = phrase("a", "es", 3);
        a["doubtful"] = json!(["it may be missing the date", "the time is odd"]);
        let r = report("donatella-variants", json!([a, phrase("b", "en", 3)]));
        let seen = check_variants(&r, &json!({}), "CHAT-1", &chat_rules().chat.unwrap(), since(&task("CHAT-1")), 6).unwrap();
        assert_eq!(seen["doubtful"], 2);
        let bank = check_returns(&report("donatella-returns", json!([phrase("chat-9-x", "es", 3)])), &json!({}), "CHAT-1", since(&task("CHAT-1"))).unwrap();
        assert_eq!(bank["doubtful"], 0);
    }

    #[test]
    fn an_agent_counts_only_if_it_was_asked_about_that_key_in_this_round() {
        let _g = crate::testkit::fresh();
        let dir = crate::testkit::sandbox().dir.join("agents-ran");
        let sub = dir.join("conv").join("subagents");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("agent-1.meta.json"), json!({ "agentType": "reviewer" }).to_string()).unwrap();
        let asked = json!({ "type": "user", "timestamp": "2026-12-30T11:00:00.000Z", "message": { "content": "Review WEB-12 please" } }).to_string();
        let read = json!({ "type": "user", "timestamp": "2026-12-30T11:01:00.000Z", "message": { "content": [{ "type": "tool_result", "content": "history of WEB-7" }] } }).to_string();
        std::fs::write(sub.join("agent-1.jsonl"), format!("{asked}\n{read}\n")).unwrap();
        let at = |s: &str| parse(s).unwrap();
        let ran = |agent: &str, key: &str, since: &str| agent_ran_in(&[dir.clone()], agent, key, at(since));
        assert!(ran("reviewer", "WEB-12", "2026-12-30T10:00:00.000Z"));
        assert!(!ran("reviewer", "WEB-1", "2026-12-30T10:00:00.000Z"));
        assert!(!ran("reviewer", "WEB-7", "2026-12-30T10:00:00.000Z"));
        assert!(!ran("tester", "WEB-12", "2026-12-30T10:00:00.000Z"));
        assert!(!ran("reviewer", "WEB-12", "2026-12-30T12:00:00.000Z"));
    }

    #[test]
    fn only_a_second_return_needs_the_common_cause() {
        let t = |n: i64| json!({ "key": "WEB-1", "kind": "returned", "returns": n });
        assert!(!needs_common_cause(&t(1)));
        assert!(needs_common_cause(&t(2)));
        assert!(!needs_common_cause(&json!({ "kind": "comment", "returns": 3 })));
    }
}
