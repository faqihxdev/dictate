//! Gemini Transcribe Live 1 over a raw WebSocket for low-latency push-to-talk,
//! plus Gemini Transcribe 1 over HTTP for non-realtime retries and saved-audio
//! recovery without real-time pacing limits.

use std::{future::Future, time::Duration};

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::{
    net::TcpStream,
    sync::mpsc::UnboundedReceiver,
    time::{sleep_until, Instant},
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, http::HeaderValue, Message},
    MaybeTlsStream, WebSocketStream,
};

use crate::audio::RATE;

pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

const URL: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
const MODEL: &str = "models/gemini-transcribe-live-1";
const BATCH_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models/gemini-transcribe-1:generateContent";
const UPLOAD_URL: &str = "https://generativelanguage.googleapis.com/upload/v1beta/files?uploadType=media";
const FILES_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/";
/// Above ~46 s of 16 kHz mono WAV, upload raw bytes via the Files API to avoid
/// base64 bloat and the 20 MB inline payload limit.
const INLINE_WAV_MAX: usize = 1_500_000;
/// Batch up to one second of audio per message when catching up after connecting.
const MAX_SAMPLES_PER_MESSAGE: usize = 16_000;
const SEND_THRESHOLD: usize = 1_600;
const FINAL_TIMEOUT_MIN: Duration = Duration::from_secs(10);
const FINAL_TIMEOUT_MAX: Duration = Duration::from_secs(45);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
/// Gemini never completes a turn without speech. It reports the end of voice
/// activity instead, with no words before it; anything still on its way gets this long.
const NO_SPEECH_GRACE: Duration = Duration::from_millis(500);

#[derive(Clone)]
pub struct Config {
    pub key: String,
    pub smart: bool,
    pub vocabulary: Vec<String>,
}

/// Live session failure paired with any partial or interim text Gemini already
/// sent before the timeout or disconnect.
#[derive(Debug)]
pub struct SessionError {
    pub error: anyhow::Error,
    pub partial: Option<String>,
}

impl SessionError {
    fn plain(error: impl Into<anyhow::Error>) -> Self {
        Self { error: error.into(), partial: None }
    }
}

fn transcription_config(cfg: &Config) -> Value {
    let mut transcription = json!({
        "languageCodes": ["en-US"],
        "mode": if cfg.smart { "SMART" } else { "VERBATIM" },
    });
    if !cfg.vocabulary.is_empty() {
        transcription["customVocabulary"] = json!(cfg.vocabulary);
    }
    transcription
}

fn setup(cfg: &Config) -> Value {
    json!({
        "setup": {
            "model": MODEL,
            "generationConfig": { "responseModalities": ["TEXT"] },
            "inputAudioTranscription": transcription_config(cfg),
            "realtimeInputConfig": { "automaticActivityDetection": { "disabled": true } },
        }
    })
}

/// Gives Gemini more time to finalize long recordings in SMART mode without
/// slowing failure detection on short push-to-talk clips.
pub(crate) fn final_timeout(sent_samples: usize) -> Duration {
    let audio_secs = sent_samples as u64 / RATE as u64;
    let extra = audio_secs.saturating_sub(30) / 8;
    FINAL_TIMEOUT_MIN
        .saturating_add(Duration::from_secs(extra))
        .min(FINAL_TIMEOUT_MAX)
}

/// Scales the HTTP timeout for batch retries with audio size (4 min WAV ≈ 7.5 MB).
pub(crate) fn batch_timeout(wav_bytes: usize) -> Duration {
    let audio_secs = wav_bytes.saturating_sub(44) as u64 / (RATE as u64 * 2);
    Duration::from_secs(20 + audio_secs / 3).min(Duration::from_secs(180))
}

pub async fn connect(cfg: Config) -> Result<Ws> {
    match tokio::time::timeout(CONNECT_TIMEOUT, open(cfg)).await {
        Ok(ws) => ws,
        Err(_) => bail!("Gemini took too long to connect"),
    }
}

async fn open(cfg: Config) -> Result<Ws> {
    let mut req = URL.into_client_request()?;
    req.headers_mut()
        .insert("x-goog-api-key", HeaderValue::from_str(&cfg.key)?);
    let (mut ws, _) = connect_async(req).await?;
    ws.send(Message::text(setup(&cfg).to_string())).await?;
    while let Some(msg) = ws.next().await {
        let msg = msg?;
        if let Message::Close(frame) = msg {
            bail!(close_reason(frame));
        }
        if let Some(v) = json_of(&msg) {
            if v.get("setupComplete").is_some() {
                return Ok(ws);
            }
            if let Some(err) = v.get("error") {
                bail!("Gemini setup failed: {err}");
            }
        }
    }
    bail!("Gemini closed the connection during setup")
}

/// Gemini Live sends its JSON in binary frames as well as text frames.
fn json_of(msg: &Message) -> Option<Value> {
    match msg {
        Message::Text(t) => serde_json::from_str(t.as_str()).ok(),
        Message::Binary(b) => serde_json::from_slice(b).ok(),
        _ => None,
    }
}

fn close_reason(frame: Option<tokio_tungstenite::tungstenite::protocol::CloseFrame>) -> String {
    match frame {
        Some(f) if f.reason.contains("API key") => "Gemini rejected the API key".into(),
        Some(f) => format!("Gemini closed the connection: {}", f.reason),
        None => "Gemini closed the connection".into(),
    }
}

pub enum Ctrl {
    Finish,
    Cancel,
}

fn audio_message(samples: &[i16]) -> Message {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for s in samples {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    let msg = json!({
        "realtimeInput": { "audio": { "data": STANDARD.encode(bytes), "mimeType": "audio/pcm;rate=16000" } }
    });
    Message::text(msg.to_string())
}

fn best_partial(parts: &[String], latest_interim: &Option<String>) -> Option<String> {
    let joined = parts.concat();
    let finalized = joined.trim();
    if !finalized.is_empty() {
        return Some(finalized.to_string());
    }
    latest_interim
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Runs one live dictation. Returns `Ok(None)` when cancelled.
pub async fn run_session(
    conn: impl Future<Output = Result<Ws>>,
    audio: UnboundedReceiver<Vec<i16>>,
    ctrl: UnboundedReceiver<Ctrl>,
    smart: bool,
) -> std::result::Result<Option<String>, SessionError> {
    run_session_with_timeout(conn, audio, ctrl, smart, final_timeout).await
}

async fn run_session_with_timeout(
    conn: impl Future<Output = Result<Ws>>,
    mut audio: UnboundedReceiver<Vec<i16>>,
    mut ctrl: UnboundedReceiver<Ctrl>,
    smart: bool,
    timeout_for: impl Fn(usize) -> Duration,
) -> std::result::Result<Option<String>, SessionError> {
    let mut finish_requested = false;
    let mut conn = std::pin::pin!(conn);
    let ws = loop {
        tokio::select! {
            ws = &mut conn => break ws.map_err(SessionError::plain)?,
            c = ctrl.recv(), if !finish_requested => match c {
                Some(Ctrl::Finish) => finish_requested = true,
                _ => return Ok(None),
            },
        }
    };

    let (mut tx, mut rx) = ws.split();
    tx.send(Message::text(json!({"realtimeInput": {"activityStart": {}}}).to_string()))
        .await
        .map_err(SessionError::plain)?;

    let mut pending: Vec<i16> = Vec::with_capacity(MAX_SAMPLES_PER_MESSAGE);
    let mut sent_samples: usize = 0;
    let mut audio_open = true;
    let mut finished = false;
    let mut deadline = Instant::now() + Duration::from_secs(3600);
    let mut parts: Vec<String> = Vec::new();
    let mut latest_interim: Option<String> = None;
    let mut heard_words = false;
    let mut no_speech = false;
    let mut final_after_end = false;

    macro_rules! fail_with {
        ($err:expr) => {
            return Err(SessionError { error: $err, partial: best_partial(&parts, &latest_interim) })
        };
    }
    macro_rules! flush {
        () => {
            for chunk in pending.chunks(MAX_SAMPLES_PER_MESSAGE) {
                if let Err(e) = tx.send(audio_message(chunk)).await {
                    fail_with!(anyhow!(e));
                }
                sent_samples += chunk.len();
            }
            pending.clear();
        };
    }
    macro_rules! finish {
        () => {
            while let Ok(chunk) = audio.try_recv() {
                pending.extend(chunk);
            }
            flush!();
            if let Err(e) = tx
                .send(Message::text(json!({"realtimeInput": {"activityEnd": {}}}).to_string()))
                .await
            {
                fail_with!(anyhow!(e));
            }
            finished = true;
            deadline = Instant::now() + timeout_for(sent_samples);
        };
    }

    if finish_requested {
        finish!();
    }

    loop {
        tokio::select! {
            chunk = audio.recv(), if audio_open && !finished => match chunk {
                Some(chunk) => {
                    pending.extend(chunk);
                    while let Ok(more) = audio.try_recv() {
                        pending.extend(more);
                    }
                    if pending.len() >= SEND_THRESHOLD {
                        flush!();
                    }
                }
                None => audio_open = false,
            },
            c = ctrl.recv(), if !finished => match c {
                Some(Ctrl::Finish) => { finish!(); }
                _ => {
                    let _ = tx.close().await;
                    return Ok(None);
                }
            },
            msg = rx.next() => match msg {
                Some(Ok(Message::Close(frame))) => fail_with!(anyhow!(close_reason(frame))),
                Some(Ok(msg)) => {
                    let Some(v) = json_of(&msg) else { continue };
                    if let Some(err) = v.get("error") {
                        fail_with!(anyhow!("Gemini error: {err}"));
                    }
                    let content = &v["serverContent"];
                    if let Some(text) = content["interimInputTranscription"]["text"].as_str() {
                        heard_words = true;
                        if !text.trim().is_empty() {
                            latest_interim = Some(text.to_string());
                        }
                    }
                    if finished && !heard_words && v["voiceActivity"]["type"] == "ACTIVITY_END" {
                        no_speech = true;
                        deadline = deadline.min(Instant::now() + NO_SPEECH_GRACE);
                    }
                    if let Some(text) = content["inputTranscription"]["text"].as_str() {
                        heard_words = true;
                        if smart {
                            parts = vec![text.to_string()];
                        } else {
                            parts.push(text.to_string());
                        }
                        if finished {
                            final_after_end = true;
                            deadline = deadline.max(Instant::now() + timeout_for(0));
                        }
                    }
                    let complete = content["turnComplete"].as_bool().unwrap_or(false)
                        || content["generationComplete"].as_bool().unwrap_or(false);
                    if complete && finished {
                        break;
                    }
                }
                Some(Err(e)) => fail_with!(anyhow!(e)),
                None => fail_with!(anyhow!("Gemini closed the connection")),
            },
            _ = sleep_until(deadline), if finished => {
                let _ = tx.close().await;
                if no_speech && !heard_words {
                    return Ok(Some(String::new()));
                }
                if final_after_end {
                    let final_text = parts.concat().trim().to_string();
                    if !final_text.is_empty() {
                        return Ok(Some(final_text));
                    }
                }
                fail_with!(anyhow!("Gemini took too long to answer"));
            }
        }
    }
    let _ = tx.close().await;
    let final_text = parts.concat().trim().to_string();
    if final_text.is_empty() && heard_words {
        fail_with!(anyhow!("Gemini ended the turn without a final transcript"));
    }
    Ok(Some(final_text))
}

/// Transcribes a complete WAV recording via Gemini Transcribe 1 (`generateContent`).
/// Unlike the Live WebSocket, this accepts full recordings at network speed with
/// no real-time pacing limit.
pub async fn transcribe_wav(cfg: Config, wav: Vec<u8>) -> Result<String> {
    tokio::task::spawn_blocking(move || transcribe_wav_blocking(&cfg, &wav))
        .await
        .map_err(|e| anyhow!("Batch transcription task failed: {e}"))?
}

fn transcribe_wav_blocking(cfg: &Config, wav: &[u8]) -> Result<String> {
    if wav.len() <= 44 {
        return Ok(String::new());
    }
    let timeout = batch_timeout(wav.len());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build()
        .into();

    if wav.len() <= INLINE_WAV_MAX {
        let part = json!({
            "inlineData": {
                "mimeType": "audio/wav",
                "data": STANDARD.encode(wav),
            }
        });
        return generate_content(&agent, cfg, part);
    }

    let uploaded = upload_wav(&agent, &cfg.key, wav)?;
    struct FileCleanup {
        key: String,
        name: String,
    }
    impl Drop for FileCleanup {
        fn drop(&mut self) {
            let key = std::mem::take(&mut self.key);
            let name = std::mem::take(&mut self.name);
            std::thread::spawn(move || delete_uploaded_file(&key, &name));
        }
    }
    let _cleanup = FileCleanup { key: cfg.key.clone(), name: uploaded.name.clone() };
    wait_until_active(&agent, &cfg.key, &uploaded.name, uploaded.state.as_deref())?;
    let part = json!({
        "fileData": {
            "mimeType": "audio/wav",
            "fileUri": uploaded.uri,
        }
    });
    generate_content(&agent, cfg, part)
}

struct UploadedFile {
    name: String,
    uri: String,
    state: Option<String>,
}

fn upload_wav(agent: &ureq::Agent, key: &str, wav: &[u8]) -> Result<UploadedFile> {
    let mut resp = agent
        .post(UPLOAD_URL)
        .header("x-goog-api-key", key)
        .header("Content-Type", "audio/wav")
        .header("X-Goog-Upload-Protocol", "raw")
        .send(wav)
        .map_err(map_ureq_error)?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_to_string().map_err(map_ureq_error)?;
    if status >= 400 {
        return Err(parse_http_error(status, &body));
    }
    let v: Value = serde_json::from_str(&body).map_err(|e| anyhow!("Invalid Gemini upload response: {e}"))?;
    let file = &v["file"];
    let name = file["name"]
        .as_str()
        .filter(|n| n.starts_with("files/"))
        .ok_or_else(|| anyhow!("Gemini upload returned no file name"))?
        .to_string();
    let uri = file["uri"]
        .as_str()
        .ok_or_else(|| anyhow!("Gemini upload returned no file URI"))?
        .to_string();
    let state = file["state"].as_str().map(str::to_string);
    Ok(UploadedFile { name, uri, state })
}

fn wait_until_active(agent: &ureq::Agent, key: &str, name: &str, initial_state: Option<&str>) -> Result<()> {
    let mut state = initial_state.unwrap_or("ACTIVE").to_string();
    for _ in 0..30 {
        match state.as_str() {
            "ACTIVE" => return Ok(()),
            "FAILED" => bail!("Gemini couldn't process the uploaded audio"),
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(500));
        let mut resp = agent
            .get(&format!("{FILES_BASE}{name}"))
            .header("x-goog-api-key", key)
            .call()
            .map_err(map_ureq_error)?;
        let status = resp.status().as_u16();
        let body = resp.body_mut().read_to_string().map_err(map_ureq_error)?;
        if status >= 400 {
            return Err(parse_http_error(status, &body));
        }
        let v: Value = serde_json::from_str(&body).map_err(|e| anyhow!("Invalid Gemini file status: {e}"))?;
        state = v["state"].as_str().unwrap_or("ACTIVE").to_string();
    }
    bail!("Gemini took too long to process the audio")
}

fn delete_uploaded_file(key: &str, name: &str) {
    if !name.starts_with("files/") {
        return;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .http_status_as_error(false)
        .build()
        .into();
    let _ = agent
        .delete(&format!("{FILES_BASE}{name}"))
        .header("x-goog-api-key", key)
        .call();
}

fn generate_content(agent: &ureq::Agent, cfg: &Config, audio_part: Value) -> Result<String> {
    let payload = json!({
        "contents": [{
            "role": "user",
            "parts": [audio_part],
        }],
        "generationConfig": {
            "audioTranscriptionConfig": transcription_config(cfg),
        }
    });
    let mut resp = agent
        .post(BATCH_URL)
        .header("x-goog-api-key", &cfg.key)
        .header("Content-Type", "application/json")
        .send_json(&payload)
        .map_err(map_ureq_error)?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_to_string().map_err(map_ureq_error)?;
    parse_batch_response(status, &body)
}

fn map_ureq_error(e: ureq::Error) -> anyhow::Error {
    match e {
        ureq::Error::Timeout(_) => anyhow!("Gemini took too long on the retry"),
        other => anyhow!(other),
    }
}

fn parse_http_error(status: u16, body: &str) -> anyhow::Error {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.chars().take(200).collect());
    let lower = message.to_lowercase();
    if matches!(status, 400 | 401 | 403)
        && (lower.contains("api key") || lower.contains("api_key") || body.contains("API_KEY_INVALID"))
    {
        return anyhow!("Gemini rejected the API key");
    }
    if status == 429 {
        return anyhow!("Gemini rate limited the request: {message}");
    }
    if status >= 500 {
        return anyhow!("Gemini service error ({status}): {message}");
    }
    anyhow!("Gemini error ({status}): {message}")
}

fn parse_batch_response(status: u16, body: &str) -> Result<String> {
    if status >= 400 {
        return Err(parse_http_error(status, body));
    }
    let v: Value = serde_json::from_str(body).map_err(|e| anyhow!("Invalid Gemini response: {e}"))?;
    let Some(candidate) = v["candidates"].as_array().and_then(|c| c.first()) else {
        if let Some(reason) = v["promptFeedback"]["blockReason"].as_str() {
            bail!("Gemini blocked the audio: {reason}");
        }
        bail!("Gemini returned no transcript");
    };
    let Some(parts) = candidate["content"]["parts"].as_array() else {
        if candidate["finishReason"].as_str() == Some("STOP") {
            return Ok(String::new());
        }
        bail!("Gemini returned no transcript");
    };
    let mut text = String::new();
    for part in parts {
        if let Some(t) = part["text"].as_str() {
            text.push_str(t);
        }
    }
    Ok(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_timeout_scales_after_thirty_seconds() {
        assert_eq!(final_timeout(0), Duration::from_secs(10));
        assert_eq!(final_timeout(30 * RATE as usize), Duration::from_secs(10));
        assert_eq!(final_timeout(120 * RATE as usize), Duration::from_secs(21));
        assert_eq!(final_timeout(233 * RATE as usize), Duration::from_secs(35));
        assert_eq!(final_timeout(600 * RATE as usize), Duration::from_secs(45));
    }

    #[test]
    fn batch_timeout_scales_with_wav_size() {
        assert_eq!(batch_timeout(44 + 16_000 * 2 * 6), Duration::from_secs(22));
        assert_eq!(batch_timeout(44 + 16_000 * 2 * 240), Duration::from_secs(100));
        assert_eq!(batch_timeout(44 + 16_000 * 2 * 600), Duration::from_secs(180));
    }

    #[test]
    fn best_partial_prefers_finalized_then_interim() {
        assert_eq!(
            best_partial(&["Final text.".into()], &Some("interim text".into())),
            Some("Final text.".into())
        );
        assert_eq!(
            best_partial(&["  ".into()], &Some("  interim words  ".into())),
            Some("interim words".into())
        );
        assert_eq!(best_partial(&[], &Some("   ".into())), None);
    }

    #[test]
    fn parse_batch_response_handles_text_silence_and_errors() {
        let ok = r#"{"candidates":[{"content":{"parts":[{"text":"Hello "},{"text":"world."}]},"finishReason":"STOP"}]}"#;
        assert_eq!(parse_batch_response(200, ok).unwrap(), "Hello world.");

        let silent = r#"{"candidates":[{"finishReason":"STOP","index":0}]}"#;
        assert_eq!(parse_batch_response(200, silent).unwrap(), "");

        let bad_key = r#"{"error":{"code":400,"message":"API key not valid. Please pass a valid API key."}}"#;
        let err = parse_batch_response(400, bad_key).unwrap_err().to_string();
        assert!(err.contains("API key"), "got: {err}");

        let outage = r#"{"error":{"code":503,"message":"Service unavailable"}}"#;
        let err = parse_batch_response(503, outage).unwrap_err().to_string();
        assert!(err.contains("503"), "got: {err}");
    }

    async fn mock_live_ws(frames: Vec<Value>) -> Result<Ws> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        tokio::spawn(async move {
            let Ok((stream, _)) = listener.accept().await else { return };
            let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else { return };
            // Wait until the client sends activityEnd before replying.
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(t) = msg {
                    if t.contains("activityEnd") {
                        break;
                    }
                }
            }
            for frame in frames {
                let _ = ws.send(Message::Binary(frame.to_string().into())).await;
            }
            // Stay open so client-side timeout logic is exercised.
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let (ws, _) = connect_async(format!("ws://{addr}")).await?;
        Ok(ws)
    }

    #[tokio::test]
    async fn timeout_preserves_interim_partial_text() {
        let (audio_tx, audio_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ctrl_tx, ctrl_rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = audio_tx.send(vec![100i16; 1600]);
        let _ = ctrl_tx.send(Ctrl::Finish);
        let frames = vec![json!({
            "serverContent": {
                "interimInputTranscription": { "text": "partial spoken words" }
            }
        })];
        let err = run_session_with_timeout(
            mock_live_ws(frames),
            audio_rx,
            ctrl_rx,
            true,
            |_| Duration::from_millis(120),
        )
        .await
        .unwrap_err();
        assert!(err.error.to_string().contains("too long"));
        assert_eq!(err.partial.as_deref(), Some("partial spoken words"));
    }

    #[tokio::test]
    async fn timeout_returns_final_text_if_sent_after_activity_end() {
        let (audio_tx, audio_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ctrl_tx, ctrl_rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = audio_tx.send(vec![100i16; 1600]);
        let _ = ctrl_tx.send(Ctrl::Finish);
        let frames = vec![json!({
            "serverContent": {
                "inputTranscription": { "text": "Finalized transcript." }
            }
        })];
        let text = run_session_with_timeout(
            mock_live_ws(frames),
            audio_rx,
            ctrl_rx,
            true,
            |_| Duration::from_millis(120),
        )
        .await
        .unwrap();
        assert_eq!(text.as_deref(), Some("Finalized transcript."));
    }

    #[tokio::test]
    async fn empty_final_after_interim_is_retryable_error_with_partial() {
        let (audio_tx, audio_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ctrl_tx, ctrl_rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = audio_tx.send(vec![100i16; 1600]);
        let _ = ctrl_tx.send(Ctrl::Finish);
        let frames = vec![
            json!({ "serverContent": { "interimInputTranscription": { "text": "heard interim speech" } } }),
            json!({ "serverContent": { "generationComplete": true } }),
        ];
        let err = run_session_with_timeout(
            mock_live_ws(frames),
            audio_rx,
            ctrl_rx,
            true,
            |_| Duration::from_millis(200),
        )
        .await
        .unwrap_err();
        assert!(err.error.to_string().contains("without a final transcript"));
        assert_eq!(err.partial.as_deref(), Some("heard interim speech"));
    }

    /// Real end-to-end check of both inlineData (<=1.5 MB) and Files API (>1.5 MB)
    /// paths in `transcribe_wav`. Run with `cargo test -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live_batch_transcribe_inline_and_files_api() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let key = crate::settings::secret::read(crate::settings::secret::GEMINI_KEY)
            .expect("Gemini API key in credential store");
        let cfg = Config { key, smart: true, vocabulary: vec!["Dictate".into(), "Gemini".into()] };

        // 1. Small WAV (inlineData path)
        let small = std::fs::read("../data/wispr-export/audio/a47f3b28-eb6d-4bf8-aa28-4d1e704c4044.wav")
            .expect("sample wav");
        assert!(small.len() <= INLINE_WAV_MAX);
        let t0 = std::time::Instant::now();
        let small_text = transcribe_wav(cfg.clone(), small).await.expect("inline transcribe");
        println!("INLINE ({:?}): {:?}", t0.elapsed(), small_text);
        assert!(!small_text.is_empty());

        // 2. >1.5 MB WAV (Files API upload + generateContent + background delete path)
        let mut samples = Vec::new();
        let mut entries: Vec<_> = std::fs::read_dir("../data/wispr-export/audio")
            .unwrap()
            .filter_map(std::result::Result::ok)
            .map(|e| e.path())
            .collect();
        entries.sort();
        for p in entries {
            let bytes = std::fs::read(&p).unwrap();
            if bytes.len() > 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
                let pcm = &bytes[44..];
                for pair in pcm.chunks_exact(2) {
                    samples.push(i16::from_le_bytes([pair[0], pair[1]]));
                }
                if samples.len() * 2 + 44 > INLINE_WAV_MAX + 200_000 {
                    break;
                }
            }
        }
        let large = crate::recordings::encode_wav(&samples);
        assert!(large.len() > INLINE_WAV_MAX);
        let t1 = std::time::Instant::now();
        let large_text = transcribe_wav(cfg, large).await.expect("files api transcribe");
        println!("FILES_API ({:?}, words={}): {:?}", t1.elapsed(), large_text.split_whitespace().count(), &large_text[..large_text.len().min(200)]);
        assert!(large_text.split_whitespace().count() > 20);
    }
}
