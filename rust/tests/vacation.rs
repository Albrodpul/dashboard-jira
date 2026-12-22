use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use tower::core::data::{load, mutate};
use tower::features::{mailman, vacation};
use tower::server::routes::tasks;

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "--quiet", "-b", "master"]);
    std::fs::write(dir.join("a.txt"), "1").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", "one"]);
    git(dir, &["branch", "develop"]);
}

#[test]
fn the_night_run_deploys_only_what_changed_with_a_vacation_approval_and_sends_done_tasks_to_review() {
    let sb = tower::testkit::sandbox_with(json!({ "deployProjects": ["web", "api"] }));
    let _guard = tower::testkit::fresh();
    unsafe {
        for k in ["JIRA_SITE", "JIRA_EMAIL", "JIRA_TOKEN"] {
            std::env::remove_var(k);
        }
    }
    mailman::test_hooks::set_env(Some(mailman::Env { primary: Arc::new(|| false), ..mailman::Env::stub() }));
    let routes = json!({ "areas": { "pay": { "title": "Pagos", "epics": {} }, "deploy": { "title": "Subir a producción", "epics": {} } } });
    std::fs::write(sb.data.join("sessions.json"), tower::core::json::stringify(&routes)).unwrap();
    let web = sb.root.join("web");
    let api = sb.root.join("api");
    let _ = std::fs::remove_dir_all(&web);
    let _ = std::fs::remove_dir_all(&api);
    repo(&web);
    repo(&api);
    std::fs::write(web.join("b.txt"), "2").unwrap();
    mutate(|d| {
        d.insert("config".into(), json!({ "vacation": true }));
        d.insert("deployments".into(), json!([]));
        d.insert(
            "tasks".into(),
            json!({
                "WEB-1": { "key": "WEB-1", "title": "Hecha", "status": "done", "area": "pay" },
                "WEB-2": { "key": "WEB-2", "title": "Revisada", "status": "done", "area": "pay", "reviewedAt": "2026-12-20T10:00:00.000Z" },
                "WEB-3": { "key": "WEB-3", "title": "En curso", "status": "sent", "area": "pay" },
                "TEST-1": { "key": "TEST-1", "title": "A mano", "status": "done", "source": "manual" }
            }),
        );
    });

    let text = vacation::run_night(false);

    let d = load();
    let deployments = d["deployments"].as_array().unwrap();
    assert_eq!(deployments.len(), 1, "{text}");
    let x = &deployments[0];
    assert_eq!(x["projects"], json!(["web"]));
    assert_eq!(x["environment"], json!("both"));
    assert_eq!(x["version"], json!("z"));
    assert_eq!(x["area"], json!("deploy"));
    assert_eq!(x["approvedVia"], json!("vacation"));
    assert_eq!(x["status"], json!("approved"));
    assert!(text.contains("a develop y producción (versión Z): web."), "{text}");
    assert!(text.contains("No se pudieron pasar: WEB-1 ("), "{text}");
    assert!(!text.contains("WEB-2") && !text.contains("WEB-3") && !text.contains("TEST-1"), "{text}");

    let jobs = mailman::collect(&d, None);
    assert!(jobs.iter().any(|j| j["kind"] == json!("deployment") && j["ids"] == json!([x["id"].clone()])), "{jobs:?}");
    let message = mailman::compose_deployment(&d, x, "E1");
    assert!(message.contains("con el modo vacaciones del tablero"), "{message}");
    assert!(message.contains("al encender el modo vacaciones"), "{message}");

    let again = vacation::run_night(false);
    assert!(again.contains("ya hay un despliegue esperando envío"), "{again}");
    assert_eq!(load()["deployments"].as_array().unwrap().len(), 1);

    std::fs::remove_file(web.join("b.txt")).unwrap();
    mutate(|d| {
        d.insert("deployments".into(), json!([]));
        d.insert("tasks".into(), json!({}));
    });
    let quiet = vacation::run_night(false);
    assert!(quiet.contains("Nada que desplegar"), "{quiet}");
    assert!(quiet.contains("Ninguna tarea hecha por pasar a revisión"), "{quiet}");
    assert!(load()["deployments"].as_array().unwrap().is_empty());
    assert!(tasks::review_job_state()["finishedAt"].is_string());
}

#[test]
fn turning_vacation_on_turns_yolo_on_and_turning_it_off_leaves_yolo_alone() {
    tower::testkit::sandbox_with(json!({ "deployProjects": ["web", "api"] }));
    let _guard = tower::testkit::fresh();
    mutate(|d| d.insert("config".into(), json!({ "yolo": false, "yoloStartAt": "2026-12-30T08:00:00.000Z" })));
    assert_eq!(tasks::handle_config(&json!({ "vacation": true })).code, 200);
    let c = load()["config"].clone();
    assert_eq!(c["vacation"], json!(true));
    assert!(c["vacationAt"].is_string());
    assert_eq!(c["yolo"], json!(true));
    assert!(c.get("yoloStartAt").is_none());
    assert_eq!(tasks::handle_config(&json!({ "vacation": false })).code, 200);
    let c = load()["config"].clone();
    assert_eq!(c["vacation"], json!(false));
    assert_eq!(c["yolo"], json!(true));
    assert!(tower::core::data::HUMAN_APPROVALS.contains(&"vacation"));
    assert!(tower::core::data::DEPLOY_APPROVALS.contains(&"vacation"));
}
