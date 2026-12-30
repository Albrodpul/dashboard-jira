use crate::core::json::truthy;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

pub static CLUSTER: LazyLock<Option<Value>> = LazyLock::new(|| crate::core::config::cluster().cloned());
pub static STATE_FILE: LazyLock<PathBuf> = LazyLock::new(|| crate::core::data::DATA_DIR.join("cluster.json"));
const STALE_STATE_MS: i64 = 5 * 60_000;
pub static ST: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(read_state()));

pub fn st_get(key: &str) -> Value {
    ST.lock().unwrap_or_else(|p| p.into_inner()).get(key).cloned().unwrap_or(Value::Null)
}

pub fn st_set(key: &str, value: Value) {
    let mut st = ST.lock().unwrap_or_else(|p| p.into_inner());
    if !st.is_object() {
        *st = json!({});
    }
    st[key] = value;
}

pub fn cluster_field(key: &str) -> Option<String> {
    CLUSTER.as_ref().and_then(|c| c.get(key)).filter(|v| truthy(Some(v))).and_then(Value::as_str).map(str::to_string)
}

pub fn elapsed(iso: &str) -> i64 {
    match crate::core::time::parse(iso) {
        Some(t) => crate::core::time::now_ms() - t,
        None => i64::MIN,
    }
}

fn saved_state() -> Option<Value> {
    for _ in 0..5 {
        match std::fs::read_to_string(&*STATE_FILE) {
            Ok(t) => {
                if let Some(v) = crate::core::json::parse(&t).filter(Value::is_object) {
                    return Some(v);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(_) => {}
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    None
}

fn is_stale(s: &Value) -> bool {
    s.get("savedAt").filter(|v| truthy(Some(v))).and_then(Value::as_str).is_some_and(|a| elapsed(a) > STALE_STATE_MS)
}

pub fn read_state() -> Value {
    let s = saved_state();
    let now = crate::core::time::now();
    if CLUSTER.is_none() {
        return s.filter(|v| truthy(Some(v))).unwrap_or_else(|| json!({ "role": "primary", "since": now }));
    }
    let Some(s) = s.filter(|v| truthy(Some(v))) else { return json!({ "role": "follower", "since": now }) };
    if s.get("role").and_then(Value::as_str) == Some("primary") && is_stale(&s) {
        let mut out = s.clone();
        out["role"] = json!("follower");
        out["since"] = json!(now);
        out["manual"] = json!(false);
        out["pendingPull"] = Value::Null;
        out["wokeStale"] = json!(true);
        return out;
    }
    s
}

pub fn save() {
    let text = {
        let mut st = ST.lock().unwrap_or_else(|p| p.into_inner());
        if !st.is_object() {
            *st = json!({});
        }
        st["savedAt"] = json!(crate::core::time::now());
        crate::core::json::stringify_pretty(&st, 1)
    };
    let next = STATE_FILE.with_extension(format!("json.{}.tmp", std::process::id()));
    if std::fs::write(&next, text).is_ok() {
        let _ = std::fs::rename(&next, &*STATE_FILE);
    }
}

pub fn log(message: &str) {
    crate::core::logfile::append_log(&crate::core::data::DATA_DIR.join("cluster.log"), &format!("[{}] {message}\n", crate::core::time::now()));
}

pub fn is_primary() -> bool {
    CLUSTER.is_none() || st_get("role").as_str() == Some("primary")
}

pub fn primary_now() -> bool {
    CLUSTER.is_none() || read_state().get("role").and_then(Value::as_str) == Some("primary")
}

/// Whether this machine may keep its sessions open. Closing them cuts work in progress, so it takes
/// a saved "follower" or the other machine saying it leads; an old mark with nobody answering is not enough.
pub fn host_may_run() -> bool {
    CLUSTER.is_none() || saved_state().is_some_and(|s| may_run(&s, &|| crate::cluster::peer::peer_get("/api/cluster", Some(5000))))
}

pub fn may_run(state: &Value, peer: &dyn Fn() -> Option<Value>) -> bool {
    let leads = state.get("role").and_then(Value::as_str) == Some("primary");
    if leads && !is_stale(state) {
        return true;
    }
    if !leads && !truthy(state.get("wokeStale")) {
        return false;
    }
    peer().and_then(|p| p.get("role").and_then(Value::as_str).map(|r| r == "primary")) != Some(true)
}

#[cfg(test)]
mod host_tests {
    use super::*;

    #[test]
    fn sessions_close_only_when_this_machine_follows_or_the_other_one_leads() {
        let old = "2026-01-01T00:00:00.000Z";
        let run = |state: Value, peer: Option<&str>| may_run(&state, &|| peer.map(|r| json!({ "role": r })));
        let fresh = json!({ "role": "primary", "savedAt": crate::core::time::now(), "wokeStale": true });
        assert!(run(fresh.clone(), None) && run(fresh, Some("primary")));
        for stale in [json!({ "role": "primary", "savedAt": old }), json!({ "role": "follower", "wokeStale": true })] {
            assert!(run(stale.clone(), Some("follower")));
            assert!(run(stale.clone(), None));
            assert!(!run(stale, Some("primary")));
        }
        assert!(!run(json!({ "role": "follower" }), None));
        assert!(!run(json!({ "role": "follower" }), Some("follower")));
    }

    #[test]
    fn a_reader_never_finds_the_mark_half_written() {
        let _g = crate::testkit::fresh();
        save();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = stop.clone();
        let writer = std::thread::spawn(move || while !seen.load(std::sync::atomic::Ordering::SeqCst) { save() });
        let broken = (0..3000).filter(|_| std::fs::read_to_string(&*STATE_FILE).ok().and_then(|t| crate::core::json::parse(&t)).is_none()).count();
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        writer.join().unwrap();
        assert_eq!(broken, 0);
    }
}

pub fn info() -> Value {
    let primary = is_primary();
    let st = ST.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let or_null = |k: &str| st.get(k).filter(|v| truthy(Some(v))).cloned().unwrap_or(Value::Null);
    let cluster_value = |k: &str| CLUSTER.as_ref().map(|c| c.get(k).cloned().unwrap_or(Value::Null)).unwrap_or(Value::Null);
    let label = CLUSTER.as_ref().map(|c| c.get("label").filter(|v| truthy(Some(v))).cloned().unwrap_or(Value::Null)).unwrap_or(Value::Null);
    let mac_power = if cfg!(target_os = "macos") { crate::features::mac_power::status() } else { or_null("peerMacPower") };
    json!({
        "label": label,
        "role": if primary { "primary" } else { "follower" },
        "since": st.get("since").cloned().unwrap_or(Value::Null),
        "manual": primary && truthy(st.get("manual")),
        "lastSnapshot": or_null("lastSnapshot"),
        "lastTranscripts": or_null("lastTranscripts"),
        "pendingPull": or_null("pendingPull"),
        "host": crate::core::platform::hostname(),
        "sshUser": crate::core::platform::username(),
        "self": cluster_value("self"),
        "peer": cluster_value("peer"),
        "claudeToken": crate::features::claude_token::token_status(),
        "macPower": mac_power,
    })
}
