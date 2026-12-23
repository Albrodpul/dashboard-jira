use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::core::config;
use crate::core::data::{DATA_DIR, Doc, load, mutate, now};
use crate::core::json::truthy;
use crate::core::time::parse;


const SEEN_CAP: usize = 5000;
const REVIEWS_CAP: usize = 300;
pub const BLOCKS_DEPLOY_MS: i64 = 24 * 3600 * 1000;

static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[A-Z][A-Z0-9]{1,9}-\d+\b").unwrap());

#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub repo: String,
    pub sha: String,
    pub email: String,
    pub name: String,
    pub at: i64,
    pub subject: String,
    pub body: String,
}

fn log(line: &str) {
    crate::core::logfile::append_log(&DATA_DIR.join("vacation.log"), &format!("{} revisión de commits: {line}\n", now()));
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

pub fn watched(d: &Doc) -> Vec<(String, Option<String>)> {
    d.get("config")
        .and_then(|c| c.get("reviewPeople"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|p| Some((p.get("id")?.as_str()?.to_string(), p.get("fallbackArea").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)))).collect())
        .unwrap_or_default()
}

pub fn set_people(c: &mut Map<String, Value>, input: &Value) {
    let mut list: Vec<Value> = Vec::new();
    for p in input.as_array().into_iter().flatten() {
        let (id, fallback) = match p {
            Value::String(s) => (s.trim().to_string(), String::new()),
            other => (text(other, "id").trim().to_string(), text(other, "fallbackArea").trim().to_string()),
        };
        if id.is_empty() || list.iter().any(|x| text(x, "id") == id) {
            continue;
        }
        list.push(if fallback.is_empty() { json!({ "id": id }) } else { json!({ "id": id, "fallbackArea": fallback }) });
    }
    c.insert("reviewPeople".into(), Value::Array(list));
}

pub fn cutoff(d: &Doc) -> Option<i64> {
    d.get("config").and_then(|c| c.get("vacationAt")).and_then(Value::as_str).and_then(parse)
}

struct Person {
    id: String,
    name: String,
    fallback: Option<String>,
    accounts: Vec<String>,
}

fn people(d: &Doc) -> Vec<Person> {
    let all = crate::features::follow_up::people(d);
    watched(d)
        .into_iter()
        .filter_map(|(id, fallback)| {
            let p = all.as_array()?.iter().find(|p| text(p, "id") == id)?;
            let accounts = p.get("accounts").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
            Some(Person { id, name: text(p, "name").to_string(), fallback, accounts })
        })
        .collect()
}

pub fn parse_log(repo: &str, out: &str) -> Vec<Commit> {
    out.split('\x1e')
        .filter_map(|rec| {
            let f: Vec<&str> = rec.trim_start_matches('\n').splitn(6, '\x1f').collect();
            if f.len() < 6 || f[0].trim().is_empty() {
                return None;
            }
            Some(Commit { repo: repo.into(), sha: f[0].trim().into(), email: f[1].trim().to_lowercase(), name: f[2].trim().into(), at: parse(f[3].trim()).unwrap_or(0), subject: f[4].trim().into(), body: f[5].trim().into() })
        })
        .collect()
}

pub fn keys_in(c: &Commit) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in KEY.find_iter(&format!("{}\n{}", c.subject, c.body)) {
        let k = m.as_str().to_string();
        if !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

fn git(dir: &Path, args: &[&str], timeout_ms: u64) -> Option<String> {
    let mut all: Vec<String> = vec!["-C".into(), dir.to_string_lossy().to_string()];
    all.extend(args.iter().map(|s| s.to_string()));
    let o = crate::core::platform::run_output("git", &all, timeout_ms, None, &[("GIT_TERMINAL_PROMPT", "0")]);
    o.ok.then_some(o.stdout)
}

fn remote_commits(repo: &str, dir: &Path, since: i64) -> Vec<Commit> {
    if git(dir, &["fetch", "--quiet", "--prune", "origin"], 90_000).is_none() {
        log(&format!("{repo}: git fetch falló, miro lo que ya había bajado"));
    }
    let since = crate::core::time::iso(since - 60_000);
    let out = git(dir, &["log", "--remotes=origin", "--no-merges", &format!("--since={since}"), "--format=%H%x1f%ae%x1f%an%x1f%cI%x1f%s%x1f%b%x1e"], 60_000).unwrap_or_default();
    parse_log(repo, &out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Routed {
    pub area: Option<String>,
    pub key: Option<String>,
    pub title: String,
    pub epic: String,
}

fn lookup(keys: &[String], d: &Doc) -> Vec<(String, Routed)> {
    let routes = crate::sessions::registry::load_routes();
    let area_of_epic = |epic: &str| -> Option<String> {
        routes.get("areas").and_then(Value::as_object).and_then(|o| o.iter().find(|(_, a)| truthy(a.get("epics").and_then(|e| e.get(epic))))).map(|(id, _)| id.clone())
    };
    let mut out = Vec::new();
    let mut missing = Vec::new();
    for k in keys {
        match d.get("tasks").and_then(|t| t.get(k)).filter(|t| truthy(Some(t))) {
            Some(t) if !text(t, "epicKey").is_empty() || !text(t, "area").is_empty() => {
                let area = Some(text(t, "area").to_string()).filter(|a| !a.is_empty() && truthy(routes.get("areas").and_then(|o| o.get(a)))).or_else(|| area_of_epic(text(t, "epicKey")));
                out.push((k.clone(), Routed { area, key: Some(k.clone()), title: text(t, "title").into(), epic: text(t, "epicName").into() }));
            }
            _ => missing.push(k.clone()),
        }
    }
    if !missing.is_empty() {
        match crate::jira::client::jira_issues(&missing, 100) {
            Ok(issues) => {
                for i in issues {
                    let s = crate::jira::client::summarize_issue(&i, d, &routes);
                    let k = text(&s, "key").to_string();
                    let area = Some(text(&s, "area").to_string()).filter(|a| !a.is_empty());
                    out.push((k.clone(), Routed { area, key: Some(k), title: text(&s, "title").into(), epic: text(&s, "epicName").into() }));
                }
            }
            Err(e) => log(&format!("no se pudo consultar Jira ({e})")),
        }
    }
    out
}

pub struct Group {
    pub area: Option<String>,
    pub fallback: bool,
    pub person: String,
    pub items: Vec<(Routed, Vec<Commit>)>,
}

pub fn group(person: &str, commits: Vec<Commit>, routed: &[(String, Routed)], fallback: Option<&str>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for c in commits {
        let keys = keys_in(&c);
        let hit = keys.iter().find_map(|k| routed.iter().find(|(rk, _)| rk == k).map(|(_, r)| r.clone()));
        let mut r = hit.or_else(|| keys.first().map(|k| Routed { area: None, key: Some(k.clone()), title: String::new(), epic: String::new() })).unwrap_or(Routed { area: None, key: None, title: String::new(), epic: String::new() });
        if r.area.is_none() {
            r.area = fallback.map(str::to_string);
        }
        let g = match groups.iter_mut().position(|g| g.area == r.area) {
            Some(i) => &mut groups[i],
            None => {
                groups.push(Group { area: r.area.clone(), fallback: fallback.is_some() && r.area.as_deref() == fallback, person: person.into(), items: Vec::new() });
                groups.last_mut().unwrap()
            }
        };
        match g.items.iter_mut().find(|(x, _)| x.key == r.key) {
            Some((_, v)) => v.push(c),
            None => g.items.push((r, vec![c])),
        }
    }
    groups
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(9)]
}

pub fn compose(g: &Group, id: &str) -> String {
    let mut lines = Vec::new();
    let what = if g.area.is_some() {
        format!(
            "Aviso del tablero: modo vacaciones, revisión de commits de {} (encargo de Alberto; revisión {id}). {}. Revísalos contra su ticket de Jira (con sus adjuntos) y sigue sus implicaciones en todo el proyecto: otros repos, fronts, flujos de edición y datos reales. Corrige en el árbol lo que falle o falte, con sus tests. Déjalo sin commitear: lo sube la pasada de las 03:00. Sin push, sin mover la tarea en Jira y sin comentar en Jira. Al terminar: node scripts/board.js review-done {id} [--fixed|--important] \"<qué revisaste y qué corregiste>\". --fixed si has cambiado algo; --important si lo corregido toca seguridad, datos de clientes, dinero o algo que rompe o puede romper producción (casos de prueba, textos o limpieza no lo son): a Alberto le llega en el momento por Telegram, así que con --important escribe el texto en dos o tres frases de lenguaje normal, sin claves ni nombres de ficheros: qué fallaba y qué has corregido.",
            g.person,
            if g.fallback { "Te llegan a ti porque son suyos y no tienen clave de Jira o su epic no tiene sesión" } else { "Son de tareas de tu epic" }
        )
    } else {
        format!(
            "Aviso del tablero: modo vacaciones, revisión de commits de {} (encargo de Alberto; revisión {id}). Estos commits no tienen clave de Jira o su epic no tiene sesión: repártelos a la sesión que toque (board.js send) con este mismo encargo: revisarlos contra su ticket y sus implicaciones en todo el proyecto y corregir en el árbol lo que falle, sin commit ni push (lo sube la pasada de las 03:00), sin mover la tarea en Jira ni comentar. Quien la cierre: node scripts/board.js review-done {id} [--fixed|--important] \"<qué revisó y qué corrigió>\" (--important si lo corregido toca seguridad, datos de clientes, dinero o algo que rompe o puede romper producción; entonces el texto va a Alberto por Telegram en dos o tres frases de lenguaje normal: qué fallaba y qué se corrigió).",
            g.person
        )
    };
    lines.push(what);
    for (r, commits) in &g.items {
        let head = match &r.key {
            Some(k) if !r.title.is_empty() => format!("- {k} «{}»{}:", r.title, if r.epic.is_empty() { String::new() } else { format!(" (epic «{}»)", r.epic) }),
            Some(k) => format!("- {k}:"),
            None => "- Sin clave de Jira:".into(),
        };
        lines.push(head);
        for c in commits {
            lines.push(format!("  - {} {} «{}»", c.repo, short(&c.sha), c.subject));
        }
    }
    lines.join("\n")
}

fn seen(d: &Doc) -> HashSet<String> {
    d.get("commitReview").and_then(|c| c.get("seen")).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

fn record(d: &mut Doc, shas: &[String], review: Option<Value>) {
    let cr = d.entry("commitReview").or_insert_with(|| json!({}));
    if !cr.is_object() {
        *cr = json!({});
    }
    let cr = cr.as_object_mut().unwrap();
    let s = cr.entry("seen").or_insert_with(|| json!([]));
    if let Some(a) = s.as_array_mut() {
        a.extend(shas.iter().map(|x| json!(x)));
        let len = a.len();
        if len > SEEN_CAP {
            a.drain(..len - SEEN_CAP);
        }
    }
    if let Some(r) = review {
        let list = cr.entry("reviews").or_insert_with(|| json!([]));
        if let Some(a) = list.as_array_mut() {
            a.push(r);
            let len = a.len();
            if len > REVIEWS_CAP {
                a.drain(..len - REVIEWS_CAP);
            }
        }
    }
}

fn new_id(n: usize) -> String {
    let digits: String = now().chars().filter(|c| c.is_ascii_digit()).take(14).collect();
    format!("crv-{digits}-{n}")
}

fn deliver(g: &Group, n: usize) -> bool {
    let id = new_id(n);
    let message = compose(g, &id);
    let routes = crate::sessions::registry::load_routes();
    let shas: Vec<String> = g.items.iter().flat_map(|(_, cs)| cs.iter().map(|c| c.sha.clone())).collect();
    let repos: Vec<String> = {
        let mut r: Vec<String> = g.items.iter().flat_map(|(_, cs)| cs.iter().map(|c| c.repo.clone())).collect();
        r.sort();
        r.dedup();
        r
    };
    let keys: Vec<Value> = g.items.iter().map(|(r, _)| json!({ "key": r.key, "title": r.title })).collect();
    match &g.area {
        Some(area) => {
            if !crate::features::holds::check_area(&load(), "La revisión de commits", area, None).is_empty() {
                log(&format!("{area} retenida: se reintenta luego"));
                return false;
            }
            let project = routes.get("areas").and_then(|a| a.get(area)).and_then(|a| a.get("project")).cloned().unwrap_or_else(|| json!(config::main_project().id));
            crate::commands::relay::add(&json!({ "id": area, "project": project }), &message, "notice");
            crate::server::state::open_if_closed(area, None);
        }
        None => {
            crate::commands::relay::add_for_role_via("orchestrator", &message, "notice");
        }
    }
    let review = json!({ "id": id, "area": g.area, "person": g.person, "keys": keys, "repos": repos, "commits": shas.len(), "at": now(), "state": "sent" });
    mutate(|d| record(d, &shas, Some(review)));
    log(&format!("{id}: {} commits de {} -> {}", shas.len(), g.person, g.area.as_deref().unwrap_or("orquestadora")));
    true
}

pub fn tick() {
    if !crate::cluster::cluster::primary_now() {
        return;
    }
    let d = load();
    if !crate::features::vacation::on(&d) {
        return;
    }
    let list = people(&d);
    if list.is_empty() {
        return;
    }
    let Some(oldest) = cutoff(&d) else { return };
    let p = config::main_project();
    let mut all: Vec<Commit> = Vec::new();
    for target in &p.deploy_targets {
        let id = text(target, "id").to_string();
        let Some(dir) = crate::features::vacation::folder_of(p, target) else { continue };
        if !dir.join(".git").exists() {
            continue;
        }
        all.extend(remote_commits(&id, &dir, oldest));
    }
    let known = seen(&d);
    let mut sent = 0;
    for person in &list {
        let mine: Vec<Commit> = all.iter().filter(|c| !known.contains(&c.sha) && c.at >= oldest && person.accounts.contains(&c.email)).cloned().collect();
        if mine.is_empty() {
            continue;
        }
        let mut keys: Vec<String> = mine.iter().flat_map(keys_in).collect();
        keys.sort();
        keys.dedup();
        let routed = if keys.is_empty() { Vec::new() } else { lookup(&keys, &d) };
        let label = if person.name.is_empty() { person.id.clone() } else { person.name.clone() };
        for g in group(&label, mine, &routed, person.fallback.as_deref()) {
            sent += 1;
            deliver(&g, sent);
        }
    }
    if sent > 0 {
        crate::features::mailman::kick();
    }
}

pub fn reviews_since(d: &Doc, since: i64) -> Vec<Value> {
    d.get("commitReview")
        .and_then(|c| c.get("reviews"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|r| r.get("at").and_then(Value::as_str).and_then(parse).is_some_and(|t| t >= since) || r.get("doneAt").and_then(Value::as_str).and_then(parse).is_some_and(|t| t >= since)).cloned().collect())
        .unwrap_or_default()
}

pub fn in_progress_repos(d: &Doc, now: i64) -> Vec<String> {
    let mut out: Vec<String> = d
        .get("commitReview")
        .and_then(|c| c.get("reviews"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|r| text(r, "state") == "sent" && r.get("at").and_then(Value::as_str).and_then(parse).is_some_and(|t| now - t < BLOCKS_DEPLOY_MS))
                .flat_map(|r| r.get("repos").and_then(Value::as_array).cloned().unwrap_or_default())
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out.dedup();
    out
}

pub fn important_text(r: &Value, deploy_tonight: bool) -> String {
    let who = text(r, "person");
    let titles: Vec<String> = r.get("keys").and_then(Value::as_array).map(|a| a.iter().filter_map(|k| k.get("title").and_then(Value::as_str)).filter(|t| !t.is_empty()).map(str::to_string).collect()).unwrap_or_default();
    let about = if titles.is_empty() { String::new() } else { format!(" ({})", titles.join("; ")) };
    let deploy = if deploy_tonight { "El arreglo está sin subir: va en el despliegue de las 03:00." } else { "El arreglo está sin subir: falta desplegarlo." };
    format!("Tablero: corrección importante en un commit de {who}{about}.\n{}\n{deploy}", text(r, "note"))
}

pub fn finish(id: &str, fixed: bool, note: &str) -> Result<Value, String> {
    finish_as(id, fixed, false, note)
}

pub fn finish_as(id: &str, fixed: bool, important: bool, note: &str) -> Result<Value, String> {
    mutate(|d| {
        let list = d.get_mut("commitReview").and_then(|c| c.get_mut("reviews")).and_then(Value::as_array_mut).ok_or("No hay revisiones de commits")?;
        let r = list.iter_mut().find(|r| text(r, "id") == id).ok_or_else(|| format!("No hay ninguna revisión {id}"))?;
        let o = r.as_object_mut().unwrap();
        o.insert("state".into(), json!("done"));
        o.insert("fixed".into(), json!(fixed || important));
        if important {
            o.insert("important".into(), json!(true));
        }
        o.insert("note".into(), json!(note));
        o.insert("doneAt".into(), json!(now()));
        Ok(r.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::time::now_ms;

    fn commit(repo: &str, sha: &str, subject: &str) -> Commit {
        Commit { repo: repo.into(), sha: sha.into(), email: "a@b".into(), name: "A".into(), at: 0, subject: subject.into(), body: String::new() }
    }

    #[test]
    fn the_log_is_parsed_with_multiline_bodies_and_lowercase_emails() {
        let out = "abc\x1fA@B.com\x1fA\x1f2026-12-23T08:00:00+01:00\x1fFRON-1: fix\x1fline one\nBACK-2 too\n\x1e\ndef\x1fa@b.com\x1fA\x1f2026-12-23T09:00:00+01:00\x1fno key\x1f\x1e\n";
        let list = parse_log("super-app", out);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].email, "a@b.com");
        assert_eq!(keys_in(&list[0]), vec!["FRON-1", "BACK-2"]);
        assert!(keys_in(&list[1]).is_empty());
        assert_eq!(list[1].at, parse("2026-12-23T08:00:00Z").unwrap());
    }

    #[test]
    fn commits_of_one_task_in_several_repos_go_together_and_unrouted_ones_to_the_orchestrator() {
        let routed = vec![
            ("BACK-1".to_string(), Routed { area: Some("pagos".into()), key: Some("BACK-1".into()), title: "Pagar".into(), epic: "Cobros".into() }),
            ("FRON-2".to_string(), Routed { area: Some("pagos".into()), key: Some("FRON-2".into()), title: "Botón".into(), epic: "Cobros".into() }),
        ];
        let commits = vec![commit("super-app", "1", "BACK-1: api"), commit("backoffice", "2", "BACK-1: screen"), commit("landing-page", "3", "FRON-2 button"), commit("booking", "4", "tidy"), commit("booking", "5", "OTRO-9 nope")];
        let groups = group("Souhail", commits.clone(), &routed, None);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].area.as_deref(), Some("pagos"));
        assert_eq!(groups[0].items.len(), 2);
        assert_eq!(groups[0].items[0].1.len(), 2);
        assert_eq!(groups[1].area, None);
        assert_eq!(groups[1].items.len(), 2);
        let text = compose(&groups[0], "crv-1");
        assert!(text.starts_with("Aviso del tablero:"));
        assert!(text.contains("sin commitear"));
        assert!(text.contains("review-done crv-1"));
        assert!(text.contains("  - backoffice 2 «BACK-1: screen»"));
        assert!(compose(&groups[1], "crv-2").contains("repártelos"));
        let own = group("Antonio", commits, &routed, Some("bank"));
        assert_eq!(own.len(), 2);
        assert_eq!(own[1].area.as_deref(), Some("bank"));
        assert!(own[1].fallback && !own[0].fallback);
        assert!(compose(&own[1], "crv-3").contains("Te llegan a ti porque son suyos"));
    }

    #[test]
    fn a_review_in_progress_holds_its_repos_for_a_day_and_finishing_it_frees_them() {
        let _g = crate::testkit::fresh();
        let at = now_ms();
        mutate(|d| {
            record(d, &["1".into()], Some(json!({ "id": "crv-a", "repos": ["super-app", "backoffice"], "at": crate::core::time::iso(at), "state": "sent" })));
            record(d, &[], Some(json!({ "id": "crv-old", "repos": ["booking"], "at": crate::core::time::iso(at - BLOCKS_DEPLOY_MS - 1000), "state": "sent" })));
        });
        assert_eq!(in_progress_repos(&load(), at), vec!["backoffice", "super-app"]);
        assert!(seen(&load()).contains("1"));
        finish("crv-a", true, "fixed the guard").unwrap();
        assert!(in_progress_repos(&load(), at).is_empty());
        assert!(finish("nope", false, "").is_err());
        let r = finish_as("crv-old", false, true, "Cualquiera podía bajar documentos ajenos. Ahora solo los del dueño.").unwrap();
        assert_eq!(r["fixed"], json!(true));
        let msg = important_text(&json!({ "person": "Souhail", "keys": [{ "key": "BACK-1", "title": "Documentos" }], "note": r["note"] }), true);
        assert_eq!(msg, "Tablero: corrección importante en un commit de Souhail (Documentos).\nCualquiera podía bajar documentos ajenos. Ahora solo los del dueño.\nEl arreglo está sin subir: va en el despliegue de las 03:00.");
    }

    #[test]
    fn the_people_list_keeps_order_drops_repeats_and_keeps_a_fallback_session() {
        let mut c = Map::new();
        set_people(&mut c, &json!(["souhail", { "id": "antonio", "fallbackArea": "bank" }, "souhail", ""]));
        assert_eq!(Value::Array(c["reviewPeople"].as_array().unwrap().clone()), json!([{ "id": "souhail" }, { "id": "antonio", "fallbackArea": "bank" }]));
    }
}
