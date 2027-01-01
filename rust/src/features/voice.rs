//! Port of src/features/voice.js.
use crate::core::data::DATA_DIR;
use crate::core::time::{now, now_ms};
use crate::server::http::{PostHandler, Req, Res, send};
use regex::Regex;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;

use std::sync::{LazyLock, Mutex};

static VOICE_DIR: LazyLock<PathBuf> = LazyLock::new(|| DATA_DIR.join("voice"));
static LOCAL: LazyLock<PathBuf> = LazyLock::new(|| PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_default()).join("whisper"));
static WHISPER_BIN: LazyLock<PathBuf> = LazyLock::new(|| crate::core::config::voice().get("whisperBin").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| LOCAL.join("bin").join("Release").join("whisper-cli.exe")));
static WHISPER_MODEL: LazyLock<PathBuf> = LazyLock::new(|| crate::core::config::voice().get("model").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| LOCAL.join("ggml-small-q5_1.bin")));
const MAX_BYTES: usize = 15 * 1024 * 1024;
static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^voice-\d{17}$").unwrap());
static RECENT: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

static STAMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\[[\d:.]+ --> [\d:.]+\]").unwrap());
const TRANSCRIBE_MS: u64 = 10 * 60_000;

fn setting(key: &str) -> Option<String> {
    crate::core::config::voice().get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string)
}

pub fn voice_available() -> bool {
    WHISPER_BIN.exists() && WHISPER_MODEL.exists()
}

/// Without the stamps and in one line. The stamps are asked for on purpose: with `-nt` Whisper moves in blind 30-second
/// steps and drops the sentences that cross them.
fn clean(out: &str) -> String {
    STAMP.replace_all(out, " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What is said in an audio file of any format. Empty when nobody speaks.
pub fn transcribe_any(file: &std::path::Path) -> Result<String, String> {
    if !voice_available() {
        return Err("Whisper no está instalado en este ordenador".into());
    }
    std::fs::create_dir_all(&*VOICE_DIR).map_err(|e| e.to_string())?;
    let wav = VOICE_DIR.join(format!("in-{}-{}.wav", now_ms(), std::process::id()));
    let mut cmd = crate::core::platform::cmd(setting("ffmpeg").unwrap_or_else(|| "ffmpeg".into()));
    cmd.args(["-v", "error", "-y", "-i"]).arg(file).args(["-vn", "-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le"]).arg(&wav);
    let converted = crate::features::devservers::run_with_timeout(&mut cmd, None, 120_000);
    let text = match converted {
        Ok(o) if o.status.success() => transcribe(&wav),
        Ok(_) => Err("el fichero no es un audio que se pueda leer".into()),
        Err(e) => Err(format!("no se pudo abrir el audio: {e}")),
    };
    let _ = std::fs::remove_file(&wav);
    text
}

fn transcribe(file: &std::path::Path) -> Result<String, String> {
    let language = setting("language").unwrap_or_else(|| "es".into());
    let mut cmd = crate::core::platform::cmd(&*WHISPER_BIN);
    cmd.arg("-m").arg(&*WHISPER_MODEL).arg("-f").arg(file).args(["-l", &language, "-np", "-t", "6"]);
    if let Some(vad) = setting("vadModel").filter(|p| std::path::Path::new(p).exists()) {
        cmd.args(["--vad", "-vm", &vad]);
    }
    if let Some(prompt) = setting("prompt") {
        cmd.args(["--prompt", &prompt]);
    }
    let out = crate::features::devservers::run_with_timeout(&mut cmd, None, TRANSCRIBE_MS).map_err(|_| "no se pudo transcribir la nota".to_string())?;
    if !out.status.success() || out.stdout.len() > 1024 * 1024 {
        return Err("no se pudo transcribir la nota".into());
    }
    Ok(clean(&String::from_utf8_lossy(&out.stdout)))
}

pub fn handle_voice(req: &Req, create_message: PostHandler) -> Result<Res, String> {
    if !voice_available() {
        return Ok(send(503, &json!({ "error": "Whisper no está instalado en este ordenador" })));
    }
    let to = req.query("to").unwrap_or("");
    if !["reporter", "orchestrator", "board"].contains(&to) {
        return Ok(send(400, &json!({ "error": "destino desconocido" })));
    }
    let body = &req.body;
    if body.len() > MAX_BYTES {
        return Err("la nota es demasiado larga".into());
    }
    if body.len() < 44 || &body[0..4] != b"RIFF" {
        return Ok(send(400, &json!({ "error": "audio no válido" })));
    }
    let hash: String = Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect();
    {
        let mut recent = RECENT.lock().unwrap();
        recent.retain(|_, at| now_ms() - *at <= 30 * 60000);
        if recent.contains_key(&hash) {
            return Ok(send(200, &json!({ "duplicate": true })));
        }
        recent.insert(hash, now_ms());
    }
    std::fs::create_dir_all(&*VOICE_DIR).map_err(|e| e.to_string())?;
    let digits: String = now().chars().filter(char::is_ascii_digit).take(17).collect();
    let id = format!("voice-{digits}");
    let file = VOICE_DIR.join(format!("{id}.wav"));
    std::fs::write(&file, body).map_err(|e| e.to_string())?;
    let text = transcribe(&file)?;
    if text.is_empty() {
        return Ok(send(422, &json!({ "error": "No se ha entendido nada en la nota" })));
    }
    Ok(create_message(&json!({ "to": to, "text": text, "voice": id })))
}

pub fn serve_voice(url: &str) -> Res {
    let base = url.rsplit(['/', '\\']).next().unwrap_or("");
    let id = if base != ".wav" { base.strip_suffix(".wav").unwrap_or(base) } else { base };
    if !ID.is_match(id) {
        return Res::empty(404);
    }
    let file = VOICE_DIR.join(format!("{id}.wav"));
    match std::fs::read(&file) {
        Ok(bytes) => Res { code: 200, headers: vec![("content-type".into(), "audio/wav".into()), ("cache-control".into(), "max-age=86400".into())], body: bytes },
        Err(_) => Res::empty(404),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_stamps_of_the_transcript_are_removed_and_a_silent_note_is_empty() {
        assert_eq!(clean("\n[00:00:00.000 --> 00:00:04.600]   Hola, buenos días.\n[00:00:04.600 --> 00:00:08.820]   Quedamos a las [10:30].\n"), "Hola, buenos días. Quedamos a las [10:30].");
        assert_eq!(clean("\n\n"), "");
    }

    #[test]
    fn a_computer_without_whisper_says_so_instead_of_handing_over_an_empty_text() {
        let _g = crate::testkit::fresh();
        assert!(transcribe_any(std::path::Path::new("/nowhere.oga")).unwrap_err().contains("Whisper no está instalado"));
    }

    #[test]
    fn only_saved_notes_with_a_valid_id_are_served() {
        let _g = crate::testkit::fresh();
        assert_eq!(serve_voice("/api/voice/../board.db").code, 404);
        assert_eq!(serve_voice("/api/voice/voice-20261123101010123.wav").code, 404);
        std::fs::create_dir_all(&*VOICE_DIR).unwrap();
        std::fs::write(VOICE_DIR.join("voice-20261123101010123.wav"), b"RIFF").unwrap();
        let r = serve_voice("/api/voice/voice-20261123101010123.wav");
        assert_eq!(r.code, 200);
        assert_eq!(r.header("content-type"), Some("audio/wav"));
        assert_eq!(r.body, b"RIFF");
    }
}
