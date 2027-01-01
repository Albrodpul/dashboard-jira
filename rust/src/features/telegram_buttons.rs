use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::core::data::{load, mutate, now};
use crate::core::json::truthy;
use crate::features::telegram::{cut, owner, remember, store};

const KEY: &str = "telegram";
const KEY_GAP_MS: u64 = 900;
const NOTICE_WAIT_MS: i64 = 8000;
const KEEP_MS: i64 = 24 * 3600 * 1000;
const ROLES: [&str; 4] = ["reporter", "orchestrator", "followUp", "board"];

pub struct Ports {
    pub api: Box<dyn Fn(&str, &Value) -> Result<Value, String>>,
    pub keys: Box<dyn Fn(&str, Vec<String>)>,
    pub open_question: Box<dyn Fn(&str) -> Option<String>>,
    pub decide: Box<dyn Fn(&str, &str) -> bool>,
}

impl Ports {
    pub fn live(token: &str) -> Ports {
        let token = token.to_string();
        Ports {
            api: Box::new(move |method, body| crate::features::telegram::call(&token, method, body, 30)),
            keys: Box::new(type_keys),
            open_question: Box::new(|c| running_question(c).and_then(|q| q.get("id").and_then(Value::as_str).map(str::to_string))),
            decide: Box::new(|id, decision| crate::sessions::permissions::answer(id, decision, None)),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Allow,
    Always,
    Deny,
    Pick(usize, usize),
}

#[derive(Debug, Clone, Default)]
pub struct Item {
    pub key: String,
    pub kind: &'static str,
    pub conversation: String,
    pub who: String,
    pub target: Value,
    pub label: String,
    pub detail: String,
    pub permission: Option<String>,
    pub protected: bool,
    pub tool: Option<String>,
    pub questions: Value,
}

pub fn short_of(key: &str) -> String {
    let mut h: u32 = 0x811c9dc5;
    for b in key.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    format!("{h:08x}")
}

pub fn parse_callback(data: &str) -> Option<(String, Action)> {
    let (short, action) = data.split_once(':')?;
    if short.len() != 8 || !short.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let action = match action {
        "a" => Action::Allow,
        "s" => Action::Always,
        "d" => Action::Deny,
        pick => {
            let (q, o) = pick.split_once('.')?;
            Action::Pick(q.parse().ok()?, o.parse().ok()?)
        }
    };
    Some((short.to_string(), action))
}

fn button(text: &str, data: String) -> Value {
    json!({ "text": text, "callback_data": data })
}

pub fn permission_keyboard(short: &str, protected: bool) -> Value {
    let mut rows = vec![json!([button("Permitir", format!("{short}:a")), button("Denegar", format!("{short}:d"))])];
    if !protected {
        rows.push(json!([button("Permitir siempre", format!("{short}:s"))]));
    }
    json!({ "inline_keyboard": rows })
}

fn list(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

fn text_of(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

pub fn question_keyboard(short: &str, questions: &Value, picks: &[Option<usize>]) -> Value {
    let qs = list(questions);
    let many = qs.len() > 1;
    let mut rows = Vec::new();
    for (qi, q) in qs.iter().enumerate() {
        for (oi, o) in list(&q["options"]).iter().enumerate() {
            let mark = if picks.get(qi).copied().flatten() == Some(oi) { "✓ " } else { "" };
            let prefix = if many { format!("{}· ", qi + 1) } else { String::new() };
            rows.push(json!([button(&format!("{prefix}{mark}{}", cut(&text_of(o, "label"), 40)), format!("{short}:{qi}.{oi}"))]));
        }
    }
    json!({ "inline_keyboard": rows })
}

pub fn answerable(questions: &Value) -> bool {
    let qs = list(questions);
    !qs.is_empty() && qs.iter().all(|q| !truthy(q.get("multiSelect")) && { let n = list(&q["options"]).len(); n > 0 && n < 9 })
}

pub fn answer_keys(picks: &[usize], other: Option<(usize, &str)>) -> Vec<String> {
    if let (1, Some((index, text))) = (picks.len(), other) {
        return vec![(index + 1).to_string(), text.to_string(), "\r".to_string()];
    }
    let mut keys: Vec<String> = picks.iter().map(|n| (n + 1).to_string()).collect();
    if picks.len() > 1 {
        keys.push("\r".to_string());
    }
    keys
}

fn permission_text(it: &Item) -> String {
    let mut t = format!("{} pide permiso: {}", it.who, it.label);
    if !it.detail.trim().is_empty() && it.detail.trim() != it.label.trim() {
        t.push_str(&format!("\n\n{}", cut(it.detail.trim(), 700)));
    }
    t
}

fn question_text(it: &Item) -> String {
    let qs = list(&it.questions);
    let mut t = format!("{} te pregunta:", it.who);
    for (qi, q) in qs.iter().enumerate() {
        let n = if qs.len() > 1 { format!("{}. ", qi + 1) } else { String::new() };
        let header = text_of(q, "header");
        let header = if header.is_empty() { String::new() } else { format!("{header}: ") };
        t.push_str(&format!("\n\n{n}{header}{}", cut(&text_of(q, "question"), 600)));
        for (oi, o) in list(&q["options"]).iter().enumerate() {
            let desc = text_of(o, "description");
            let desc = if desc.is_empty() { String::new() } else { format!(" — {}", cut(&desc, 160)) };
            t.push_str(&format!("\n  {}. {}{desc}", oi + 1, text_of(o, "label")));
        }
    }
    t.push_str(if qs.len() == 1 { "\n\nO responde a este mensaje para dar otra respuesta." } else { "\n\nElige una opción en cada pregunta; al completar todas se envían." });
    t
}

fn notice_text(it: &Item) -> String {
    let what = if it.label == "start" { "está parada en un diálogo al arrancar" } else { "está parada en una pregunta que no se puede contestar desde aquí" };
    let mut t = format!("{} {what}: ábrela en el tablero.", it.who);
    if !it.detail.trim().is_empty() {
        t.push_str(&format!("\n\n{}", cut(it.detail.trim(), 600)));
    }
    t
}

pub fn render(it: &Item, short: &str) -> (String, Option<Value>) {
    match it.kind {
        "permission" => (permission_text(it), Some(permission_keyboard(short, it.protected))),
        "question" => (question_text(it), Some(question_keyboard(short, &it.questions, &vec![None; list(&it.questions).len()]))),
        _ => (notice_text(it), None),
    }
}

fn entry(short: &str) -> Option<Value> {
    store().get(&format!("b{short}")).cloned()
}

fn put(short: &str, v: Value) {
    let k = format!("b{short}");
    mutate(move |d| {
        let m = d.entry(KEY).or_insert_with(|| json!({}));
        if let Some(o) = m.as_object_mut() {
            o.insert(k, v);
        }
    });
}

fn drop_entry(short: &str) {
    let k = format!("b{short}");
    mutate(move |d| {
        if let Some(o) = d.get_mut(KEY).and_then(Value::as_object_mut) {
            o.shift_remove(&k);
        }
    });
}

fn change(short: &str, f: impl FnOnce(&mut Map<String, Value>) -> bool) -> bool {
    let k = format!("b{short}");
    mutate(move |d| match d.get_mut(KEY).and_then(|m| m.get_mut(&k)).and_then(Value::as_object_mut) {
        Some(e) => f(e),
        None => false,
    })
}

fn claim(short: &str) -> bool {
    change(short, |e| {
        if e.get("state").and_then(Value::as_str) != Some("open") {
            return false;
        }
        e.insert("state".into(), json!("done"));
        e.insert("closedAt".into(), json!(now()));
        true
    })
}

fn close(short: &str) {
    change(short, |e| {
        e.insert("state".into(), json!("closed"));
        e.insert("closedAt".into(), json!(now()));
        true
    });
}

fn edit(ports: &Ports, e: &Value, footer: &str) {
    let (Some(chat), Some(mid)) = (owner(), e.get("messageId").and_then(Value::as_i64)) else { return };
    let text = text_of(e, "text");
    let body = if text.is_empty() { footer.to_string() } else { format!("{text}\n\n{footer}") };
    let _ = (ports.api)("editMessageText", &json!({ "chat_id": chat, "message_id": mid, "text": body, "link_preview_options": { "is_disabled": true } }));
}

fn toast(ports: &Ports, id: &str, text: &str) {
    let _ = (ports.api)("answerCallbackQuery", &json!({ "callback_query_id": id, "text": text }));
}

fn outcome(e: &Value) -> String {
    if text_of(e, "kind") != "permission" {
        return "Contestada desde otro sitio.".into();
    }
    let id = text_of(e, "permission");
    let status = load().get("permissions").and_then(Value::as_array).and_then(|l| l.iter().find(|p| p.get("id").and_then(Value::as_str) == Some(id.as_str())).map(|p| text_of(p, "status"))).unwrap_or_default();
    match status.as_str() {
        "allowed" => "✅ Permitido desde otro sitio.".into(),
        "denied" => "⛔ Denegado desde otro sitio.".into(),
        "expired" => "Caducó sin respuesta.".into(),
        "answered" => "Contestado en la propia sesión.".into(),
        _ => "Ya no está pendiente.".into(),
    }
}

fn older_than(e: &Value, ms: i64) -> bool {
    let at = e.get("closedAt").or(e.get("at")).and_then(Value::as_str).and_then(crate::core::time::parse);
    at.is_none_or(|t| crate::core::time::now_ms() - t > ms)
}

pub fn sync(ports: &Ports, items: &[Item], resting: bool) {
    let Some(chat) = owner() else { return };
    let before = store();
    for it in items {
        let short = short_of(&it.key);
        if before.contains_key(&format!("b{short}")) {
            continue;
        }
        let mut e = json!({ "key": it.key, "kind": it.kind, "conversation": it.conversation, "at": now() });
        if resting {
            e["state"] = json!("skipped");
            put(&short, e);
            continue;
        }
        let (text, keyboard) = render(it, &short);
        e["state"] = json!("open");
        e["text"] = json!(cut(&text, 3500));
        e["protected"] = json!(it.protected);
        if let Some(p) = &it.permission {
            e["permission"] = json!(p);
        }
        if let Some(t) = &it.tool {
            e["tool"] = json!(t);
            e["questions"] = it.questions.clone();
            e["picks"] = Value::Array(vec![Value::Null; list(&it.questions).len()]);
        }
        put(&short, e.clone());
        let mut body = json!({ "chat_id": chat, "text": cut(&text, 3500), "link_preview_options": { "is_disabled": true } });
        if let Some(k) = keyboard {
            body["reply_markup"] = k;
        }
        match (ports.api)("sendMessage", &body) {
            Ok(r) => {
                let Some(mid) = r.get("message_id").and_then(Value::as_i64) else { continue };
                change(&short, |x| {
                    x.insert("messageId".into(), json!(mid));
                    true
                });
                let mut target = it.target.clone();
                if it.kind == "question" && target.is_object() {
                    target["ask"] = json!(short);
                }
                remember(mid, &target);
            }
            Err(err) => {
                drop_entry(&short);
                crate::features::mailman::log_line(&format!("telegram: no se pudo mandar el aviso con botones: {}", cut(&err, 200)));
                break;
            }
        }
    }
    let live: std::collections::HashSet<String> = items.iter().map(|i| i.key.clone()).collect();
    for (k, e) in store() {
        let Some(short) = k.strip_prefix('b') else { continue };
        if live.contains(&text_of(&e, "key")) {
            continue;
        }
        match text_of(&e, "state").as_str() {
            "open" if text_of(&e, "kind") != "notice" && e.get("messageId").is_some() => {
                close(short);
                edit(ports, &e, &outcome(&e));
            }
            "open" | "skipped" => drop_entry(short),
            _ if older_than(&e, KEEP_MS) => drop_entry(short),
            _ => {}
        }
    }
}

fn stale(ports: &Ports, q: &Value, short: Option<&str>) {
    let id = text_of(q, "id");
    toast(ports, &id, "Ya estaba contestado.");
    let e = short.and_then(entry);
    match e {
        Some(e) if e.get("messageId").is_some() && text_of(&e, "state") == "open" => {
            close(short.unwrap_or(""));
            edit(ports, &e, "Ya estaba contestado.");
        }
        _ => {
            if let (Some(chat), Some(mid)) = (q.get("message").and_then(|m| m.get("chat")).and_then(|c| c.get("id")).and_then(Value::as_i64), q.get("message").and_then(|m| m.get("message_id")).and_then(Value::as_i64)) {
                let _ = (ports.api)("editMessageReplyMarkup", &json!({ "chat_id": chat, "message_id": mid, "reply_markup": { "inline_keyboard": [] } }));
            }
        }
    }
}

pub fn callback(ports: &Ports, q: &Value) {
    let id = text_of(q, "id");
    let chat = q.get("message").and_then(|m| m.get("chat")).and_then(|c| c.get("id")).and_then(Value::as_i64);
    let from = q.get("from").and_then(|f| f.get("id")).and_then(Value::as_i64);
    if owner().is_none() || chat != owner() || from != owner() {
        crate::features::mailman::log_line(&format!("telegram: botón ignorado de otro chat ({})", chat.or(from).unwrap_or(0)));
        toast(ports, &id, "Este bot solo atiende a su dueño.");
        return;
    }
    let Some((short, action)) = parse_callback(&text_of(q, "data")) else {
        toast(ports, &id, "No entiendo ese botón.");
        return;
    };
    let Some(e) = entry(&short).filter(|e| text_of(e, "state") == "open") else { return stale(ports, q, Some(&short)) };
    match (text_of(&e, "kind").as_str(), action) {
        ("permission", a @ (Action::Allow | Action::Always | Action::Deny)) => {
            let a = if a == Action::Always && truthy(e.get("protected")) { Action::Allow } else { a };
            if !claim(&short) {
                return stale(ports, q, Some(&short));
            }
            let decision = match a {
                Action::Always => "always",
                Action::Deny => "deny",
                _ => "allow",
            };
            if !(ports.decide)(&text_of(&e, "permission"), decision) {
                toast(ports, &id, "Ya estaba contestado.");
                return edit(ports, &e, "Ya estaba contestado.");
            }
            let done = match a {
                Action::Always => "✅ Permitido siempre",
                Action::Deny => "⛔ Denegado",
                _ => "✅ Permitido",
            };
            toast(ports, &id, done);
            edit(ports, &e, done);
        }
        ("question", Action::Pick(qi, oi)) => pick(ports, q, &short, &e, qi, oi),
        _ => toast(ports, &id, "No entiendo ese botón."),
    }
}

fn picks_of(e: &Value) -> Vec<Option<usize>> {
    list(&e["picks"]).iter().map(|p| p.as_u64().map(|n| n as usize)).collect()
}

fn labels(e: &Value, picks: &[usize]) -> String {
    let qs = list(&e["questions"]);
    picks.iter().enumerate().map(|(qi, oi)| text_of(&qs[qi]["options"][*oi], "label")).collect::<Vec<_>>().join(" · ")
}

fn pick(ports: &Ports, q: &Value, short: &str, e: &Value, qi: usize, oi: usize) {
    let id = text_of(q, "id");
    let qs = list(&e["questions"]);
    if qs.get(qi).is_none_or(|x| oi >= list(&x["options"]).len()) {
        return toast(ports, &id, "No entiendo ese botón.");
    }
    let conversation = text_of(e, "conversation");
    if (ports.open_question)(&conversation).as_deref() != Some(text_of(e, "tool").as_str()) {
        return stale(ports, q, Some(short));
    }
    let mut picks = picks_of(e);
    picks.resize(qs.len(), None);
    picks[qi] = Some(oi);
    let chosen: Vec<usize> = picks.iter().flatten().copied().collect();
    if chosen.len() < qs.len() {
        let stored = Value::Array(picks.iter().map(|p| p.map(Value::from).unwrap_or(Value::Null)).collect());
        change(short, |x| {
            x.insert("picks".into(), stored);
            true
        });
        toast(ports, &id, &format!("Elegido: {}. Faltan {}.", text_of(&qs[qi]["options"][oi], "label"), qs.len() - chosen.len()));
        if let (Some(chat), Some(mid)) = (owner(), e.get("messageId").and_then(Value::as_i64)) {
            let _ = (ports.api)("editMessageReplyMarkup", &json!({ "chat_id": chat, "message_id": mid, "reply_markup": question_keyboard(short, &e["questions"], &picks) }));
        }
        return;
    }
    if !claim(short) {
        return stale(ports, q, Some(short));
    }
    (ports.keys)(&conversation, answer_keys(&chosen, None));
    let done = format!("Respondido: {}", labels(e, &chosen));
    toast(ports, &id, &cut(&done, 190));
    edit(ports, e, &done);
}

pub fn answer_reply(ports: &Ports, short: &str, text: &str) -> bool {
    let Some(e) = entry(short).filter(|e| text_of(e, "state") == "open" && text_of(e, "kind") == "question") else { return false };
    let qs = list(&e["questions"]);
    if qs.len() != 1 || (ports.open_question)(&text_of(&e, "conversation")).as_deref() != Some(text_of(&e, "tool").as_str()) {
        return false;
    }
    let text = text.replace(['\r', '\n'], " ");
    if !claim(short) {
        return false;
    }
    (ports.keys)(&text_of(&e, "conversation"), answer_keys(&[0], Some((list(&qs[0]["options"]).len(), text.trim()))));
    edit(ports, &e, &format!("Respondido: {}", text.trim()));
    true
}

fn type_keys(conversation: &str, keys: Vec<String>) {
    let conversation = conversation.to_string();
    std::thread::spawn(move || {
        for (i, k) in keys.into_iter().enumerate() {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(KEY_GAP_MS));
            }
            let _ = crate::sessions::host::host_request("POST", "/input", Some(&json!({ "conversation": conversation, "data": k })));
        }
    });
}

fn running_question(conversation: &str) -> Option<Value> {
    let asking = crate::features::stuck::list().iter().any(|s| text_of(s, "conversation") == conversation && text_of(s, "kind") == "question");
    if !asking {
        return None;
    }
    let out = crate::sessions::conversation::of_conversation(conversation, None, 40);
    let items = list(&out["items"]);
    let last = items.iter().rev().find(|i| text_of(i, "kind") == "tool" && text_of(i, "name") == "AskUserQuestion")?;
    (text_of(last, "status") == "running").then(|| last.clone())
}

fn target_for(conversation: &str) -> (String, Value) {
    let Some(a) = crate::sessions::permissions::area_of(conversation) else { return ("Una sesión".into(), json!({ "role": "orchestrator" })) };
    let id = text_of(&a, "id");
    let name = text_of(&a, "name");
    let target = if ROLES.contains(&id.as_str()) {
        json!({ "role": id })
    } else {
        let areas = crate::server::state::state().get("areas").and_then(Value::as_array).cloned().unwrap_or_default();
        let project = areas.iter().find(|x| text_of(x, "id") == id).and_then(|x| x.get("project").cloned()).unwrap_or(Value::Null);
        json!({ "area": id, "project": project })
    };
    (name, target)
}

static FIRST_SEEN: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn current_items() -> Vec<Item> {
    let mut items = Vec::new();
    let pending = crate::sessions::permissions::for_page(&load());
    for p in list(&pending["pending"]) {
        if crate::sessions::permissions::still_checking(&p) {
            continue;
        }
        let conversation = text_of(&p, "conversation");
        let (_, target) = target_for(&conversation);
        let who = Some(text_of(&p, "areaName")).filter(|n| !n.is_empty()).unwrap_or_else(|| "Una sesión".into());
        items.push(Item { key: format!("perm:{}", text_of(&p, "id")), kind: "permission", conversation, who, target, label: text_of(&p, "label"), detail: text_of(&p, "detail"), permission: Some(text_of(&p, "id")), protected: truthy(p.get("protected")), ..Item::default() });
    }
    let stuck = crate::features::stuck::list();
    let now_ms = crate::core::time::now_ms();
    let mut seen = FIRST_SEEN.lock().unwrap_or_else(|p| p.into_inner());
    seen.retain(|c, _| stuck.iter().any(|s| &text_of(s, "conversation") == c));
    for s in stuck {
        let conversation = text_of(&s, "conversation");
        let first = *seen.entry(conversation.clone()).or_insert(now_ms);
        let (name, target) = target_for(&conversation);
        let who = if name == "Una sesión" { text_of(&s, "name") } else { name };
        let kind = text_of(&s, "kind");
        let ask = if kind == "question" { running_question(&conversation) } else { None };
        match ask {
            Some(t) if answerable(&t["questions"]) => {
                items.push(Item { key: format!("ask:{}", text_of(&t, "id")), kind: "question", conversation, who, target, tool: Some(text_of(&t, "id")), questions: t["questions"].clone(), ..Item::default() });
            }
            other if other.is_some() || now_ms - first >= NOTICE_WAIT_MS => {
                items.push(Item { key: format!("stuck:{conversation}"), kind: "notice", conversation, who, target, label: kind, detail: text_of(&s, "text"), ..Item::default() });
            }
            _ => {}
        }
    }
    items
}

pub fn tick() {
    if !crate::cluster::role::primary_now() {
        return;
    }
    let Some(token) = crate::features::telegram::token() else { return };
    if owner().is_none() {
        return;
    }
    let items: Vec<Item> = current_items().into_iter().filter(|i| !crate::features::telegram::muted_conversation(&i.conversation)).collect();
    sync(&Ports::live(&token), &items, crate::core::hours::resting(None));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::fresh;
    use std::cell::RefCell;
    use std::rc::Rc;

    type Calls = Rc<RefCell<Vec<(String, Value)>>>;

    fn ports(calls: &Calls, keys: &Calls, open: Option<&'static str>, decide_ok: bool) -> Ports {
        let c = calls.clone();
        let k = keys.clone();
        let next = Rc::new(RefCell::new(100));
        Ports {
            api: Box::new(move |m, b| {
                c.borrow_mut().push((m.to_string(), b.clone()));
                *next.borrow_mut() += 1;
                Ok(json!({ "message_id": *next.borrow() }))
            }),
            keys: Box::new(move |conv, ks| k.borrow_mut().push((conv.to_string(), json!(ks)))),
            open_question: Box::new(move |_| open.map(str::to_string)),
            decide: Box::new(move |_, _| decide_ok),
        }
    }

    fn set_owner(chat: i64) {
        mutate(|d| d.insert(KEY.into(), json!({ "owner": { "chatId": chat } })));
    }

    fn perm(id: &str, protected: bool) -> Item {
        Item { key: format!("perm:{id}"), kind: "permission", conversation: "c1".into(), who: "Pepe".into(), target: json!({ "area": "pepe" }), label: "git push".into(), detail: "git push origin main".into(), permission: Some(id.into()), protected, ..Item::default() }
    }

    fn ask(tool: &str, questions: Value) -> Item {
        Item { key: format!("ask:{tool}"), kind: "question", conversation: "c1".into(), who: "Pepe".into(), target: json!({ "area": "pepe" }), tool: Some(tool.into()), questions, ..Item::default() }
    }

    fn press(data: &str, from: i64) -> Value {
        json!({ "id": "cq1", "data": data, "from": { "id": from }, "message": { "message_id": 101, "chat": { "id": from } } })
    }

    fn sent(calls: &Calls, method: &str) -> Vec<Value> {
        calls.borrow().iter().filter(|(m, _)| m == method).map(|(_, b)| b.clone()).collect()
    }

    #[test]
    fn callback_data_is_short_and_parses_back() {
        let short = short_of("ask:toolu_01ABCDEFGHIJKLMNOPQRSTUVWX");
        assert_eq!(short.len(), 8);
        assert_eq!(parse_callback(&format!("{short}:a")), Some((short.clone(), Action::Allow)));
        assert_eq!(parse_callback(&format!("{short}:s")), Some((short.clone(), Action::Always)));
        assert_eq!(parse_callback(&format!("{short}:d")), Some((short.clone(), Action::Deny)));
        assert_eq!(parse_callback(&format!("{short}:1.7")), Some((short.clone(), Action::Pick(1, 7))));
        assert_eq!(parse_callback("xyz:a"), None);
        assert_eq!(parse_callback(&format!("{short}:x")), None);
        assert_eq!(parse_callback(&format!("{short}")), None);
        let kb = question_keyboard(&short, &json!([{ "options": (0..8).map(|i| json!({ "label": "x".repeat(200 + i) })).collect::<Vec<_>>() }, { "options": [{ "label": "y" }] }]), &[None, None]);
        for row in kb["inline_keyboard"].as_array().unwrap() {
            assert!(row[0]["callback_data"].as_str().unwrap().len() <= 64);
            assert!(row[0]["text"].as_str().unwrap().chars().count() <= 45);
        }
    }

    #[test]
    fn keyboards_offer_always_only_when_not_protected_and_mark_picks() {
        let all = |kb: Value| kb["inline_keyboard"].as_array().unwrap().iter().flat_map(|r| r.as_array().unwrap().clone()).map(|b| b["text"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(all(permission_keyboard("0000000a", false)), vec!["Permitir", "Denegar", "Permitir siempre"]);
        assert_eq!(all(permission_keyboard("0000000a", true)), vec!["Permitir", "Denegar"]);
        let qs = json!([{ "options": [{ "label": "Rojo" }, { "label": "Azul" }] }, { "options": [{ "label": "Sí" }] }]);
        assert_eq!(all(question_keyboard("0000000a", &qs, &[Some(1), None])), vec!["1· Rojo", "1· ✓ Azul", "2· Sí"]);
        let one = json!([{ "options": [{ "label": "Rojo" }] }]);
        assert_eq!(all(question_keyboard("0000000a", &one, &[None])), vec!["Rojo"]);
    }

    #[test]
    fn only_single_choice_questions_with_up_to_eight_options_are_answerable_and_keys_match_the_page() {
        let opts = |n: usize| (0..n).map(|i| json!({ "label": i.to_string() })).collect::<Vec<_>>();
        assert!(answerable(&json!([{ "options": opts(8) }])));
        assert!(!answerable(&json!([{ "options": opts(9) }])));
        assert!(!answerable(&json!([{ "options": opts(2), "multiSelect": true }])));
        assert!(!answerable(&json!([{ "options": [] }])));
        assert!(!answerable(&json!([])));
        assert_eq!(answer_keys(&[2], None), vec!["3"]);
        assert_eq!(answer_keys(&[0, 1], None), vec!["1", "2", "\r"]);
        assert_eq!(answer_keys(&[0], Some((3, "otra"))), vec!["4", "otra", "\r"]);
    }

    #[test]
    fn one_message_per_pending_item_even_across_ticks_and_buttons_removed_when_answered_elsewhere() {
        let _g = fresh();
        set_owner(7);
        let (calls, keys) = (Calls::default(), Calls::default());
        let p = ports(&calls, &keys, None, true);
        let items = vec![perm("perm-1", false)];
        sync(&p, &items, false);
        sync(&p, &items, false);
        let msgs = sent(&calls, "sendMessage");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["chat_id"], json!(7));
        assert!(msgs[0]["text"].as_str().unwrap().starts_with("Pepe pide permiso: git push"));
        assert_eq!(msgs[0]["reply_markup"]["inline_keyboard"][1][0]["text"], "Permitir siempre");
        assert_eq!(crate::features::telegram::target_of_message(101).unwrap()["area"], "pepe");
        sync(&p, &[], false);
        let edits = sent(&calls, "editMessageText");
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0]["message_id"], json!(101));
        assert!(edits[0].get("reply_markup").is_none());
        assert!(edits[0]["text"].as_str().unwrap().ends_with("Ya no está pendiente."));
        sync(&p, &items, false);
        assert_eq!(sent(&calls, "sendMessage").len(), 1);
    }

    #[test]
    fn while_resting_nothing_is_sent_and_the_item_is_not_sent_later() {
        let _g = fresh();
        set_owner(7);
        let (calls, keys) = (Calls::default(), Calls::default());
        let p = ports(&calls, &keys, None, true);
        let items = vec![perm("perm-2", true)];
        sync(&p, &items, true);
        sync(&p, &items, false);
        assert!(calls.borrow().is_empty());
        sync(&p, &[], false);
        assert!(store().keys().all(|k| !k.starts_with('b')));
    }

    #[test]
    fn a_button_from_another_chat_does_nothing() {
        let _g = fresh();
        set_owner(7);
        let (calls, keys) = (Calls::default(), Calls::default());
        let decided = Rc::new(RefCell::new(0));
        let d = decided.clone();
        let mut p = ports(&calls, &keys, None, true);
        p.decide = Box::new(move |_, _| {
            *d.borrow_mut() += 1;
            true
        });
        sync(&p, &[perm("perm-3", false)], false);
        callback(&p, &press(&format!("{}:a", short_of("perm:perm-3")), 99));
        assert_eq!(*decided.borrow(), 0);
        assert_eq!(text_of(&entry(&short_of("perm:perm-3")).unwrap(), "state"), "open");
        callback(&p, &press(&format!("{}:s", short_of("perm:perm-3")), 7));
        assert_eq!(*decided.borrow(), 1);
        let edits = sent(&calls, "editMessageText");
        assert!(edits.last().unwrap()["text"].as_str().unwrap().ends_with("✅ Permitido siempre"));
        assert_eq!(sent(&calls, "answerCallbackQuery").last().unwrap()["text"], "✅ Permitido siempre");
    }

    #[test]
    fn a_permission_already_answered_elsewhere_is_reported_and_not_decided_twice() {
        let _g = fresh();
        set_owner(7);
        let (calls, keys) = (Calls::default(), Calls::default());
        let p = ports(&calls, &keys, None, false);
        sync(&p, &[perm("perm-4", false)], false);
        let data = format!("{}:d", short_of("perm:perm-4"));
        callback(&p, &press(&data, 7));
        assert!(sent(&calls, "editMessageText").last().unwrap()["text"].as_str().unwrap().ends_with("Ya estaba contestado."));
        let before = calls.borrow().len();
        callback(&p, &press(&data, 7));
        assert_eq!(sent(&calls, "answerCallbackQuery").last().unwrap()["text"], "Ya estaba contestado.");
        assert_eq!(sent(&calls, "editMessageReplyMarkup").len(), 1);
        assert_eq!(calls.borrow().len(), before + 2);
        callback(&p, &press("deadbeef:a", 7));
        assert_eq!(sent(&calls, "answerCallbackQuery").last().unwrap()["text"], "Ya estaba contestado.");
    }

    #[test]
    fn several_questions_wait_for_every_pick_and_then_type_digits_and_enter() {
        let _g = fresh();
        set_owner(7);
        let (calls, keys) = (Calls::default(), Calls::default());
        let p = ports(&calls, &keys, Some("toolu_1"), true);
        let qs = json!([{ "question": "¿Color?", "options": [{ "label": "Rojo" }, { "label": "Azul" }] }, { "question": "¿Talla?", "options": [{ "label": "S" }, { "label": "M" }] }]);
        sync(&p, &[ask("toolu_1", qs)], false);
        let short = short_of("ask:toolu_1");
        assert_eq!(crate::features::telegram::target_of_message(101).unwrap()["ask"], json!(short));
        callback(&p, &press(&format!("{short}:0.1"), 7));
        assert!(keys.borrow().is_empty());
        assert_eq!(sent(&calls, "editMessageReplyMarkup")[0]["reply_markup"]["inline_keyboard"][1][0]["text"], "1· ✓ Azul");
        callback(&p, &press(&format!("{short}:1.0"), 7));
        assert_eq!(keys.borrow()[0], ("c1".to_string(), json!(["2", "1", "\r"])));
        assert!(sent(&calls, "editMessageText").last().unwrap()["text"].as_str().unwrap().ends_with("Respondido: Azul · S"));
        assert!(!answer_reply(&p, &short, "otra"));
    }

    #[test]
    fn a_question_that_moved_on_is_stale_and_a_reply_becomes_the_free_text_answer() {
        let _g = fresh();
        set_owner(7);
        let (calls, keys) = (Calls::default(), Calls::default());
        let qs = json!([{ "question": "¿Seguimos?", "options": [{ "label": "Sí" }, { "label": "No" }] }]);
        let gone = ports(&calls, &keys, Some("toolu_other"), true);
        sync(&gone, &[ask("toolu_2", qs.clone())], false);
        let short = short_of("ask:toolu_2");
        assert!(!answer_reply(&gone, &short, "quizá"));
        callback(&gone, &press(&format!("{short}:0.0"), 7));
        assert!(keys.borrow().is_empty());
        assert!(sent(&calls, "editMessageText").last().unwrap()["text"].as_str().unwrap().ends_with("Ya estaba contestado."));
        let live = ports(&calls, &keys, Some("toolu_3"), true);
        sync(&live, &[ask("toolu_3", qs)], false);
        let short = short_of("ask:toolu_3");
        assert!(answer_reply(&live, &short, "más tarde\n"));
        assert_eq!(keys.borrow()[0], ("c1".to_string(), json!(["3", "más tarde", "\r"])));
        assert!(!answer_reply(&live, &short, "otra vez"));
    }
}
