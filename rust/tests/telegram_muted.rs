use serde_json::{Value, json};
use std::fs;
use std::process::Command;
use tower::core::data::{load, mutate};

const ORCHESTRATOR: &str = "99999999-2222-4333-8444-555555555555";

fn cli(args: &[&str]) -> (i32, String) {
    let r = Command::new(env!("CARGO_BIN_EXE_tower")).args(args).env("CLAUDE_CODE_SESSION_ID", ORCHESTRATOR).env("ALL_PROXY", "http://127.0.0.1:9").env("HTTPS_PROXY", "http://127.0.0.1:9").output().unwrap();
    (r.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&r.stdout), String::from_utf8_lossy(&r.stderr)))
}

fn relays() -> Vec<Value> {
    load().get("relays").and_then(Value::as_array).cloned().unwrap_or_default()
}

#[test]
fn a_muted_project_tells_nothing_on_telegram_and_keeps_its_notices_on_the_board_while_the_others_go_on() {
    tower::testkit::sandbox_with(json!({}));
    let _g = tower::testkit::fresh();
    let sb = tower::testkit::sandbox();
    fs::write(sb.workspace.join("sessions.js"), "").unwrap();
    fs::write(sb.workspace.join(".env"), "TELEGRAM_BOT_TOKEN=0:fake\n").unwrap();
    let main = tower::core::config::main_project().id.clone();
    let routes = json!({ "orchestrator": { "conversation": ORCHESTRATOR }, "areas": { "pay": { "title": "Pagos" }, "blog-s": { "title": "Blog", "project": "blog" } } });
    fs::write(sb.data.join("sessions.json"), routes.to_string()).unwrap();
    let task = |key: &str, project: &str, area: &str| json!({ "key": key, "title": key, "kind": "new", "status": "sent", "area": area, "project": project, "at": "2026-11-08T09:00:00.000Z" });
    mutate(|d| {
        d.insert("schema".into(), json!(tower::core::migrate::SCHEMA));
        d.insert("telegram".into(), json!({ "owner": { "chatId": 1, "name": "x" } }));
        d.insert("projectDefs".into(), json!({ "blog": { "id": "blog", "name": "Blog", "taskPrefix": "BLOG", "folder": "blog" } }));
        d.insert("tasks".into(), json!({ "BLOG-1": task("BLOG-1", "blog", "blog-s"), "WEB-1": task("WEB-1", &main, "pay") }));
    });
    let (code, out) = cli(&["telegram", "blog", "off"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(cli(&["telegram", "nope", "off"]).0, 1);

    assert_eq!(cli(&["partial", "BLOG-1", "Falta una foto"]).0, 0);
    assert_eq!(load()["tasks"]["BLOG-1"]["status"], "partial");
    assert!(relays().is_empty(), "{:?}", relays());
    let (code, out) = cli(&["tg", "--for", "blog-s", "hola"]);
    assert!(code == 1 && out.contains("no avisa"), "{out}");

    assert_eq!(cli(&["partial", "WEB-1", "Falta el diseño"]).0, 0);
    assert_eq!(relays().len(), 1);
    assert!(relays()[0]["text"].as_str().unwrap().contains("WEB-1"));

    assert_eq!(cli(&["telegram", "blog", "on"]).0, 0);
    mutate(|d| d["tasks"]["BLOG-1"]["status"] = json!("sent"));
    assert_eq!(cli(&["partial", "BLOG-1", "Falta una foto"]).0, 0);
    assert_eq!(relays().len(), 2);
}
