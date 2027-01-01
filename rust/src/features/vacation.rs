use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::core::config::{self, Project};
use crate::core::data::{DATA_DIR, Doc, load, mutate, now, read_key};
use crate::core::json::truthy;
use crate::core::time::Clock;

pub const RUN_AT_MIN: u32 = 3 * 60;
const WINDOW_MIN: u32 = 3 * 60;
const PRODUCTION_BRANCHES: [&str; 2] = ["master", "main"];

fn log(line: &str) {
    crate::core::logfile::append_log(&DATA_DIR.join("vacation.log"), &format!("{} {line}\n", now()));
}

pub fn on(d: &Doc) -> bool {
    truthy(d.get("config").and_then(|c| c.get("vacation")))
}

pub fn active() -> bool {
    read_key("config").is_some_and(|c| truthy(c.get("vacation")))
}

pub fn last_run(d: &Doc) -> Option<String> {
    d.get("config").and_then(|c| c.get("vacationLastRun")).and_then(Value::as_str).map(str::to_string)
}

pub fn due(on: bool, primary: bool, clock: &Clock, last: Option<&str>) -> bool {
    on && primary && clock.min >= RUN_AT_MIN && clock.min < RUN_AT_MIN + WINDOW_MIN && last != Some(clock.day.as_str())
}

pub fn keep_yolo_on() -> bool {
    let turned = mutate(|d| {
        if !on(d) || truthy(d.get("config").and_then(|c| c.get("yolo"))) {
            return false;
        }
        if let Some(c) = d.get_mut("config").and_then(Value::as_object_mut) {
            c.insert("yolo".into(), json!(true));
            c.insert("yoloAt".into(), json!(now()));
            c.shift_remove("yoloStartAt");
        }
        true
    });
    if turned {
        log("modo YOLO apagado con el modo vacaciones encendido: se vuelve a encender");
    }
    turned
}

fn git(dir: &Path, args: &[&str], timeout_ms: u64) -> Option<String> {
    let mut all: Vec<String> = vec!["-C".into(), dir.to_string_lossy().to_string()];
    all.extend(args.iter().map(|s| s.to_string()));
    let o = crate::core::platform::run_output("git", &all, timeout_ms, None, &[("GIT_TERMINAL_PROMPT", "0")]);
    o.ok.then_some(o.stdout)
}

fn has_ref(dir: &Path, r: &str) -> bool {
    git(dir, &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")], 10_000).is_some()
}

fn ahead(dir: &Path, base: &str, head: &str) -> usize {
    git(dir, &["rev-list", "--count", &format!("{base}..{head}")], 10_000).and_then(|o| o.trim().parse().ok()).unwrap_or(0)
}

pub fn pending_changes(dir: &Path, develop: &str, production: Option<&str>, fetch: bool) -> Result<Option<String>, String> {
    if !dir.join(".git").exists() {
        return Err(format!("{} no es un repositorio git", dir.display()));
    }
    let status = git(dir, &["status", "--porcelain"], 30_000).ok_or("git status falló")?;
    if !status.trim().is_empty() {
        return Ok(Some(format!("{} ficheros sin commitear", status.lines().count())));
    }
    if fetch && git(dir, &["fetch", "--quiet", "origin"], 90_000).is_none() {
        log(&format!("{}: git fetch falló, comparo con lo que ya había bajado", dir.display()));
    }
    let names: Vec<&str> = production.map(|p| vec![p]).unwrap_or_else(|| PRODUCTION_BRANCHES.to_vec());
    let base = names.iter().flat_map(|n| [format!("origin/{n}"), n.to_string()]).find(|r| has_ref(dir, r));
    let Some(base) = base else { return Err("no encuentro la rama de producción".into()) };
    let mut most = 0;
    for head in [develop.to_string(), format!("origin/{develop}")] {
        if has_ref(dir, &head) {
            most = most.max(ahead(dir, &base, &head));
        }
    }
    Ok((most > 0).then(|| format!("{most} commits de {develop} sin subir a producción")))
}

pub fn folder_of(p: &Project, target: &Value) -> Option<PathBuf> {
    let root = p.root.as_ref()?;
    let id = target.get("id").and_then(Value::as_str)?;
    let rel = target.get("folder").and_then(Value::as_str).filter(|f| !f.is_empty()).unwrap_or(id);
    Some(config::normalize(&root.join(rel)))
}

fn branch(target: &Value, env: &str) -> Option<String> {
    target.get("branches").and_then(|b| b.get(env)).and_then(Value::as_str).filter(|b| !b.is_empty()).map(str::to_string)
}

pub fn changed_projects(p: &Project, fetch: bool) -> (Vec<String>, Vec<String>) {
    let mut changed = Vec::new();
    let mut notes = Vec::new();
    for target in &p.deploy_targets {
        let id = target.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let Some(dir) = folder_of(p, target) else { continue };
        let develop = branch(target, "develop").unwrap_or_else(|| "develop".into());
        match pending_changes(&dir, &develop, branch(target, "production").as_deref(), fetch) {
            Ok(Some(why)) => {
                log(&format!("{id}: hay cambios ({why})"));
                changed.push(id);
            }
            Ok(None) => log(&format!("{id}: sin cambios")),
            Err(e) => {
                log(&format!("{id}: no se pudo mirar ({e})"));
                notes.push(format!("{id}: {e}"));
            }
        }
    }
    (changed, notes)
}

fn deploy(changed: Vec<String>) -> Result<Option<Value>, String> {
    if changed.is_empty() {
        return Ok(None);
    }
    let routes = crate::sessions::registry::load_routes();
    let Some(area) = crate::server::state::deployer_area(&routes) else { return Err("no hay sesión que despliegue".into()) };
    crate::server::routes::operations::queue_deployment(changed, "both", json!("z"), &area, "vacation").map(Some).map_err(|(_, e)| e)
}

fn reviewable(d: &Doc) -> Vec<String> {
    let main = config::main_project().id.clone();
    let mut keys: Vec<String> = d
        .get("tasks")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter(|(_, t)| t.get("status").and_then(Value::as_str) == Some("done") && !truthy(t.get("reviewedAt")) && !crate::features::manual_tasks::is_manual(t))
                .filter(|(_, t)| {
                    let project = t.get("project").and_then(Value::as_str).filter(|p| !p.is_empty()).unwrap_or(&main);
                    config::project(project).is_some_and(|p| p.jira.is_some())
                })
                .map(|(k, _)| k.clone())
                .collect()
        })
        .unwrap_or_default();
    keys.sort();
    keys
}

fn review() -> Result<(Vec<String>, Vec<String>), String> {
    let keys = reviewable(&load());
    if keys.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let (id, _, handle) = crate::server::routes::tasks::start_review(keys)?;
    let _ = handle.join();
    let job = crate::server::routes::tasks::review_job_state();
    if job.get("id").and_then(Value::as_i64) != Some(id) {
        return Err("otro paso a revisión pisó este".into());
    }
    let done = job.get("done").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let failed = job
        .get("failed")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|f| format!("{} ({})", f.get("key").and_then(Value::as_str).unwrap_or(""), f.get("error").and_then(Value::as_str).unwrap_or(""))).collect())
        .unwrap_or_default();
    Ok((done, failed))
}

pub fn run_night(fetch: bool) -> String {
    let p = config::main_project();
    let mut lines = vec!["Modo vacaciones, pasada de las 03:00:".to_string()];
    let (mut changed, notes) = changed_projects(p, fetch);
    let d = load();
    let busy = crate::features::commit_review::in_progress_repos(&d, crate::core::time::now_ms());
    let held: Vec<String> = changed.iter().filter(|c| busy.contains(c)).cloned().collect();
    changed.retain(|c| !busy.contains(c));
    if !held.is_empty() {
        log(&format!("revisión de commits en curso: no se despliega {}", held.join(", ")));
        lines.push(format!("- Se deja para mañana, con una revisión de commits a medias: {}.", held.join(", ")));
    }
    let since = crate::core::time::now_ms() - 24 * 3600 * 1000;
    let reviews = crate::features::commit_review::reviews_since(&d, since);
    if !reviews.is_empty() {
        let done = reviews.iter().filter(|r| r.get("state").and_then(Value::as_str) == Some("done")).count();
        let fixed = reviews.iter().filter(|r| truthy(r.get("fixed"))).count();
        let mut people: Vec<String> = reviews.iter().filter_map(|r| r.get("person").and_then(Value::as_str).map(str::to_string)).collect();
        people.sort();
        people.dedup();
        lines.push(format!("- Revisión de commits de {}: {} terminadas ({} con correcciones, que van en este despliegue), {} en curso.", people.join(", "), done, fixed, reviews.len() - done));
    }
    match deploy(changed) {
        Ok(Some(x)) => {
            let projects: Vec<String> = x.get("projects").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            let id = x.get("id").and_then(Value::as_str).unwrap_or("");
            log(&format!("despliegue {id} en cola: {}", projects.join(", ")));
            lines.push(format!("- Despliegue {id} a develop y producción (versión Z): {}.", projects.join(", ")));
        }
        Ok(None) => {
            log("ningún proyecto con cambios: no se despliega");
            lines.push("- Nada que desplegar: ningún proyecto tiene cambios.".into());
        }
        Err(e) => {
            log(&format!("no se pudo poner el despliegue en cola: {e}"));
            lines.push(format!("- No se ha desplegado: {e}."));
        }
    }
    if !notes.is_empty() {
        lines.push(format!("- Sin mirar: {}.", notes.join("; ")));
    }
    let review_status = p.statuses.as_ref().map(|s| s.review.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| "revisión".into());
    match review() {
        Ok((done, failed)) if done.is_empty() && failed.is_empty() => {
            log("ninguna tarea hecha por pasar a revisión");
            lines.push("- Ninguna tarea hecha por pasar a revisión.".into());
        }
        Ok((done, failed)) => {
            log(&format!("a {review_status}: {}; fallaron: {}", done.join(", "), failed.join(", ")));
            if !done.is_empty() {
                lines.push(format!("- A {review_status} en el tablero y en Jira: {}.", done.join(", ")));
            }
            if !failed.is_empty() {
                lines.push(format!("- No se pudieron pasar: {}.", failed.join(", ")));
            }
        }
        Err(e) => {
            log(&format!("no se pudo pasar a revisión: {e}"));
            lines.push(format!("- No se pasó nada a revisión: {e}."));
        }
    }
    lines.join("\n")
}

fn claim(clock: &Clock) -> bool {
    mutate(|d| {
        if !on(d) || last_run(d).as_deref() == Some(clock.day.as_str()) {
            return false;
        }
        if let Some(c) = d.get_mut("config").and_then(Value::as_object_mut) {
            c.insert("vacationLastRun".into(), json!(clock.day));
        }
        true
    })
}

fn after(v: Option<&Value>, since: i64) -> bool {
    v.and_then(Value::as_str).and_then(crate::core::time::parse).is_some_and(|t| t >= since)
}

fn cut_text(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n { s } else { format!("{}…", s.chars().take(n).collect::<String>()) }
}

pub struct DayFacts {
    pub sent: Vec<String>,
    pub done: Vec<String>,
    pub partial: Vec<String>,
    pub question: Vec<String>,
    pub errors: Vec<String>,
    pub reviews: Vec<String>,
}

impl DayFacts {
    fn empty(&self) -> bool {
        self.sent.is_empty() && self.done.is_empty() && self.partial.is_empty() && self.question.is_empty() && self.errors.is_empty() && self.reviews.is_empty()
    }
}

pub fn day_facts(d: &Doc, since: i64) -> DayFacts {
    let tasks: Vec<&Value> = d.get("tasks").and_then(Value::as_object).map(|o| o.values().filter(|t| !crate::features::telegram::muted_in(d, &crate::core::projects::project_of(t))).collect()).unwrap_or_default();
    let title = |x: &Value| cut_text(x.get("title").and_then(Value::as_str).unwrap_or(""), 140);
    let auto = |x: &&&Value| matches!(x.get("approvedVia").and_then(Value::as_str), Some("yolo" | "vacation"));
    let sent: Vec<String> = tasks.iter().filter(auto).filter(|x| after(x.get("sentAt"), since)).map(|x| title(x)).collect();
    let by_kind = |kind: &str| -> Vec<String> {
        tasks
            .iter()
            .filter_map(|x| {
                let e = x.get("history").and_then(Value::as_array)?.iter().rev().find(|e| e.get("type").and_then(Value::as_str) == Some(kind) && after(e.get("at"), since))?;
                Some(format!("{} — {}", title(x), cut_text(e.get("text").and_then(Value::as_str).unwrap_or(""), 400)))
            })
            .collect()
    };
    let mut errors: Vec<String> = d
        .get("sentry")
        .and_then(Value::as_object)
        .map(|o| o.values().filter(|x| x.get("approvedVia").and_then(Value::as_str) == Some("yolo") && after(x.get("at"), since)).map(|x| format!("Sentry: {}", cut_text(x.get("title").and_then(Value::as_str).unwrap_or(""), 140))).collect())
        .unwrap_or_default();
    if let Some(a) = d.get("followUps").and_then(Value::as_array) {
        for e in a.iter().flat_map(|r| r.get("errors").and_then(Value::as_array).cloned().unwrap_or_default()) {
            if e.get("approvedVia").and_then(Value::as_str) == Some("yolo") && after(e.get("decidedAt"), since) {
                let text = e.get("title").or_else(|| e.get("text")).and_then(Value::as_str).unwrap_or("");
                errors.push(format!("Seguimiento: {}", cut_text(text, 140)));
            }
        }
    }
    let reviews = crate::features::commit_review::reviews_since(d, since)
        .iter()
        .map(|r| {
            let titles: Vec<String> = r.get("keys").and_then(Value::as_array).map(|a| a.iter().filter_map(|k| k.get("title").and_then(Value::as_str)).filter(|t| !t.is_empty()).map(|t| cut_text(t, 100)).collect()).unwrap_or_default();
            let who = r.get("person").and_then(Value::as_str).unwrap_or("");
            let what = if titles.is_empty() { "commits sin tarea".to_string() } else { titles.join("; ") };
            match r.get("state").and_then(Value::as_str) {
                Some("done") => format!("de {who}: {what} — {}{}", if truthy(r.get("important")) { "corregido (importante, ya avisado en el momento): " } else if truthy(r.get("fixed")) { "corregido: " } else { "sin cambios: " }, cut_text(r.get("note").and_then(Value::as_str).unwrap_or(""), 400)),
                _ => format!("de {who}: {what} — en curso"),
            }
        })
        .collect();
    DayFacts { sent, done: by_kind("done"), partial: by_kind("partial"), question: by_kind("question"), errors, reviews }
}

pub fn day_report(d: &Doc, since: i64) -> String {
    let f = day_facts(d, since);
    let mut lines = vec!["Modo vacaciones, resumen del día (sin daily):".to_string()];
    if f.empty() {
        lines.push("- Nada automático desde el último resumen.".into());
        return lines.join("\n");
    }
    for (n, what) in [(f.sent.len(), "tareas enviadas solas"), (f.done.len(), "terminadas"), (f.partial.len(), "a medias"), (f.question.len(), "con una pregunta"), (f.errors.len(), "errores a la sesión de errores"), (f.reviews.len(), "revisiones de commits de compañeros")] {
        if n > 0 {
            lines.push(format!("- {n} {what}."));
        }
    }
    lines.join("\n")
}

fn report_prompt(f: &DayFacts) -> String {
    let block = |name: &str, v: &[String]| if v.is_empty() { String::new() } else { format!("{name}:\n{}\n\n", v.iter().map(|x| format!("- {x}")).collect::<Vec<_>>().join("\n")) };
    format!(
        "Redacta un resumen para Telegram de lo que el tablero y las sesiones han hecho solos hoy mientras el dueño está de vacaciones. En español, tuteando, 5 a 8 líneas como mucho, frases cortas y naturales, sin Markdown, sin claves de tickets ni nombres de ficheros. Agrupa por tema lo que se ha avanzado y di en una línea lo que necesita su atención (lo que quedó a medias o con una pregunta). Si algo falta por desplegar o revisar, dilo; de las revisiones de commits de compañeros, di de quién y qué se corrigió. No inventes nada fuera de estos datos. Responde solo con el texto.\n\n{}{}{}{}{}{}",
        block("Tareas enviadas solas (título)", &f.sent),
        block("Terminadas (título — lo que contó la sesión)", &f.done),
        block("A medias (título — motivo)", &f.partial),
        block("Con una pregunta (título — pregunta)", &f.question),
        block("Errores enviados a la sesión de errores", &f.errors),
        block("Revisiones de commits de compañeros (autor: tareas — resultado)", &f.reviews)
    )
}

pub fn day_report_text(d: &Doc, since: i64) -> String {
    let f = day_facts(d, since);
    if f.empty() {
        return day_report(d, since);
    }
    match crate::features::daily::write(&report_prompt(&f)).filter(|t| !t.trim().is_empty()) {
        Some(text) => format!("Modo vacaciones, resumen del día:\n{}", text.trim()),
        None => {
            log("no se pudo redactar el resumen; mando solo las cifras");
            day_report(d, since)
        }
    }
}

pub const REPORT_AT: &str = "20:00";

pub fn report_min(d: &Doc) -> u32 {
    let at = d.get("config").and_then(|c| c.get("vacationReportTime")).and_then(Value::as_str).unwrap_or(REPORT_AT);
    let parsed = at.split_once(':').and_then(|(h, m)| Some((h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?))).filter(|(h, m)| *h < 24 && *m < 60);
    parsed.map(|(h, m)| h * 60 + m).unwrap_or(20 * 60)
}

pub fn report_instead_of_daily() -> bool {
    if !active() {
        return false;
    }
    let clock = crate::core::hours::clock();
    if clock.min < report_min(&load()) {
        return true;
    }
    let (since, claimed) = mutate(|d| {
        let c = d.entry("config").or_insert_with(|| json!({}));
        if !c.is_object() {
            *c = json!({});
        }
        let c = c.as_object_mut().unwrap();
        if c.get("vacationReportDay").and_then(Value::as_str) == Some(clock.day.as_str()) {
            return (0, false);
        }
        let since = c
            .get("vacationReportAt")
            .or_else(|| c.get("vacationAt"))
            .and_then(Value::as_str)
            .and_then(crate::core::time::parse)
            .unwrap_or_else(|| crate::core::time::now_ms() - 24 * 3600 * 1000);
        c.insert("vacationReportDay".into(), json!(clock.day));
        c.insert("vacationReportAt".into(), json!(now()));
        let skipped = d.entry("dailySkipped").or_insert_with(|| json!([]));
        if let Some(a) = skipped.as_array_mut() {
            if !a.iter().any(|x| x.as_str() == Some(clock.day.as_str())) {
                a.push(json!(clock.day));
            }
            let len = a.len();
            if len > 60 {
                a.drain(..len - 60);
            }
        }
        (since, true)
    });
    if claimed {
        let text = day_report_text(&load(), since);
        log("resumen del día en lugar de la daily");
        if crate::features::telegram::token().is_some()
            && let Err(e) = crate::features::telegram::send(&format!("Tablero: {text}"), None, &json!({ "role": "orchestrator" }))
        {
            log(&format!("no se pudo mandar el resumen por Telegram: {e}"));
        }
    }
    true
}

pub fn skipped_daily(d: &Doc, day: &str) -> bool {
    d.get("dailySkipped").and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x.as_str() == Some(day)))
}

const OPEN_TASKS: [&str; 3] = ["approved", "sent", "question"];
const QUIET_MS: i64 = 15 * 60_000;

/// What is still going on in the main project: open tasks, sessions that said they are still working
/// (`board.js working on`), and sessions busy now or a few minutes ago. While there is any, nothing goes up.
pub fn in_progress(d: &Doc, areas: &[Value], live: Option<&[Value]>, now_ms: i64) -> Vec<String> {
    let main = config::main_project().id.clone();
    let ours = |x: &Value| x.get("project").and_then(Value::as_str).filter(|p| !p.is_empty()).is_none_or(|p| p == main);
    let field = |x: &Value, k: &str| x.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut out = Vec::new();
    let open = d.get("tasks").and_then(Value::as_object).map(|o| o.values().filter(|t| ours(t) && OPEN_TASKS.contains(&field(t, "status").as_str())).count()).unwrap_or(0);
    if open > 0 {
        out.push(if open == 1 { "1 tarea abierta".to_string() } else { format!("{open} tareas abiertas") });
    }
    let said = d.get("working").and_then(Value::as_object);
    let Some(live) = live else {
        out.push("no se sabe qué hacen las sesiones".into());
        return out;
    };
    for a in areas.iter().filter(|a| ours(a)) {
        let conversation = field(a, "conversation");
        let busy = live.iter().find(|s| !conversation.is_empty() && field(s, "conversation") == conversation).is_some_and(|s| session_busy(s, now_ms));
        if busy || said.is_some_and(|w| w.contains_key(&field(a, "id"))) {
            out.push(Some(field(a, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| field(a, "id")));
        }
    }
    out
}

fn session_busy(s: &Value, now_ms: i64) -> bool {
    let field = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or("");
    // Sessions of other agents have no status, only what their screen shows.
    let state = if field("status").is_empty() { field("activity") } else { field("status") };
    state != "idle"
        || (truthy(s.get("background")) && !truthy(s.get("onlyServers")))
        || truthy(s.get("subagents"))
        || crate::core::time::parse(field("statusSince")).is_some_and(|t| now_ms - t < QUIET_MS)
}

/// Whether a work session of any project is busy now or was a few minutes ago. Unknown counts as busy.
pub fn any_session_busy(areas: &[Value], live: Option<&[Value]>, now_ms: i64) -> bool {
    let Some(live) = live else { return true };
    let conversation = |x: &Value| x.get("conversation").and_then(Value::as_str).unwrap_or("").to_string();
    areas.iter().map(conversation).filter(|c| !c.is_empty()).any(|c| live.iter().any(|s| conversation(s) == c && session_busy(s, now_ms)))
}

pub fn sessions_working() -> bool {
    let s = crate::server::state::state();
    let areas = s.get("areas").and_then(Value::as_array).cloned().unwrap_or_default();
    let live = s.get("sessions").and_then(|x| x.get("list")).and_then(Value::as_array).cloned();
    any_session_busy(&areas, live.as_deref(), crate::core::time::now_ms())
}

fn going_on(d: &Doc) -> Vec<String> {
    let s = crate::server::state::state();
    let areas = s.get("areas").and_then(Value::as_array).cloned().unwrap_or_default();
    let live = s.get("sessions").and_then(|x| x.get("list")).and_then(Value::as_array).cloned();
    in_progress(d, &areas, live.as_deref(), crate::core::time::now_ms())
}

pub fn gave_up(on: bool, primary: bool, clock: &Clock, last: Option<&str>, held: Option<&str>) -> bool {
    on && primary && clock.min >= RUN_AT_MIN + WINDOW_MIN && held == Some(clock.day.as_str()) && last != Some(clock.day.as_str())
}

pub fn tick() {
    let d = load();
    let clock = crate::core::hours::clock();
    let primary = crate::cluster::cluster::primary_now();
    let held = d.get("config").and_then(|c| c.get("vacationHeld")).cloned().unwrap_or(Value::Null);
    let held_day = held.get("day").and_then(Value::as_str);
    let text = if gave_up(on(&d), primary, &clock, last_run(&d).as_deref(), held_day) {
        if !claim(&clock) {
            return;
        }
        let what = held.get("what").and_then(Value::as_str).unwrap_or("");
        log(&format!("son las 06:00 y seguía en curso: {what}; no se sube nada"));
        format!("Modo vacaciones: esta noche no he desplegado nada ni he pasado tareas a revisión, porque a las 06:00 seguía en curso: {what}. Lo intento otra vez a las 03:00 de la próxima noche.")
    } else {
        if !due(on(&d), primary, &clock, last_run(&d).as_deref()) {
            return;
        }
        let going = going_on(&d);
        if !going.is_empty() {
            let what = going.join(", ");
            if held_day != Some(clock.day.as_str()) || held.get("what").and_then(Value::as_str) != Some(what.as_str()) {
                log(&format!("en curso, no se sube nada todavía: {what}"));
                mutate(|d| {
                    if let Some(c) = d.get_mut("config").and_then(Value::as_object_mut) {
                        c.insert("vacationHeld".into(), json!({ "day": clock.day, "what": what }));
                    }
                });
            }
            return;
        }
        if !claim(&clock) {
            return;
        }
        log("nada en curso: pasada del modo vacaciones");
        run_night(true)
    };
    if crate::features::telegram::token().is_some()
        && let Err(e) = crate::features::telegram::send(&format!("Tablero: {text}"), None, &json!({ "role": "orchestrator" }))
    {
        log(&format!("no se pudo avisar por Telegram: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::fresh;

    #[test]
    fn the_day_report_goes_out_at_eight_in_the_evening_unless_another_time_is_set() {
        let d: Doc = serde_json::from_value(json!({ "config": {} })).unwrap();
        assert_eq!(report_min(&d), 20 * 60);
        let d: Doc = serde_json::from_value(json!({ "config": { "vacationReportTime": "08:30" } })).unwrap();
        assert_eq!(report_min(&d), 8 * 60 + 30);
        let d: Doc = serde_json::from_value(json!({ "config": { "vacationReportTime": "25:00" } })).unwrap();
        assert_eq!(report_min(&d), 20 * 60);
    }

    #[test]
    fn the_day_report_counts_only_automatic_work_since_the_last_one_without_ticket_keys() {
        let d: Doc = serde_json::from_value(json!({
            "tasks": {
                "A-1": { "key": "A-1", "title": "Arreglar el pago", "approvedVia": "yolo", "sentAt": "2026-12-22T10:00:00Z", "history": [{ "type": "done", "text": "Hecho y probado", "at": "2026-12-22T12:00:00Z" }] },
                "A-2": { "key": "A-2", "title": "Cambiar textos", "approvedVia": "board", "sentAt": "2026-12-22T10:00:00Z", "history": [{ "type": "partial", "text": "Falta el diseño", "at": "2026-12-22T12:00:00Z" }] },
                "A-3": { "key": "A-3", "title": "Viejo", "approvedVia": "yolo", "sentAt": "2026-12-20T10:00:00Z" }
            },
            "sentry": { "s1": { "title": "TypeError", "approvedVia": "yolo", "at": "2026-12-22T11:00:00Z" }, "s2": { "approvedVia": "board", "at": "2026-12-22T11:00:00Z" } },
            "followUps": [{ "errors": [{ "title": "500 en login", "approvedVia": "yolo", "decidedAt": "2026-12-22T11:00:00Z" }] }]
        })).unwrap();
        let since = crate::core::time::parse("2026-12-21T17:00:00Z").unwrap();
        let f = day_facts(&d, since);
        assert_eq!(f.sent, vec!["Arreglar el pago"]);
        assert_eq!(f.done, vec!["Arreglar el pago — Hecho y probado"]);
        assert_eq!(f.partial, vec!["Cambiar textos — Falta el diseño"]);
        assert_eq!(f.errors.len(), 2);
        let text = day_report(&d, since);
        assert!(text.contains("- 1 terminadas.") && text.contains("- 2 errores a la sesión de errores."), "{text}");
        assert!(!text.contains("A-1") && !text.contains("A-3"), "{text}");
        let prompt = report_prompt(&f);
        assert!(prompt.contains("Arreglar el pago — Hecho y probado") && !prompt.contains("A-1"), "{prompt}");
        assert!(day_report(&Doc::new(), since).contains("Nada automático"));
    }

    #[test]
    fn nothing_goes_up_while_a_task_a_session_or_a_recheck_is_still_going() {
        let _g = fresh();
        let now = crate::core::time::parse("2026-12-31T02:00:00Z").unwrap();
        let areas = [json!({ "id": "pay", "name": "Pagos", "conversation": "c1" }), json!({ "id": "chat", "name": "Chat", "conversation": "c2" }), json!({ "id": "x", "name": "Otro proyecto", "conversation": "c3", "project": "otro" })];
        let doc = |v: Value| -> Doc { serde_json::from_value(v).unwrap() };
        let quiet = json!({ "conversation": "c1", "status": "idle", "background": false, "subagents": 0, "statusSince": "2026-12-31T01:00:00Z" });
        let other = json!({ "conversation": "c3", "status": "busy" });
        let done = doc(json!({ "tasks": { "A-1": { "status": "done" }, "A-2": { "status": "partial" } } }));
        assert!(in_progress(&done, &areas, Some(&[quiet.clone(), other]), now).is_empty());
        for status in ["approved", "sent", "question"] {
            assert_eq!(in_progress(&doc(json!({ "tasks": { "A-1": { "status": status } } })), &areas, Some(&[]), now), ["1 tarea abierta"]);
        }
        let mut serving = quiet.clone();
        serving["background"] = json!(true);
        serving["onlyServers"] = json!(true);
        assert!(in_progress(&done, &areas, Some(&[serving]), now).is_empty());
        for (k, v) in [("status", json!("busy")), ("background", json!(true)), ("subagents", json!(1)), ("statusSince", json!("2026-12-31T01:50:00Z"))] {
            let mut s = quiet.clone();
            s[k] = v;
            assert_eq!(in_progress(&done, &areas, Some(&[s]), now), ["Pagos"], "{k}");
        }
        assert_eq!(in_progress(&doc(json!({ "working": { "chat": { "what": "repaso" } } })), &areas, Some(&[quiet]), now), ["Chat"]);
        assert!(!in_progress(&done, &areas, None, now).is_empty());
    }

    #[test]
    fn a_work_session_of_any_project_counts_as_busy_and_a_session_that_is_not_an_area_does_not() {
        let now = crate::core::time::parse("2026-12-31T18:30:00Z").unwrap();
        let areas = [json!({ "id": "x", "conversation": "c1", "project": "otro" }), json!({ "id": "closed" })];
        let s = |c: &str, status: &str, since: &str| json!({ "conversation": c, "status": status, "background": false, "subagents": 0, "statusSince": since });
        let old = "2026-12-31T18:00:00Z";
        assert!(any_session_busy(&areas, Some(&[s("c1", "busy", old)]), now));
        assert!(any_session_busy(&areas, Some(&[s("c1", "idle", "2026-12-31T18:20:00Z")]), now));
        assert!(!any_session_busy(&areas, Some(&[s("c1", "idle", old), s("board", "busy", old)]), now));
        assert!(any_session_busy(&areas, None, now));
    }

    #[test]
    fn a_session_of_another_agent_is_busy_by_what_its_screen_shows_because_it_has_no_status() {
        let now = crate::core::time::parse("2027-01-01T02:00:00Z").unwrap();
        let areas = [json!({ "id": "other", "name": "Otra", "conversation": "c1" })];
        let s = |activity: Value| json!({ "conversation": "c1", "status": null, "statusSince": null, "background": false, "subagents": 0, "activity": activity });
        for (activity, going) in [(json!("idle"), false), (json!("busy"), true), (json!("waiting"), true), (Value::Null, true)] {
            assert_eq!(any_session_busy(&areas, Some(&[s(activity.clone())]), now), going, "{activity}");
            assert_eq!(!in_progress(&Doc::new(), &areas, Some(&[s(activity.clone())]), now).is_empty(), going, "{activity}");
        }
    }

    #[test]
    fn a_night_that_never_gets_quiet_is_given_up_once_at_six() {
        let c = |min| clock("2026-12-31", min);
        assert!(!gave_up(true, true, &c(5 * 60 + 59), None, Some("2026-12-31")));
        assert!(gave_up(true, true, &c(6 * 60), None, Some("2026-12-31")));
        assert!(!gave_up(true, true, &c(6 * 60), Some("2026-12-31"), Some("2026-12-31")));
        assert!(!gave_up(true, true, &c(6 * 60), None, Some("2026-12-30")));
        assert!(!gave_up(false, true, &c(6 * 60), None, Some("2026-12-31")));
    }

    fn clock(day: &str, min: u32) -> Clock {
        Clock { weekday: "Mon", weekend: false, hour: min / 60, minute: min % 60, min, day: day.into() }
    }

    #[test]
    fn the_night_run_is_due_once_per_night_from_three_in_madrid_and_only_on_the_primary() {
        assert!(!due(true, true, &clock("2026-12-23", 2 * 60 + 59), None));
        assert!(due(true, true, &clock("2026-12-23", 3 * 60), None));
        assert!(due(true, true, &clock("2026-12-23", 5 * 60 + 59), Some("2026-12-22")));
        assert!(!due(true, true, &clock("2026-12-23", 6 * 60), None));
        assert!(!due(true, true, &clock("2026-12-23", 3 * 60 + 5), Some("2026-12-23")));
        assert!(!due(true, false, &clock("2026-12-23", 3 * 60), None));
        assert!(!due(false, true, &clock("2026-12-23", 3 * 60), None));
        let at = crate::core::time::madrid_ms("2026-12-23", 3, 0).unwrap();
        assert_eq!(crate::core::time::madrid(at).min, RUN_AT_MIN);
        assert_eq!(crate::core::time::madrid(at - 60_000).min, 2 * 60 + 59);
    }

    #[test]
    fn claiming_the_night_stores_the_day_so_a_restart_does_not_repeat_it() {
        let _g = fresh();
        let c = clock("2026-12-23", 3 * 60 + 1);
        assert!(!claim(&c));
        mutate(|d| d.insert("config".into(), json!({ "vacation": true })));
        assert!(claim(&c));
        assert!(!claim(&c));
        assert_eq!(last_run(&load()).as_deref(), Some("2026-12-23"));
        assert!(!due(true, true, &c, last_run(&load()).as_deref()));
        assert!(due(true, true, &clock("2026-12-24", 3 * 60), last_run(&load()).as_deref()));
    }

    #[test]
    fn vacation_turns_yolo_back_on_and_leaves_it_alone_otherwise() {
        let _g = fresh();
        mutate(|d| d.insert("config".into(), json!({ "yolo": false })));
        assert!(!keep_yolo_on());
        assert_eq!(load()["config"]["yolo"], json!(false));
        mutate(|d| d.insert("config".into(), json!({ "vacation": true, "yolo": false, "yoloStartAt": "2026-12-30T08:00:00.000Z" })));
        assert!(keep_yolo_on());
        let c = load()["config"].clone();
        assert_eq!(c["yolo"], json!(true));
        assert!(c["yoloAt"].is_string());
        assert!(c.get("yoloStartAt").is_none());
        assert!(!keep_yolo_on());
    }

    fn sh(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn a_repo_has_changes_when_it_has_uncommitted_files_or_develop_commits_not_in_production() {
        let _g = fresh();
        let base = std::env::temp_dir().join(format!("nutria-vacation-{}-{}", std::process::id(), crate::core::time::now_ms()));
        let remote = base.join("remote.git");
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&base, &["init", "--quiet", "--bare", "remote.git"]);
        sh(&repo, &["init", "--quiet", "-b", "master"]);
        sh(&repo, &["remote", "add", "origin", &remote.to_string_lossy()]);
        std::fs::write(repo.join("a.txt"), "1").unwrap();
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "--quiet", "-m", "one"]);
        sh(&repo, &["branch", "develop"]);
        sh(&repo, &["push", "--quiet", "origin", "master", "develop"]);
        assert_eq!(pending_changes(&repo, "develop", None, true).unwrap(), None);
        std::fs::write(repo.join("b.txt"), "2").unwrap();
        assert_eq!(pending_changes(&repo, "develop", None, false).unwrap().as_deref(), Some("1 ficheros sin commitear"));
        sh(&repo, &["checkout", "--quiet", "develop"]);
        sh(&repo, &["add", "."]);
        sh(&repo, &["commit", "--quiet", "-m", "two"]);
        assert_eq!(pending_changes(&repo, "develop", None, false).unwrap().as_deref(), Some("1 commits de develop sin subir a producción"));
        sh(&repo, &["push", "--quiet", "origin", "develop"]);
        sh(&repo, &["checkout", "--quiet", "master"]);
        sh(&repo, &["merge", "--quiet", "--ff-only", "develop"]);
        sh(&repo, &["push", "--quiet", "origin", "master"]);
        assert_eq!(pending_changes(&repo, "develop", None, true).unwrap(), None);
        assert_eq!(pending_changes(&repo, "develop", Some("main"), false).unwrap_err(), "no encuentro la rama de producción");
        assert!(pending_changes(&base, "develop", None, false).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
