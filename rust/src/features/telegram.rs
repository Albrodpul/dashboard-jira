use crate::core::data::{DATA_DIR, load, mutate, now};
use crate::core::json::truthy;
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const KEY: &str = "telegram";
const KEEP: usize = 400;
const MAX_UPLOAD: u64 = 50 * 1024 * 1024;

pub fn token() -> Option<String> {
    crate::core::config::parse_env(&crate::core::config::workspace().join(".env")).remove("TELEGRAM_BOT_TOKEN").filter(|t| !t.trim().is_empty())
}

fn agent(secs: u64) -> ureq::Agent {
    ureq::Agent::new_with_config(ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(secs))).build())
}

fn answer(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, String> {
    let mut r = r.map_err(|e| e.to_string())?;
    let body: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if body.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(body.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(body.get("description").and_then(Value::as_str).unwrap_or("Telegram no aceptó la llamada").to_string())
    }
}

pub(crate) fn call(token: &str, method: &str, body: &Value, secs: u64) -> Result<Value, String> {
    answer(agent(secs).post(&format!("https://api.telegram.org/bot{token}/{method}")).header("content-type", "application/json").send(crate::core::json::stringify(body)))
}

fn upload(token: &str, method: &str, field: &str, file: &Path, fields: &[(&str, String)]) -> Result<Value, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("no se pudo leer {}: {e}", file.display()))?;
    let boundary = format!("----tablero{}", crate::core::time::now_ms());
    let mut body: Vec<u8> = Vec::new();
    for (k, v) in fields {
        body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    let name = file.file_name().map(|n| n.to_string_lossy().replace('"', "")).unwrap_or_else(|| "fichero".into());
    body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend(bytes);
    body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
    answer(agent(600).post(&format!("https://api.telegram.org/bot{token}/{method}")).header("content-type", format!("multipart/form-data; boundary={boundary}")).send(body))
}

pub(crate) fn store() -> Map<String, Value> {
    load().get(KEY).and_then(Value::as_object).cloned().unwrap_or_default()
}

pub fn owner() -> Option<i64> {
    store().get("owner").and_then(|o| o.get("chatId")).and_then(Value::as_i64)
}

fn set_owner(chat: i64, name: &str) {
    mutate(|d| {
        let m = d.entry(KEY).or_insert_with(|| json!({}));
        m["owner"] = json!({ "chatId": chat, "name": name, "at": now() });
    });
}

pub(crate) fn remember(message_id: i64, target: &Value) {
    let target = target.clone();
    mutate(move |d| {
        let m = d.entry(KEY).or_insert_with(|| json!({}));
        let Some(o) = m.as_object_mut() else { return };
        let mut entry = target.as_object().cloned().unwrap_or_default();
        entry.insert("at".into(), Value::from(now()));
        o.insert(format!("m{message_id}"), Value::Object(entry));
        let msgs: Vec<String> = o.keys().filter(|k| k.starts_with('m')).cloned().collect();
        if msgs.len() > KEEP {
            let mut ids: Vec<(i64, String)> = msgs.into_iter().filter_map(|k| k[1..].parse::<i64>().ok().map(|n| (n, k))).collect();
            ids.sort();
            for (_, k) in ids.iter().take(ids.len() - KEEP) {
                o.shift_remove(k);
            }
        }
    });
}

pub fn target_of_message(message_id: i64) -> Option<Value> {
    store().get(&format!("m{message_id}")).cloned()
}

fn kind_of(file: &Path) -> (&'static str, &'static str) {
    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "mp4" | "mov" | "m4v" | "webm" => ("sendVideo", "video"),
        "jpg" | "jpeg" | "png" | "webp" => ("sendPhoto", "photo"),
        "mp3" | "m4a" | "wav" | "ogg" | "flac" => ("sendAudio", "audio"),
        _ => ("sendDocument", "document"),
    }
}

pub(crate) fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
}

/// Sends a text, and optionally a file, to the owner. `target` says who a reply goes to: `{"area": id}` or `{"role": name}`.
pub fn send(text: &str, file: Option<&Path>, target: &Value) -> Result<Vec<i64>, String> {
    let token = token().ok_or("Telegram no está configurado en este ordenador (falta TELEGRAM_BOT_TOKEN en el .env del tablero)")?;
    let chat = owner().ok_or("El tablero aún no sabe cuál es el chat de Alberto: que le escriba al bot")?;
    let mut sent = Vec::new();
    let mut rest = text.trim().to_string();
    if let Some(f) = file {
        let size = std::fs::metadata(f).map_err(|e| format!("no existe {}: {e}", f.display()))?.len();
        if size > MAX_UPLOAD {
            return Err(format!("{} pesa {} MB y Telegram no deja a un bot mandar más de 50 MB: recórtalo o comprímelo", f.display(), size / 1024 / 1024));
        }
        let (method, field) = kind_of(f);
        let caption = if rest.chars().count() <= 1000 { std::mem::take(&mut rest) } else { String::new() };
        let mut fields = vec![("chat_id", chat.to_string())];
        if !caption.is_empty() {
            fields.push(("caption", caption));
        }
        if method == "sendVideo" {
            fields.push(("supports_streaming", "true".into()));
        }
        let r = upload(&token, method, field, f, &fields)?;
        if let Some(id) = r.get("message_id").and_then(Value::as_i64) {
            remember(id, target);
            sent.push(id);
        }
    }
    let chars: Vec<char> = rest.chars().collect();
    for chunk in chars.chunks(4000) {
        let piece: String = chunk.iter().collect();
        let r = call(&token, "sendMessage", &json!({ "chat_id": chat, "text": piece, "link_preview_options": { "is_disabled": true } }), 60)?;
        if let Some(id) = r.get("message_id").and_then(Value::as_i64) {
            remember(id, target);
            sent.push(id);
        }
    }
    Ok(sent)
}

fn reply(token: &str, chat: i64, to: i64, text: &str) {
    let _ = call(token, "sendMessage", &json!({ "chat_id": chat, "text": text, "reply_parameters": { "message_id": to, "allow_sending_without_reply": true } }), 30);
}

fn download(token: &str, file_id: &str, name: &str) -> Result<PathBuf, String> {
    let f = call(token, "getFile", &json!({ "file_id": file_id }), 30)?;
    let path = f.get("file_path").and_then(Value::as_str).ok_or("Telegram no dio la ruta del fichero")?;
    let mut r = agent(300).get(&format!("https://api.telegram.org/file/bot{token}/{path}")).call().map_err(|e| e.to_string())?;
    let bytes = r.body_mut().with_config().limit(25 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
    let dir = DATA_DIR.join("telegram");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let fallback = Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "fichero".into());
    let clean: String = (if name.is_empty() { fallback } else { name.to_string() }).chars().map(|c| if c.is_alphanumeric() || ".-_".contains(c) { c } else { '_' }).collect();
    let out = dir.join(format!("{}-{clean}", crate::core::time::now_ms()));
    std::fs::write(&out, bytes).map_err(|e| e.to_string())?;
    Ok(out)
}

fn attachment(token: &str, m: &Value) -> Option<Result<PathBuf, String>> {
    let pick = |key: &str| m.get(key).filter(|x| truthy(Some(x)));
    let (id, name) = if let Some(p) = pick("photo").and_then(Value::as_array).and_then(|a| a.last()) {
        (p.get("file_id")?.as_str()?.to_string(), String::new())
    } else {
        let x = ["document", "video", "voice", "audio", "video_note"].iter().find_map(|k| pick(k))?;
        (x.get("file_id")?.as_str()?.to_string(), x.get("file_name").and_then(Value::as_str).unwrap_or("").to_string())
    };
    Some(download(token, &id, &name))
}

const HEARD: &str = "[nota de voz transcrita por el tablero: alguna palabra puede estar mal; si algo no cuadra, pregúntaselo]";

/// A voice note says what the owner would have typed. Any other audio is a file, which may also carry speech.
fn is_voice(m: &Value) -> bool {
    truthy(m.get("voice"))
}

fn is_sound(m: &Value) -> bool {
    truthy(m.get("audio")) || truthy(m.get("video_note")) || m.get("document").and_then(|d| d.get("mime_type")).and_then(Value::as_str).is_some_and(|t| t.starts_with("audio/"))
}

fn join_lines(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join("\n")
}

fn understood(heard: &str) -> String {
    if heard.is_empty() { String::new() } else { format!("\nHe entendido: «{}»", cut(heard, 3500)) }
}

fn area_named(id: &str) -> String {
    let areas = crate::server::state::state().get("areas").and_then(Value::as_array).cloned().unwrap_or_default();
    areas.iter().find(|a| a.get("id").and_then(Value::as_str) == Some(id)).and_then(|a| a.get("name").and_then(Value::as_str)).unwrap_or(id).to_string()
}

pub fn handle(token: &str, update: &Value) {
    if let Some(q) = update.get("callback_query").filter(|q| truthy(Some(q))) {
        crate::features::telegram_buttons::callback(&crate::features::telegram_buttons::Ports::live(token), q);
        return;
    }
    let Some(m) = update.get("message").filter(|m| truthy(Some(m))) else { return };
    let Some(chat) = m.get("chat").and_then(|c| c.get("id")).and_then(Value::as_i64) else { return };
    let message_id = m.get("message_id").and_then(Value::as_i64).unwrap_or(0);
    let private = m.get("chat").and_then(|c| c.get("type")).and_then(Value::as_str) == Some("private");
    match owner() {
        Some(o) if o == chat => {}
        Some(_) => {
            crate::features::mailman::log_line(&format!("telegram: mensaje ignorado de otro chat ({chat})"));
            return;
        }
        None if private => {
            let name = m.get("from").and_then(|f| f.get("username").or(f.get("first_name"))).and_then(Value::as_str).unwrap_or("");
            set_owner(chat, name);
            reply(token, chat, message_id, "Hola. Soy el tablero: desde ahora solo atiendo este chat. Lo que escribas le llega a la orquestadora; si respondes a un mensaje de una sesión, le llega a esa sesión.");
            return;
        }
        None => return,
    }
    let mut text = m.get("text").or(m.get("caption")).and_then(Value::as_str).unwrap_or("").trim().to_string();
    if text == "/start" {
        return;
    }
    let mut plain = text.clone();
    let mut heard = String::new();
    if let Some(file) = attachment(token, m) {
        match file {
            Ok(p) if is_voice(m) => {
                let _ = call(token, "sendChatAction", &json!({ "chat_id": chat, "action": "typing" }), 10);
                match crate::features::voice::transcribe_any(&p) {
                    Ok(t) if !t.is_empty() => {
                        let _ = std::fs::remove_file(&p);
                        plain = join_lines(&[&text, &t]);
                        text = join_lines(&[&plain, HEARD]);
                        heard = t;
                    }
                    Ok(_) => {
                        let _ = std::fs::remove_file(&p);
                        reply(token, chat, message_id, "No he oído ninguna voz en el audio, así que no se lo he pasado a nadie. Mándalo otra vez o escríbemelo.");
                        return;
                    }
                    Err(e) => {
                        crate::features::mailman::log_line(&format!("telegram: nota de voz sin transcribir ({}): {}", p.display(), cut(&e, 200)));
                        reply(token, chat, message_id, &format!("No he podido entender el audio ({e}), así que no se lo he pasado a nadie. Escríbemelo, por favor."));
                        return;
                    }
                }
            }
            Ok(p) => {
                let said = if is_sound(m) { crate::features::voice::transcribe_any(&p).unwrap_or_default() } else { String::new() };
                let path = format!("[fichero adjunto, guardado en {}]", p.display());
                let said = if said.is_empty() { said } else { format!("[lo que se oye en él, transcrito por el tablero: «{said}»]") };
                text = join_lines(&[&text, &path, &said]);
                plain = text.clone();
            }
            Err(e) => {
                reply(token, chat, message_id, &format!("No he podido bajar el fichero: {e}"));
                return;
            }
        }
    }
    if text.is_empty() {
        return;
    }
    let target = m.get("reply_to_message").and_then(|r| r.get("message_id")).and_then(Value::as_i64).and_then(target_of_message);
    if let Some(short) = target.as_ref().and_then(|t| t.get("ask")).and_then(Value::as_str)
        && crate::features::telegram_buttons::answer_reply(&crate::features::telegram_buttons::Ports::live(token), short, &plain)
    {
        reply(token, chat, message_id, &format!("Respondido.{}", understood(&heard)));
        return;
    }
    match target.as_ref().and_then(|t| t.get("area")).and_then(Value::as_str) {
        Some(area) => {
            let area_value = json!({ "id": area, "project": target.as_ref().and_then(|t| t.get("project")).cloned().unwrap_or(Value::Null) });
            crate::commands::relay::add(&area_value, &text, "telegram");
            reply(token, chat, message_id, &format!("Pasado a «{}».{}", area_named(area), understood(&heard)));
        }
        None if target.as_ref().and_then(|t| t.get("role")).and_then(Value::as_str).is_some_and(|r| r != "orchestrator") => {
            let role = target.as_ref().and_then(|t| t.get("role")).and_then(Value::as_str).unwrap_or("").to_string();
            crate::commands::relay::add_for_role(&role, &format!("Tablero: mensaje de {} por Telegram, respondiendo a un mensaje de esta sesión (contéstale con board.js tg).\n{text}", *crate::commands::args::ME));
            reply(token, chat, message_id, &format!("Pasado a la sesión que te escribió.{}", understood(&heard)));
        }
        None => {
            let quoted = m.get("reply_to_message").and_then(|r| r.get("text").or(r.get("caption"))).and_then(Value::as_str).map(|q| format!(" (respondiendo a tu mensaje «{}»)", cut(q, 300))).unwrap_or_default();
            let _ = call(token, "sendChatAction", &json!({ "chat_id": chat, "action": "typing" }), 10);
            reply(token, chat, message_id, &format!("Recibido, lo miro y te digo.{}", understood(&heard)));
            crate::commands::relay::add_for_role("orchestrator", &format!("Tablero: mensaje de {} por Telegram{quoted}. Contéstale por Telegram con board.js tg; si es para otra sesión, pásaselo con board.js send.\n{text}", *crate::commands::args::ME));
        }
    }
}

fn offset_file() -> PathBuf {
    DATA_DIR.join("telegram-offset.json")
}

pub fn poll_once(timeout: u64) -> Result<usize, String> {
    let Some(token) = token() else { return Ok(0) };
    let offset = crate::core::data::read_json(&offset_file(), json!({})).get("next").and_then(Value::as_i64).unwrap_or(0);
    let updates = call(&token, "getUpdates", &json!({ "offset": offset, "timeout": timeout, "allowed_updates": ["message", "callback_query"] }), timeout + 20)?;
    let list = updates.as_array().cloned().unwrap_or_default();
    for u in &list {
        let id = u.get("update_id").and_then(Value::as_i64).unwrap_or(0);
        let _ = crate::core::data::write_json_pretty(&offset_file(), &json!({ "next": id + 1 }), 1);
        let token = token.clone();
        let u = u.clone();
        if let Err(p) = std::panic::catch_unwind(move || handle(&token, &u)) {
            crate::features::mailman::log_line(&format!("telegram: error al atender un mensaje: {:?}", p.downcast_ref::<String>()));
        }
    }
    Ok(list.len())
}

pub fn start() {
    std::thread::spawn(|| {
        loop {
            if token().is_none() || !crate::cluster::role::is_primary() {
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
            if let Err(e) = poll_once(25) {
                crate::features::mailman::log_line(&format!("telegram: {}", cut(&e, 200)));
                std::thread::sleep(Duration::from_secs(15));
            }
        }
    });
}

const MUTED: &str = "telegramMutedProjects";

/// A project whose owner asked to hear nothing of it on Telegram: no notices, questions, permissions or links.
pub fn muted(project: &str) -> bool {
    muted_in(&load(), project)
}

pub fn muted_in(d: &crate::core::data::Doc, project: &str) -> bool {
    d.get("config").and_then(|c| c.get(MUTED)).and_then(Value::as_array).is_some_and(|a| a.iter().any(|p| p.as_str() == Some(project)))
}

pub fn muted_area(area: &str) -> bool {
    crate::core::projects::area_project(Some(area), None).is_some_and(|p| muted(&p))
}

pub fn muted_projects(d: &crate::core::data::Doc) -> Vec<String> {
    d.get("config").and_then(|c| c.get(MUTED)).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

pub fn project_of(conversation: &str) -> Option<String> {
    match crate::sessions::permissions::area_of(conversation) {
        Some(a) => crate::core::projects::area_project(a.get("id").and_then(Value::as_str), None),
        None => crate::core::projects::project_of_conversation(conversation).map(|p| p.id),
    }
}

pub fn muted_conversation(conversation: &str) -> bool {
    project_of(conversation).is_some_and(|p| muted(&p))
}

pub fn set_muted(project: &str, on: bool) -> Vec<String> {
    mutate(|d| {
        let c = d.entry("config").or_insert_with(|| json!({}));
        let mut list: Vec<String> = c.get(MUTED).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).filter(|p| *p != project).map(str::to_string).collect()).unwrap_or_default();
        if on {
            list.push(project.to_string());
        }
        c[MUTED] = json!(list);
        list
    })
}

/// Mirrors a board push to Telegram as plain text, for the kinds worth reading on the phone.
pub fn covers(kind: &str) -> bool {
    kind != "test" && token().is_some() && owner().is_some()
}

pub fn mirror_push(kind: &str, text: &str) {
    if kind == "permission" || !covers(kind) {
        return;
    }
    let text = text.to_string();
    let target = json!({ "role": "orchestrator" });
    std::thread::spawn(move || {
        let _ = send(&text, None, &target);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muting_a_project_leaves_the_others_as_they_were_and_can_be_undone() {
        let _g = crate::testkit::fresh();
        assert!(!muted("blog") && !muted("shop"));
        set_muted("blog", true);
        assert_eq!(set_muted("blog", true), ["blog"]);
        assert!(muted("blog") && !muted("shop"));
        assert!(set_muted("blog", false).is_empty());
        assert!(!muted("blog"));
    }

    #[test]
    fn a_voice_note_is_told_apart_from_an_audio_file_and_from_any_other_file() {
        assert!(is_voice(&json!({ "voice": { "file_id": "a" } })));
        for m in [json!({ "audio": { "file_id": "a" } }), json!({ "video_note": { "file_id": "a" } }), json!({ "document": { "mime_type": "audio/mpeg" } })] {
            assert!(is_sound(&m) && !is_voice(&m), "{m}");
        }
        for m in [json!({ "document": { "mime_type": "application/pdf" } }), json!({ "photo": [{}] }), json!({ "text": "hola" })] {
            assert!(!is_sound(&m) && !is_voice(&m), "{m}");
        }
    }

    #[test]
    fn the_owner_is_told_what_was_understood_only_for_a_voice_note() {
        assert_eq!(understood(""), "");
        assert_eq!(understood("no subas nada"), "\nHe entendido: «no subas nada»");
        assert!(understood(&"a".repeat(9000)).chars().count() < 4000);
        assert_eq!(join_lines(&["", "no subas nada", HEARD]), format!("no subas nada\n{HEARD}"));
    }
}
