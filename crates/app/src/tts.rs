//! Text-to-speech synthesis service supporting OpenAI-compatible HTTP endpoints and local CLI engines.
//!
//! 1. Responsibility: Synthesizes and plays spoken audio for persona `VoiceMetadata`, with cancellation.
//! 2. Why it exists: Gives `AppRuntime` non-blocking, stoppable voice playback across HTTP and local engines.
//! 3. Architectural boundaries: Application-layer audio playback adapter; no UI or database dependencies.
//! 4. Dependencies: `companion_core`, `reqwest`, `tokio`, `tokio_util`, `tracing`, `std::process`.
//! 5. Relationships: Owned by `AppRuntime` and invoked from command/turn handlers.

use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use companion_core::VoiceMetadata;
use tokio_util::sync::CancellationToken;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
struct ActiveChild {
    generation: u64,
    child: Child,
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Non-blocking text-to-speech service supporting OpenAI-compatible HTTP endpoints and local CLI engines.
#[derive(Debug, Clone)]
pub struct TtsService {
    /// Optional configured base URL for OpenAI-compatible speech synthesis.
    tts_base_url: Option<String>,
    /// Shared HTTP client for speech synthesis requests.
    client: reqwest::Client,
    /// Currently playing child process, if any.
    active_child: Arc<Mutex<Option<ActiveChild>>>,
    /// Cancellation token for the active async speech task, if any.
    active_cancel: Arc<Mutex<Option<CancellationToken>>>,
    /// Monotonic generation counter to prevent stale task cleanup from clobbering newer playback.
    generation: Arc<AtomicU64>,
}

impl TtsService {
    /// Creates a new `TtsService` with an optional OpenAI-compatible base URL.
    pub fn new(tts_base_url: Option<String>) -> Self {
        let tts_base_url = tts_base_url
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_default();

        Self {
            tts_base_url,
            client,
            active_child: Arc::new(Mutex::new(None)),
            active_cancel: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Cancels any active synthesis task and terminates any active audio playback process.
    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);

        if let Ok(mut guard) = self.active_cancel.lock()
            && let Some(token) = guard.take()
        {
            token.cancel();
        }

        if let Ok(mut guard) = self.active_child.lock()
            && let Some(mut active) = guard.take()
        {
            let _ = active.child.kill();
            let _ = active.child.wait();
        }
    }

    /// Builds deterministic `(program, args)` for local CLI TTS synthesis.
    pub fn build_system_command_args(
        voice: &VoiceMetadata,
        text: &str,
    ) -> (&'static str, Vec<String>) {
        let rate = sanitize_rate(voice.speaking_rate);
        let wpm = (175.0_f32 * rate).round().clamp(80.0, 400.0) as u32;
        let voice_id = voice.voice_id.trim();

        match voice.provider_label.trim().to_ascii_lowercase().as_str() {
            "spd-say" => {
                let spd_rate = ((rate - 1.0) * 100.0).round().clamp(-100.0, 100.0) as i32;
                let mut args = vec!["-r".to_owned(), spd_rate.to_string()];
                if !voice_id.is_empty() {
                    args.push("-y".to_owned());
                    args.push(voice_id.to_owned());
                }
                args.push("--".to_owned());
                args.push(text.to_owned());
                ("spd-say", args)
            }
            "flite" => {
                let mut args = Vec::new();
                if !voice_id.is_empty() {
                    args.push("-voice".to_owned());
                    args.push(voice_id.to_owned());
                }
                args.push("-t".to_owned());
                args.push(text.to_owned());
                ("flite", args)
            }
            _ => {
                let mut args = vec!["-s".to_owned(), wpm.to_string()];
                if !voice_id.is_empty() {
                    args.push("-v".to_owned());
                    args.push(voice_id.to_owned());
                }
                args.push("--".to_owned());
                args.push(text.to_owned());
                ("espeak-ng", args)
            }
        }
    }

    /// Speaks `text` asynchronously using the provider and parameters configured in `voice`.
    pub fn speak(&self, text: &str, voice: &VoiceMetadata) {
        self.stop();

        if text.trim().is_empty() {
            return;
        }

        let provider = voice.provider_label.trim().to_ascii_lowercase();
        if provider.is_empty() || provider == "none" {
            return;
        }

        let session_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let cancel = CancellationToken::new();
        if let Ok(mut guard) = self.active_cancel.lock()
            && let Some(prev) = guard.replace(cancel.clone())
        {
            prev.cancel();
        }

        if is_http_provider(&provider) {
            let base_url = if provider.starts_with("http://") || provider.starts_with("https://") {
                Some(voice.provider_label.trim().to_owned())
            } else {
                self.tts_base_url.clone().or_else(|| {
                    std::env::var("COMPANION_TTS_URL")
                        .ok()
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                })
            };

            let service = self.clone();
            let voice = voice.clone();
            let text = text.to_owned();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(service.run_http_session(base_url, voice, text, session_gen, cancel));
            } else {
                std::thread::spawn(move || {
                    match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(rt) => rt.block_on(service.run_http_session(
                            base_url,
                            voice,
                            text,
                            session_gen,
                            cancel,
                        )),
                        Err(err) => {
                            tracing::warn!(error = %err, "failed to start local tokio runtime for TTS");
                            if !cancel.is_cancelled() {
                                service.run_local_blocking(&voice, &text, session_gen, &cancel);
                            }
                        }
                    }
                });
            }
            return;
        }

        let Some(child) = spawn_local_tts_process(voice, text) else {
            return;
        };
        if !self.store_child(session_gen, &cancel, child) {
            return;
        }

        let service = self.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(move || service.wait_child_blocking(session_gen, &cancel));
        } else {
            std::thread::spawn(move || service.wait_child_blocking(session_gen, &cancel));
        }
    }

    async fn run_http_session(
        self,
        base_url: Option<String>,
        voice: VoiceMetadata,
        text: String,
        session_gen: u64,
        cancel: CancellationToken,
    ) {
        if cancel.is_cancelled() || self.generation.load(Ordering::SeqCst) != session_gen {
            return;
        }
        if let Some(url) = base_url
            && self
                .try_play_http_speech(&url, &voice, &text, session_gen, &cancel)
                .await
        {
            return;
        }
        if cancel.is_cancelled() || self.generation.load(Ordering::SeqCst) != session_gen {
            return;
        }
        if let Some(child) = spawn_local_tts_process(&voice, &text)
            && self.store_child(session_gen, &cancel, child)
        {
            self.wait_child_async(session_gen, &cancel).await;
        }
    }

    async fn try_play_http_speech(
        &self,
        base_url: &str,
        voice: &VoiceMetadata,
        text: &str,
        session_gen: u64,
        cancel: &CancellationToken,
    ) -> bool {
        let endpoint = format!("{}/v1/audio/speech", base_url.trim_end_matches('/'));
        let body = build_speech_request_json(voice, text);

        let response = tokio::select! {
            () = cancel.cancelled() => return true,
            res = self.client.post(&endpoint).header("Content-Type", "application/json").body(body).send() => res,
        };
        let resp = match response {
            Ok(resp) if resp.status().is_success() => resp,
            Ok(resp) => {
                tracing::warn!(status = %resp.status(), endpoint, "TTS HTTP endpoint returned error status");
                return false;
            }
            Err(err) => {
                tracing::warn!(error = %err, endpoint, "TTS HTTP request failed");
                return false;
            }
        };

        let bytes = tokio::select! {
            () = cancel.cancelled() => return true,
            res = resp.bytes() => res,
        };
        let audio_bytes = match bytes {
            Ok(data) if !data.is_empty() => data,
            Ok(_) => {
                tracing::warn!(endpoint, "TTS HTTP endpoint returned empty audio body");
                return false;
            }
            Err(err) => {
                tracing::warn!(error = %err, endpoint, "failed to read TTS HTTP response bytes");
                return false;
            }
        };

        if cancel.is_cancelled() || self.generation.load(Ordering::SeqCst) != session_gen {
            return true;
        }

        let temp_path = next_temp_audio_path();
        if let Err(err) = tokio::fs::write(&temp_path, &audio_bytes).await {
            tracing::warn!(error = %err, path = %temp_path.display(), "failed to write TTS temp file");
            return false;
        }
        let _temp_guard = TempFileGuard(temp_path.clone());

        let Some(child) = spawn_audio_player(&temp_path) else {
            tracing::warn!(
                "no supported audio player (pw-play, paplay, aplay, ffplay) found; falling back"
            );
            return false;
        };

        if self.store_child(session_gen, cancel, child) {
            self.wait_child_async(session_gen, cancel).await;
        }
        true
    }

    fn run_local_blocking(
        &self,
        voice: &VoiceMetadata,
        text: &str,
        session_gen: u64,
        cancel: &CancellationToken,
    ) {
        let Some(child) = spawn_local_tts_process(voice, text) else {
            return;
        };
        if self.store_child(session_gen, cancel, child) {
            self.wait_child_blocking(session_gen, cancel);
        }
    }

    fn store_child(&self, session_gen: u64, cancel: &CancellationToken, mut child: Child) -> bool {
        if let Ok(mut guard) = self.active_child.lock() {
            if cancel.is_cancelled() || self.generation.load(Ordering::SeqCst) != session_gen {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            if let Some(mut prev) = guard.replace(ActiveChild {
                generation: session_gen,
                child,
            }) {
                let _ = prev.child.kill();
                let _ = prev.child.wait();
            }
            true
        } else {
            let _ = child.kill();
            let _ = child.wait();
            false
        }
    }

    async fn wait_child_async(&self, session_gen: u64, cancel: &CancellationToken) {
        loop {
            if self.poll_or_kill_child(session_gen, cancel) {
                break;
            }
            tokio::select! {
                () = cancel.cancelled() => {}
                () = tokio::time::sleep(Duration::from_millis(30)) => {}
            }
        }
    }

    fn wait_child_blocking(&self, session_gen: u64, cancel: &CancellationToken) {
        loop {
            if self.poll_or_kill_child(session_gen, cancel) {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn poll_or_kill_child(&self, session_gen: u64, cancel: &CancellationToken) -> bool {
        let should_cancel =
            cancel.is_cancelled() || self.generation.load(Ordering::SeqCst) != session_gen;
        let Ok(mut guard) = self.active_child.lock() else {
            return true;
        };
        let Some(active) = guard.as_mut() else {
            return true;
        };
        if active.generation != session_gen {
            return true;
        }
        if should_cancel {
            if let Some(mut taken) = guard.take() {
                let _ = taken.child.kill();
                let _ = taken.child.wait();
            }
            return true;
        }
        match active.child.try_wait() {
            Ok(Some(_)) | Err(_) => {
                let _ = guard.take();
                true
            }
            Ok(None) => false,
        }
    }
}

fn sanitize_rate(rate: f32) -> f32 {
    if rate.is_nan() {
        1.0
    } else {
        rate.clamp(0.5, 2.0)
    }
}

fn is_http_provider(provider: &str) -> bool {
    provider == "kokoro"
        || provider == "openai"
        || provider == "http"
        || provider.starts_with("http://")
        || provider.starts_with("https://")
}

fn json_escape(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\x08' => escaped.push_str("\\b"),
            '\x0c' => escaped.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped
}

fn build_speech_request_json(voice: &VoiceMetadata, text: &str) -> String {
    let voice_id = voice.voice_id.trim();
    let resolved_voice = if voice_id.is_empty() {
        "af_sky"
    } else {
        voice_id
    };
    let speed = sanitize_rate(voice.speaking_rate);
    format!(
        "{{\"model\":\"kokoro\",\"input\":\"{}\",\"voice\":\"{}\",\"speed\":{}}}",
        json_escape(text),
        json_escape(resolved_voice),
        speed
    )
}

fn next_temp_audio_path() -> PathBuf {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    std::env::temp_dir().join(format!("companion_tts_{pid}_{seq}.wav"))
}

fn resolve_program(prog: &'static str) -> &'static str {
    if prog == "espeak-ng" && Path::new("/usr/bin/espeak-ng").exists() {
        "/usr/bin/espeak-ng"
    } else {
        prog
    }
}

fn spawn_local_tts_process(voice: &VoiceMetadata, text: &str) -> Option<Child> {
    let (prog, args) = TtsService::build_system_command_args(voice, text);
    let program = resolve_program(prog);
    match Command::new(program)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => Some(child),
        Err(err) => {
            tracing::warn!(program, error = %err, "failed to spawn local TTS process");
            None
        }
    }
}

fn spawn_audio_player(path: &Path) -> Option<Child> {
    let path_str = path.to_string_lossy().into_owned();
    for player in ["pw-play", "paplay", "aplay", "ffplay"] {
        let mut cmd = Command::new(player);
        if player == "ffplay" {
            cmd.args(["-nodisp", "-autoexit", "-loglevel", "quiet", &path_str]);
        } else {
            cmd.arg(&path_str);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match cmd.spawn() {
            Ok(child) => return Some(child),
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => {
                tracing::debug!(player, error = %err, "audio player spawn failed");
                continue;
            }
        }
    }
    None
}
