//! Microphone capture, energy VAD, and whisper transcription.

mod audio;
mod filter;
mod model;
mod vad;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SizedSample};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

pub use model::ensure_model;

static SPEAKING: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone)]
pub enum VoiceEvent {
    Partial(String),
    Final(String),
    Level(f32),
    Error(String),
}

pub struct Listener {
    stop: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl Listener {
    pub fn start(
        model_path: impl AsRef<Path>,
        on: impl Fn(VoiceEvent) + Send + 'static,
    ) -> anyhow::Result<Self> {
        let path = model_path.as_ref().to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let muted = Arc::new(AtomicBool::new(false));
        let (boot_tx, boot_rx) = mpsc::channel();
        let stop_flag = stop.clone();
        let muted_flag = muted.clone();
        let join = thread::spawn(move || worker(path, on, stop_flag, muted_flag, boot_tx));
        match boot_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                stop,
                muted,
                join: Mutex::new(Some(join)),
            }),
            Ok(Err(err)) => {
                let _ = join.join();
                Err(err)
            }
            Err(_) => {
                let _ = join.join();
                anyhow::bail!("voice thread exited before it was ready");
            }
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.join.lock() {
            if let Some(join) = guard.take() {
                let _ = join.join();
            }
        }
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::SeqCst);
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.get_mut().ok().and_then(|guard| guard.take()) {
            let _ = join.join();
        }
    }
}

pub fn speak(text: &str) -> anyhow::Result<()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    let _hold = Speaking::arm();
    speak_os(text)
}

struct Speaking;

impl Speaking {
    fn arm() -> Self {
        SPEAKING.store(true, Ordering::SeqCst);
        Self
    }
}

impl Drop for Speaking {
    fn drop(&mut self) {
        SPEAKING.store(false, Ordering::SeqCst);
    }
}

fn worker(
    path: PathBuf,
    on: impl Fn(VoiceEvent),
    stop: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    boot: mpsc::Sender<anyhow::Result<()>>,
) {
    let ctx = match WhisperContext::new_with_params(&path, WhisperContextParameters::default()) {
        Ok(ctx) => ctx,
        Err(err) => {
            let _ = boot.send(Err(anyhow::anyhow!("whisper: {err}")));
            return;
        }
    };
    let mut state = match ctx.create_state() {
        Ok(state) => state,
        Err(err) => {
            let _ = boot.send(Err(anyhow::anyhow!("whisper: {err}")));
            return;
        }
    };
    let queue = Arc::new(audio::SampleQueue::new(48_000 * 20));
    let (stream, rate) = match open_mic(queue.clone()) {
        Ok(pair) => pair,
        Err(err) => {
            let _ = boot.send(Err(err));
            return;
        }
    };
    let _ = boot.send(Ok(()));
    listen(&mut state, &queue, rate, &on, &stop, &muted);
    drop(stream);
}

fn listen(
    state: &mut WhisperState,
    queue: &audio::SampleQueue,
    rate: u32,
    on: &impl Fn(VoiceEvent),
    stop: &AtomicBool,
    muted: &AtomicBool,
) {
    let mut pending = Vec::<f32>::new();
    let mut speech = Vec::<f32>::new();
    let mut chunk = Vec::<f32>::new();
    let mut detector = vad::Vad::new();
    let mut last_partial = Instant::now();
    let mut quiet;
    while !stop.load(Ordering::SeqCst) {
        queue.drain_into(&mut chunk);
        if chunk.is_empty() {
            thread::sleep(Duration::from_millis(10));
            continue;
        }
        if muted.load(Ordering::SeqCst) || SPEAKING.load(Ordering::SeqCst) {
            pending.clear();
            speech.clear();
            detector.reset();
            continue;
        }
        pending.extend(audio::resample_linear(&chunk, rate, 16_000));
        while pending.len() >= 320 {
            let frame: Vec<f32> = pending.drain(..320).collect();
            let step = detector.push(&frame);
            on(VoiceEvent::Level(step.rms));
            if step.started {
                speech.clear();
                last_partial = Instant::now();
            }
            if step.speaking {
                speech.extend_from_slice(&frame);
            }
            quiet = vad::near_silence(step.mean_rms, step.floor);
            if step.speaking
                && last_partial.elapsed() >= Duration::from_millis(500)
                && speech.len() >= 4_800
            {
                emit_text(state, &speech, true, quiet, on);
                last_partial = Instant::now();
            }
            if step.ended {
                if speech.len() >= 1_600 {
                    emit_text(state, &speech, false, quiet, on);
                }
                speech.clear();
            }
        }
    }
}

fn emit_text(
    state: &mut WhisperState,
    pcm: &[f32],
    partial: bool,
    quiet: bool,
    on: &impl Fn(VoiceEvent),
) {
    match transcribe(state, pcm) {
        Ok(text) => {
            if let Some(text) = filter::accept(&text, quiet) {
                if partial {
                    on(VoiceEvent::Partial(text));
                } else {
                    on(VoiceEvent::Final(text));
                }
            }
        }
        Err(err) => on(VoiceEvent::Error(err)),
    }
}

fn transcribe(state: &mut WhisperState, pcm: &[f32]) -> Result<String, String> {
    if pcm.len() < 1_600 {
        return Ok(String::new());
    }
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(4);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_single_segment(true);
    params.set_no_timestamps(true);
    params.set_suppress_blank(true);
    params.set_suppress_nst(true);
    params.set_language(Some("en"));
    state.full(params, pcm).map_err(|err| err.to_string())?;
    let mut text = String::new();
    let n = state.full_n_segments();
    for i in 0..n {
        if let Some(segment) = state.get_segment(i) {
            if let Ok(piece) = segment.to_str() {
                let piece = piece.trim();
                if piece.is_empty() {
                    continue;
                }
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(piece);
            }
        }
    }
    Ok(text)
}

fn open_mic(queue: Arc<audio::SampleQueue>) -> anyhow::Result<(cpal::Stream, u32)> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| anyhow::anyhow!("no microphone"))?;
    let supported = device
        .default_input_config()
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    let channels = supported.channels() as usize;
    let rate = supported.sample_rate();
    let format = supported.sample_format();
    let config = supported.config();
    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, config, channels, queue)?,
        cpal::SampleFormat::I16 => build::<i16>(&device, config, channels, queue)?,
        cpal::SampleFormat::U16 => build::<u16>(&device, config, channels, queue)?,
        cpal::SampleFormat::I32 => build::<i32>(&device, config, channels, queue)?,
        cpal::SampleFormat::F64 => build::<f64>(&device, config, channels, queue)?,
        other => anyhow::bail!("unsupported microphone format {other}"),
    };
    stream.play().map_err(|err| anyhow::anyhow!("{err}"))?;
    Ok((stream, rate))
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    queue: Arc<audio::SampleQueue>,
) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample + Sample + Copy,
    f32: FromSample<T>,
{
    let stream = device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                queue.push_mapped(data, channels, |sample| sample.to_sample());
            },
            |err| {
                let _ = err;
            },
            None,
        )
        .map_err(|err| anyhow::anyhow!("{err}"))?;
    Ok(stream)
}

fn speak_os(text: &str) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let status = Command::new("say")
            .arg(text)
            .stdin(Stdio::null())
            .status()?;
        if status.success() {
            return Ok(());
        }
        anyhow::bail!("say exited {status}");
    }
    #[cfg(target_os = "windows")]
    {
        let script = "Add-Type -AssemblyName System.Speech\n$s = New-Object System.Speech.Synthesis.SpeechSynthesizer\n$t = [Console]::In.ReadToEnd()\nif ($t) { $s.Speak($t) }\n";
        let mut child = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes())?;
        }
        let status = child.wait()?;
        if status.success() {
            return Ok(());
        }
        anyhow::bail!("speech exited {status}");
    }
    #[cfg(target_os = "linux")]
    {
        let status = Command::new("spd-say")
            .args(["--wait", text])
            .stdin(Stdio::null())
            .status()?;
        if status.success() {
            return Ok(());
        }
        anyhow::bail!("spd-say exited {status}");
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = text;
        anyhow::bail!("speech is not implemented on this OS");
    }
}
