//! Waiting line for back test runs: one file per session, so nobody writes over another one.
use crate::sessions::test_turn::{budget, measure, running_passes, running_workers};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const SEEN_MS: i64 = 40_000;
const GRANT_MS: i64 = 4 * 60_000;
const STEP_MS: u64 = 5_000;
const LONGEST_MS: i64 = 3 * 3600_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Waiter {
    pub who: String,
    pub at: i64,
    pub seen: i64,
    pub granted: Option<i64>,
}

pub fn dir_in(data: &Path) -> PathBuf {
    data.join("test-queue")
}

fn file_of(dir: &Path, who: &str) -> PathBuf {
    dir.join(format!("{}.json", who.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>()))
}

fn save(dir: &Path, w: &Waiter) {
    let _ = std::fs::create_dir_all(dir);
    let file = file_of(dir, &w.who);
    let next = file.with_extension("tmp");
    if std::fs::write(&next, json!({ "who": w.who, "at": w.at, "seen": w.seen, "granted": w.granted }).to_string()).is_ok() {
        let _ = std::fs::rename(&next, &file);
    }
}

pub fn leave(dir: &Path, who: &str) {
    let _ = std::fs::remove_file(file_of(dir, who));
}

/// Who holds a turn now or is still waiting for one, first come first.
pub fn line(dir: &Path, now: i64) -> Vec<Waiter> {
    let mut out: Vec<Waiter> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|f| serde_json::from_str::<Value>(&std::fs::read_to_string(f.path()).ok()?).ok())
        .filter_map(|v| Some(Waiter { who: v["who"].as_str()?.into(), at: v["at"].as_i64()?, seen: v["seen"].as_i64()?, granted: v["granted"].as_i64() }))
        .filter(|w| match w.granted {
            Some(g) => now - g < GRANT_MS,
            None => now - w.seen < SEEN_MS,
        })
        .collect();
    out.sort_by(|a, b| (a.granted.is_none(), a.at, &a.who).cmp(&(b.granted.is_none(), b.at, &b.who)));
    out
}

/// Sessions ahead of `who`: none when it holds the turn or the line is empty.
pub fn ahead(dir: &Path, who: &str, now: i64) -> usize {
    let all = line(dir, now);
    all.iter().position(|w| w.who == who).unwrap_or(all.len())
}

pub fn holds_turn(dir: &Path, who: &str, now: i64) -> bool {
    line(dir, now).iter().any(|w| w.who == who && w.granted.is_some())
}

/// One look at the line: joins it or says it is still here, and takes the turn if it is first and there is room.
pub fn step(dir: &Path, who: &str, now: i64, room: &dyn Fn() -> bool) -> bool {
    let all = line(dir, now);
    let mut me = all.iter().find(|w| w.who == who).cloned().unwrap_or(Waiter { who: who.into(), at: now, seen: now, granted: None });
    if me.granted.is_some() {
        return true;
    }
    me.seen = now;
    save(dir, &me);
    if line(dir, now).first().is_some_and(|w| w.who == who) && room() {
        me.granted = Some(now);
        save(dir, &me);
        return true;
    }
    false
}

fn room() -> bool {
    let Some(load) = measure() else { return true };
    let list = crate::sessions::test_turn::processes();
    budget(&load, running_passes(Some(&list)), running_workers(&list) as f64, 0.0).is_ok()
}

pub fn wait(dir: &Path, who: &str) -> bool {
    let start = crate::core::time::now_ms();
    leave(dir, who);
    loop {
        let now = crate::core::time::now_ms();
        if step(dir, who, now, &room) {
            return true;
        }
        if now - start > LONGEST_MS {
            leave(dir, who);
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(STEP_MS));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("queue-{name}-{}-{}", std::process::id(), crate::core::time::now_ms()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn turns_go_in_order_of_arrival_and_one_at_a_time() {
        let d = fresh_dir("order");
        let (yes, no) = (|| true, || false);
        assert!(!step(&d, "a", 1_000, &no));
        assert!(!step(&d, "b", 2_000, &yes));
        assert_eq!((ahead(&d, "a", 2_000), ahead(&d, "b", 2_000), ahead(&d, "c", 2_000)), (0, 1, 2));
        assert!(step(&d, "a", 3_000, &yes));
        assert!(holds_turn(&d, "a", 3_000) && !step(&d, "b", 4_000, &yes));
        leave(&d, "a");
        assert!(step(&d, "b", 5_000, &yes));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_waiter_that_disappears_or_does_not_use_its_turn_stops_blocking() {
        let d = fresh_dir("gone");
        assert!(!step(&d, "a", 1_000, &|| false));
        assert!(!step(&d, "b", 30_000, &|| true));
        assert!(step(&d, "b", 1_000 + SEEN_MS, &|| true));
        assert_eq!(ahead(&d, "c", 1_000 + SEEN_MS + GRANT_MS - 1), 1);
        assert_eq!(ahead(&d, "c", 1_000 + SEEN_MS + GRANT_MS), 0);
        let _ = std::fs::remove_dir_all(&d);
    }
}
