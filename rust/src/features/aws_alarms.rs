use std::collections::HashMap;

use serde_json::{Value, json};

use crate::core::data::{Doc, mutate, now};

const DEFAULT_REGION: &str = "us-east-1";

pub struct Settings {
    pub region: String,
    pub prefixes: Vec<String>,
}

pub fn settings() -> Option<Settings> {
    let c = crate::core::config::common("awsAlarms")?;
    let prefixes: Vec<String> = c.get("prefixes").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).map(String::from).collect()).unwrap_or_default();
    if prefixes.is_empty() {
        return None;
    }
    let region = c.get("region").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_REGION).to_string();
    Some(Settings { region, prefixes })
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn stamp(v: Option<&Value>) -> String {
    match v {
        Some(Value::Number(n)) => n.as_f64().map(|secs| crate::core::time::iso((secs * 1000.0) as i64)).unwrap_or_default(),
        Some(Value::String(t)) => crate::core::time::parse(t).map(crate::core::time::iso).unwrap_or_else(|| t.clone()),
        _ => String::new(),
    }
}

pub fn parse_alarms(text: &str) -> Result<Vec<Value>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for kind in ["MetricAlarms", "CompositeAlarms"] {
        for a in v.get(kind).and_then(Value::as_array).cloned().unwrap_or_default() {
            out.push(json!({
                "name": s(&a, "AlarmName"),
                "state": s(&a, "StateValue"),
                "reason": s(&a, "StateReason"),
                "since": stamp(a.get("StateTransitionedTimestamp").or(a.get("StateUpdatedTimestamp"))),
                "actions": a.get("ActionsEnabled").and_then(Value::as_bool).unwrap_or(true),
            }));
        }
    }
    Ok(out)
}

pub fn transitions(prev: &[Value], current: &[Value]) -> Vec<Value> {
    let before: HashMap<String, (String, String)> = prev.iter().map(|a| (s(a, "name"), (s(a, "state"), s(a, "since")))).collect();
    let mut out = Vec::new();
    for a in current.iter().filter(|a| a.get("actions").and_then(Value::as_bool).unwrap_or(true)) {
        let old = before.get(&s(a, "name"));
        let old_state = old.map(|o| o.0.as_str());
        match s(a, "state").as_str() {
            "ALARM" if old_state != Some("ALARM") => out.push(a.clone()),
            "OK" if old_state == Some("ALARM") => out.push(a.clone()),
            "OK" if old.is_some_and(|o| !o.1.is_empty() && o.1 != s(a, "since")) => {
                let mut blip = a.clone();
                blip["blip"] = Value::Bool(true);
                blip["after"] = Value::from(old.map(|o| o.1.clone()).unwrap_or_default());
                out.push(blip);
            }
            _ => {}
        }
    }
    out
}

pub fn went_to_alarm(history: &str) -> bool {
    serde_json::from_str::<Value>(history).ok().and_then(|v| v.get("AlarmHistoryItems").and_then(Value::as_array).cloned()).unwrap_or_default().iter().any(|i| s(i, "HistorySummary").ends_with("to ALARM"))
}

fn blipped(cfg: &Settings, a: &Value) -> bool {
    let mut cmd = crate::core::platform::cmd("aws");
    cmd.args(["cloudwatch", "describe-alarm-history", "--region", &cfg.region, "--alarm-name", &s(a, "name"), "--history-item-type", "StateUpdate", "--start-date", &s(a, "after"), "--output", "json"]);
    match crate::features::devservers::run_with_timeout(&mut cmd, None, 60000) {
        Ok(out) if out.status.success() => went_to_alarm(&String::from_utf8_lossy(&out.stdout)),
        _ => false,
    }
}

fn fetch(cfg: &Settings) -> Result<Vec<Value>, String> {
    let mut all = Vec::new();
    for prefix in &cfg.prefixes {
        let mut cmd = crate::core::platform::cmd("aws");
        cmd.args(["cloudwatch", "describe-alarms", "--region", &cfg.region, "--alarm-name-prefix", prefix, "--alarm-types", "MetricAlarm", "CompositeAlarm", "--output", "json"]);
        let out = crate::features::devservers::run_with_timeout(&mut cmd, None, 60000).map_err(|e| e.to_string())?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().lines().next().unwrap_or("aws failed").chars().take(200).collect::<String>();
            return Err(err);
        }
        all.extend(parse_alarms(&String::from_utf8_lossy(&out.stdout))?);
    }
    all.sort_by_key(|a| s(a, "name"));
    all.dedup_by_key(|a| s(a, "name"));
    Ok(all)
}

fn push_text(a: &Value) -> String {
    if a.get("blip").and_then(Value::as_bool) == Some(true) {
        format!("Alarma de AWS: {} saltó y ya se ha recuperado", s(a, "name"))
    } else if s(a, "state") == "ALARM" {
        format!("Alarma de AWS: {}", s(a, "name"))
    } else {
        format!("Alarma de AWS resuelta: {}", s(a, "name"))
    }
}

pub fn record(result: Result<Vec<Value>, String>) -> Vec<Value> {
    mutate(|d| {
        let prev: Vec<Value> = d.get("awsAlarms").and_then(|w| w.get("alarms")).and_then(Value::as_array).cloned().unwrap_or_default();
        match result {
            Ok(alarms) => {
                let fresh = transitions(&prev, &alarms);
                d.insert("awsAlarms".into(), json!({ "alarms": alarms, "checkedAt": now() }));
                fresh
            }
            Err(e) => {
                d.insert("awsAlarms".into(), json!({ "alarms": prev, "checkedAt": now(), "error": e }));
                Vec::new()
            }
        }
    })
}

pub fn tick() {
    let Some(cfg) = settings() else { return };
    if !crate::cluster::cluster::is_primary() || !crate::core::hours::work_hours(None) {
        return;
    }
    for a in record(fetch(&cfg)) {
        if a.get("blip").and_then(Value::as_bool) == Some(true) && !blipped(&cfg, &a) {
            continue;
        }
        crate::server::push::send_push("alarms", true, Some(&push_text(&a)));
    }
}

pub fn for_page(d: &Doc) -> Value {
    if settings().is_none() {
        return Value::Null;
    }
    d.get("awsAlarms").cloned().unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alarm(name: &str, state: &str, actions: bool) -> Value {
        json!({ "name": name, "state": state, "actions": actions, "since": "t1" })
    }

    #[test]
    fn an_alarm_that_went_off_and_recovered_between_two_checks_is_caught_by_its_new_transition_time() {
        let prev = vec![alarm("a", "OK", true), alarm("b", "OK", true)];
        let mut moved = alarm("a", "OK", true);
        moved["since"] = json!("t2");
        let found = transitions(&prev, &[moved, alarm("b", "OK", true)]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["blip"], true);
        assert_eq!(found[0]["after"], "t1");
        assert!(went_to_alarm(r#"{"AlarmHistoryItems":[{"HistorySummary":"Alarm updated from ALARM to OK"},{"HistorySummary":"Alarm updated from OK to ALARM"}]}"#));
        assert!(!went_to_alarm(r#"{"AlarmHistoryItems":[{"HistorySummary":"Alarm updated from OK to INSUFFICIENT_DATA"}]}"#));
    }

    #[test]
    fn describe_alarms_output_is_read_into_name_state_reason_and_actions() {
        let text = r#"{"MetricAlarms":[{"AlarmName":"a-down","StateValue":"ALARM","StateReason":"Threshold crossed","StateUpdatedTimestamp":"2026-12-01T10:00:00Z","ActionsEnabled":false}],"CompositeAlarms":[{"AlarmName":"b","StateValue":"OK","StateTransitionedTimestamp":1796122162.906}]}"#;
        let list = parse_alarms(text).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["name"], "a-down");
        assert_eq!(list[0]["reason"], "Threshold crossed");
        assert_eq!(list[0]["actions"], false);
        assert_eq!(list[1]["actions"], true);
        assert_eq!(list[0]["since"], "2026-12-01T10:00:00.000Z");
        assert!(list[1]["since"].as_str().unwrap().starts_with("2026-12-01T"));
    }

    #[test]
    fn only_entering_alarm_and_coming_back_to_ok_are_announced_and_alarms_with_actions_off_never() {
        let prev = vec![alarm("a", "OK", true), alarm("b", "ALARM", true), alarm("c", "ALARM", true)];
        let now = vec![alarm("a", "ALARM", true), alarm("b", "ALARM", true), alarm("c", "OK", true), alarm("d", "ALARM", true), alarm("e", "ALARM", false), alarm("f", "INSUFFICIENT_DATA", true)];
        let names: Vec<String> = transitions(&prev, &now).iter().map(|a| s(a, "name")).collect();
        assert_eq!(names, vec!["a", "c", "d"]);
    }
}
