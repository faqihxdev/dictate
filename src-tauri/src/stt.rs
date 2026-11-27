//! Gemini 3.5 Transcribe Live over a raw WebSocket, in push-to-talk mode:
//! activityStart, 16 kHz PCM chunks, activityEnd, then the final transcript.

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

pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

const URL: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
const MODEL: &str = "models/gemini-3.5-transcribe-live";
/// Batch up to one second of audio per message when catching up after connecting.
const MAX_SAMPLES_PER_MESSAGE: usize = 16_000;
const SEND_THRESHOLD: usize = 1_600;
const FINAL_TIMEOUT: Duration = Duration::from_secs(10);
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

fn setup(cfg: &Config) -> Value {
    let mut transcription = json!({
        "languageCodes": ["en-US"],
        "mode": if cfg.smart { "SMART" } else { "VERBATIM" },
    });
    if !cfg.vocabulary.is_empty() {
        transcription["customVocabulary"] = json!(cfg.vocabulary);
    }
    json!({
        "setup": {
            "model": MODEL,
            "generationConfig": { "responseModalities": ["TEXT"] },
            "inputAudioTranscription": transcription,
            "realtimeInputConfig": { "automaticActivityDetection": { "disabled": true } },
        }
    })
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

/// Runs one dictation. Returns `Ok(None)` when cancelled.
pub async fn run_session(
    conn: impl Future<Output = Result<Ws>>,
    mut audio: UnboundedReceiver<Vec<i16>>,
    mut ctrl: UnboundedReceiver<Ctrl>,
    smart: bool,
) -> Result<Option<String>> {
    let mut finish_requested = false;
    let mut conn = std::pin::pin!(conn);
    let ws = loop {
        tokio::select! {
            ws = &mut conn => break ws?,
            c = ctrl.recv(), if !finish_requested => match c {
                Some(Ctrl::Finish) => finish_requested = true,
                _ => return Ok(None),
            },
        }
    };

    let (mut tx, mut rx) = ws.split();
    tx.send(Message::text(json!({"realtimeInput": {"activityStart": {}}}).to_string()))
        .await?;

    let mut pending: Vec<i16> = Vec::with_capacity(MAX_SAMPLES_PER_MESSAGE);
    let mut audio_open = true;
    let mut finished = false;
    let mut deadline = Instant::now() + Duration::from_secs(3600);
    let mut parts: Vec<String> = Vec::new();
    let mut heard_words = false;
    let mut no_speech = false;

    macro_rules! flush {
        () => {
            for chunk in pending.chunks(MAX_SAMPLES_PER_MESSAGE) {
                tx.send(audio_message(chunk)).await?;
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
            tx.send(Message::text(json!({"realtimeInput": {"activityEnd": {}}}).to_string()))
                .await?;
            finished = true;
            deadline = Instant::now() + FINAL_TIMEOUT;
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
                Some(Ok(Message::Close(frame))) => bail!(close_reason(frame)),
                Some(Ok(msg)) => {
                    let Some(v) = json_of(&msg) else { continue };
                    if let Some(err) = v.get("error") {
                        bail!("Gemini error: {err}");
                    }
                    let content = &v["serverContent"];
                    if content["interimInputTranscription"]["text"].is_string() {
                        heard_words = true;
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
                    }
                    let complete = content["turnComplete"].as_bool().unwrap_or(false)
                        || content["generationComplete"].as_bool().unwrap_or(false);
                    if complete && finished {
                        break;
                    }
                }
                Some(Err(e)) => return Err(anyhow!(e)),
                None => bail!("Gemini closed the connection"),
            },
            _ = sleep_until(deadline), if finished => {
                if no_speech && !heard_words {
                    let _ = tx.close().await;
                    return Ok(Some(String::new()));
                }
                bail!("Gemini took too long to answer")
            }
        }
    }
    let _ = tx.close().await;
    Ok(Some(parts.concat().trim().to_string()))
}
