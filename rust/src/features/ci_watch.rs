use crate::core::data::{load, mutate};
use crate::core::json::truthy;
use crate::core::time::{now_ms, parse};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

const WINDOW_MS: i64 = 6 * 3600 * 1000;
const KEEP: usize = 300;
const FAILED: [&str; 3] = ["failure", "timed_out", "startup_failure"];
static RUNNING: AtomicBool = AtomicBool::new(false);

fn gh(args: &[String]) -> Option<Value> {
    let mut cmd = crate::core::platform::cmd("gh");
    cmd.args(args);
    let out = crate::features::devservers::run_with_timeout(&mut cmd, None, 30000).ok()?;
    if !out.status.success() {
        return None;
    }
    crate::core::json::parse(&String::from_utf8_lossy(&out.stdout))
}

fn id_text(v: &Value) -> String {
    match v {
        Value::String(x) => x.clone(),
        other => other.to_string(),
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

pub fn failed_runs(runs: &[Value], now: i64, notified: &[String]) -> Vec<Value> {
    let at = |r: &Value| parse(s(r, "created_at")).unwrap_or(0);
    runs.iter()
        .filter(|r| s(r, "status") == "completed" && FAILED.contains(&s(r, "conclusion")))
        .filter(|r| now - at(r) < WINDOW_MS)
        .filter(|r| !notified.iter().any(|n| *n == r.get("id").map(id_text).unwrap_or_default()))
        .filter(|r| {
            !runs.iter().any(|o| {
                o.get("workflow_id") == r.get("workflow_id") && s(o, "head_branch") == s(r, "head_branch") && at(o) > at(r) && s(o, "conclusion") == "success"
            })
        })
        .cloned()
        .collect()
}

pub fn pushed_in(text: &str, sha: &str) -> bool {
    sha.len() >= 7 && text.contains(&format!("..{}", &sha[..7]))
}

fn conversations() -> Vec<(String, Value, bool)> {
    let r = crate::sessions::registry::load_routes();
    let mut out = Vec::new();
    for (id, a) in r.get("areas").and_then(Value::as_object).into_iter().flatten() {
        if let Some(c) = a.get("conversation").and_then(Value::as_str) {
            let gemini = s(a, "agent") == crate::agents::antigravity::ID;
            out.push((c.to_string(), json!({ "area": id, "project": a.get("project").cloned().unwrap_or(Value::Null) }), gemini));
        }
    }
    for role in ["orchestrator", "reporter", "followUp", "board"] {
        if let Some(c) = r.get(role).and_then(|x| x.get("conversation")).and_then(Value::as_str) {
            out.push((c.to_string(), json!({ "role": role }), false));
        }
    }
    out
}

fn recent_text(conversation: &str, gemini: bool, since: i64) -> Option<String> {
    let file = if gemini { crate::agents::antigravity::conversations_dir().join(format!("{conversation}.db")) } else { crate::sessions::registry::transcript_of(conversation)? };
    let modified = std::fs::metadata(&file).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64;
    if modified < since {
        return None;
    }
    let bytes = std::fs::read(&file).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn pusher(sha: &str, since: i64) -> Option<Value> {
    conversations().into_iter().find_map(|(c, who, gemini)| recent_text(&c, gemini, since).filter(|t| pushed_in(t, sha)).map(|_| who))
}

fn failed_jobs(repo: &str, run: &str) -> Vec<String> {
    gh(&["api".into(), format!("repos/{repo}/actions/runs/{run}/jobs?per_page=50")])
        .and_then(|v| v.get("jobs").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter(|j| FAILED.contains(&s(j, "conclusion")))
        .map(|j| s(j, "name").to_string())
        .collect()
}

pub fn notice(repo: &str, r: &Value, jobs: &[String]) -> String {
    let sha = s(r, "head_sha");
    let id = r.get("id").map(id_text).unwrap_or_default();
    let jobs = if jobs.is_empty() { String::new() } else { format!(" (falla: {})", jobs.join(", ")) };
    format!(
        "Aviso del tablero: ha fallado «{}» en GitHub Actions con el commit {} que subiste a {} de {repo}{jobs}: {}. Mira el fallo con `gh run view {id} --repo {repo} --log-failed` y arréglalo si es de tu cambio. Si no lo es o no puedes arreglarlo, dilo con board.js question.",
        s(r, "name"),
        &sha[..sha.len().min(7)],
        s(r, "head_branch"),
        s(r, "html_url")
    )
}

pub fn tick() {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            RUNNING.store(false, Ordering::SeqCst);
        }
    }
    let _release = Release;
    if !crate::cluster::cluster::is_primary() {
        return;
    }
    let now = now_ms();
    let notified: Vec<String> = load().get("ciNotified").and_then(Value::as_array).map(|a| a.iter().map(id_text).collect()).unwrap_or_default();
    let mut done: Vec<String> = Vec::new();
    for (repo, _) in crate::features::github::repos() {
        let Some(v) = gh(&["api".into(), format!("repos/{repo}/actions/runs?event=push&per_page=30")]) else { continue };
        let runs = v.get("workflow_runs").and_then(Value::as_array).cloned().unwrap_or_default();
        for r in failed_runs(&runs, now, &notified) {
            let id = r.get("id").map(id_text).unwrap_or_default();
            done.push(id.clone());
            let since = parse(s(&r, "created_at")).unwrap_or(now) - 3 * 3600 * 1000;
            let Some(who) = pusher(s(&r, "head_sha"), since) else { continue };
            let text = notice(&repo, &r, &failed_jobs(&repo, &id));
            if let Some(role) = who.get("role").and_then(Value::as_str) {
                crate::commands::relay::add_for_role_via(role, &text, "notice");
            } else if truthy(who.get("area")) {
                crate::commands::relay::add(&json!({ "id": who["area"], "project": who["project"] }), &text, "notice");
            }
            crate::features::mailman::kick();
        }
    }
    if done.is_empty() {
        return;
    }
    mutate(|d| {
        let mut list: Vec<Value> = d.get("ciNotified").and_then(Value::as_array).cloned().unwrap_or_default();
        list.extend(done.into_iter().map(Value::String));
        let skip = list.len().saturating_sub(KEEP);
        d.insert("ciNotified".into(), Value::Array(list.into_iter().skip(skip).collect()));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: u64, workflow: u64, branch: &str, conclusion: &str, at: &str) -> Value {
        json!({ "id": id, "workflow_id": workflow, "head_branch": branch, "status": "completed", "conclusion": conclusion, "created_at": at, "head_sha": "abcdef1234567890", "name": "Tests", "html_url": "https://x/runs/1" })
    }

    #[test]
    fn a_failed_push_run_is_reported_once_and_not_after_a_later_green_run() {
        let now = parse("2026-12-21T12:00:00Z").unwrap();
        let runs = vec![run(1, 7, "develop", "failure", "2026-12-21T11:00:00Z"), run(2, 8, "develop", "failure", "2026-12-21T11:10:00Z"), run(3, 8, "develop", "success", "2026-12-21T11:30:00Z"), run(4, 7, "master", "cancelled", "2026-12-21T11:40:00Z"), run(5, 9, "develop", "failure", "2026-12-20T01:00:00Z")];
        let ids = |v: Vec<Value>| v.iter().map(|r| r["id"].as_u64().unwrap()).collect::<Vec<_>>();
        assert_eq!(ids(failed_runs(&runs, now, &[])), vec![1]);
        assert_eq!(ids(failed_runs(&runs, now, &["1".into()])), Vec::<u64>::new());
    }

    #[test]
    fn the_session_that_pushed_is_known_by_the_git_push_output_in_its_conversation() {
        let out = "To github.com:o/landing-page.git\n   1234567..abcdef1  develop -> develop";
        assert!(pushed_in(out, "abcdef1234567890"));
        assert!(!pushed_in("commit abcdef1 created", "abcdef1234567890"));
        assert!(!pushed_in(out, "abc"));
        let text = notice("o/landing-page", &run(42, 7, "develop", "failure", "2026-12-21T11:00:00Z"), &["test".into()]);
        assert!(text.starts_with("Aviso del tablero: ha fallado «Tests»"));
        assert!(text.contains("abcdef1") && text.contains("gh run view 42 --repo o/landing-page --log-failed") && text.contains("(falla: test)"));
    }
}
