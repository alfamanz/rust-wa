//! Rekaman pesan suara (mikrofon -> OGG Opus) dan pemutaran file `.opus` di dalam aplikasi.
//!
//! Semua codec memakai crate Rust murni `opus-pure`, tanpa ffmpeg/libopus.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use opus_pure::{Application, OggOpusReader, OpusEncoder, Trim, MAX_PACKET_SAMPLES};

const TARGET_RATE: u32 = 48_000;
const MAX_SECONDS: u64 = 300;

pub struct Recorder {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Result<(Vec<u8>, u32), String>>>,
}

impl Recorder {
    pub fn start() -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("rust-wa-rec".into())
            .spawn(move || record_thread(stop_thread))
            .map_err(|e| format!("Gagal memulai thread rekaman: {e}"))?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }

    /// Hentikan rekaman, lalu encode menjadi OGG Opus. Mengembalikan (bytes, durasi detik).
    pub fn stop(mut self) -> Result<(Vec<u8>, u32), String> {
        self.stop.store(true, Ordering::Relaxed);
        match self.handle.take() {
            Some(h) => h
                .join()
                .map_err(|_| "Thread rekaman berhenti tidak normal.".to_string())?,
            None => Err("Tidak ada rekaman aktif.".into()),
        }
    }

    pub fn cancel(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn record_thread(stop: Arc<AtomicBool>) -> Result<(Vec<u8>, u32), String> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| "Mikrofon tidak ditemukan.".to_string())?;
    let supported = device
        .default_input_config()
        .map_err(|e| format!("Gagal membaca konfigurasi mikrofon: {e}"))?;
    let sample_rate = supported.sample_rate().0;
    let channels = supported.channels() as usize;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let max_samples = (sample_rate as usize) * channels * MAX_SECONDS as usize;

    let buffer = Arc::new(Mutex::new(Vec::<f32>::new()));
    let err_buf = Arc::new(Mutex::new(None::<String>));
    let err_fn = {
        let err_buf = Arc::clone(&err_buf);
        move |err: cpal::StreamError| {
            if let Ok(mut e) = err_buf.lock() {
                *e = Some(err.to_string());
            }
        }
    };

    let buf = Arc::clone(&buffer);
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            &config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                if let Ok(mut b) = buf.lock() {
                    let room = max_samples.saturating_sub(b.len());
                    b.extend(data.iter().take(room).copied());
                }
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            &config,
            move |data: &[i16], _: &cpal::InputCallbackInfo| {
                if let Ok(mut b) = buf.lock() {
                    let room = max_samples.saturating_sub(b.len());
                    b.extend(data.iter().take(room).map(|&x| x as f32 / 32768.0));
                }
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_input_stream(
            &config,
            move |data: &[u16], _: &cpal::InputCallbackInfo| {
                if let Ok(mut b) = buf.lock() {
                    let room = max_samples.saturating_sub(b.len());
                    b.extend(
                        data.iter()
                            .take(room)
                            .map(|&x| (x as f32 - 32768.0) / 32768.0),
                    );
                }
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::I32 => device.build_input_stream(
            &config,
            move |data: &[i32], _: &cpal::InputCallbackInfo| {
                if let Ok(mut b) = buf.lock() {
                    let room = max_samples.saturating_sub(b.len());
                    b.extend(data.iter().take(room).map(|&x| x as f32 / 2_147_483_648.0));
                }
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::F64 => device.build_input_stream(
            &config,
            move |data: &[f64], _: &cpal::InputCallbackInfo| {
                if let Ok(mut b) = buf.lock() {
                    let room = max_samples.saturating_sub(b.len());
                    b.extend(data.iter().take(room).map(|&x| x as f32));
                }
            },
            err_fn,
            None,
        ),
        other => return Err(format!("Format sampel mikrofon tidak didukung: {other:?}")),
    }
    .map_err(|e| format!("Gagal membuka mikrofon: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("Gagal memulai mikrofon: {e}"))?;

    let max_frames = (sample_rate as usize) * MAX_SECONDS as usize;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
        let frames = buffer.lock().map(|b| b.len() / channels).unwrap_or(0);
        if frames >= max_frames {
            break;
        }
    }
    drop(stream);

    if let Some(err) = err_buf.lock().ok().and_then(|e| e.clone()) {
        log::warn!("microphone stream error: {err}");
    }

    let raw = buffer.lock().map(|b| b.clone()).unwrap_or_default();
    if raw.len() < channels * (sample_rate as usize / 10).max(1) {
        return Err("Rekaman terlalu pendek.".into());
    }

    let mono: Vec<f32> = if channels > 1 {
        raw.chunks(channels)
            .map(|c| c.iter().sum::<f32>() / channels as f32)
            .collect()
    } else {
        raw
    };
    let pcm = if sample_rate == TARGET_RATE {
        mono
    } else {
        resample_linear(&mono, sample_rate, TARGET_RATE)
    };

    let mut encoder = OpusEncoder::new(TARGET_RATE as i32, 1, Application::Voip)
        .map_err(|e| format!("Gagal membuat encoder Opus: {e}"))?;
    encoder.bitrate_bps = 24_000;
    let ogg: Vec<u8> = encoder
        .encode_ogg(&pcm, Vec::new())
        .map_err(|e| format!("Gagal encode Opus: {e}"))?;
    if ogg.is_empty() {
        return Err("Encoder Opus menghasilkan file kosong.".into());
    }
    let secs = ((pcm.len() as f64) / TARGET_RATE as f64).ceil().max(1.0) as u32;
    Ok((ogg, secs.min(MAX_SECONDS as u32)))
}

fn resample_linear(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if input.is_empty() || from == 0 || to == 0 {
        return Vec::new();
    }
    if from == to {
        return input.to_vec();
    }
    let ratio = to as f64 / from as f64;
    let out_len = ((input.len() as f64) * ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src = i as f64 / ratio;
        let idx = src.floor() as usize;
        let frac = (src - idx as f64) as f32;
        let a = input.get(idx).copied().unwrap_or(0.0);
        let b = input.get(idx + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac);
    }
    out
}

fn remap_channels(input: &[f32], from: usize, to: usize) -> Vec<f32> {
    if from == to || from == 0 || to == 0 {
        return input.to_vec();
    }
    let frames = input.len() / from;
    let mut out = Vec::with_capacity(frames * to);
    for frame in input.chunks(from) {
        if to == 1 {
            out.push(frame.iter().sum::<f32>() / from as f32);
        } else if from == 1 {
            let v = frame[0];
            out.extend(std::iter::repeat(v).take(to));
        } else {
            for c in 0..to {
                out.push(frame.get(c).copied().unwrap_or(0.0));
            }
        }
    }
    out
}

fn resample_interleaved(input: &[f32], channels: usize, from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() || channels == 0 {
        return input.to_vec();
    }
    let frames = input.len() / channels;
    let mut per_channel: Vec<Vec<f32>> = Vec::with_capacity(channels);
    for c in 0..channels {
        let ch: Vec<f32> = (0..frames).map(|i| input[i * channels + c]).collect();
        per_channel.push(resample_linear(&ch, from, to));
    }
    let out_frames = per_channel.first().map(|v| v.len()).unwrap_or(0);
    let mut out = Vec::with_capacity(out_frames * channels);
    for i in 0..out_frames {
        for ch in &per_channel {
            out.push(ch.get(i).copied().unwrap_or(0.0));
        }
    }
    out
}

pub struct Player {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Player {
    pub fn is_finished(&self) -> bool {
        self.done.load(Ordering::Relaxed)
            || self
                .handle
                .as_ref()
                .map(|h| h.is_finished())
                .unwrap_or(true)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Putar file OGG Opus di thread terpisah. Mengembalikan `Player` untuk memantau/menghentikan.
pub fn play_opus(path: &str) -> Result<Player, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let stop_t = Arc::clone(&stop);
    let done_t = Arc::clone(&done);
    let path = path.to_string();
    let handle = std::thread::Builder::new()
        .name("rust-wa-play".into())
        .spawn(move || {
            if let Err(e) = play_thread(&path, &stop_t) {
                log::warn!("playback error: {e}");
            }
            done_t.store(true, Ordering::Relaxed);
        })
        .map_err(|e| format!("Gagal memulai pemutar: {e}"))?;
    Ok(Player {
        stop,
        done,
        handle: Some(handle),
    })
}

fn play_thread(path: &str, stop: &Arc<AtomicBool>) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Gagal membuka file: {e}"))?;
    let mut reader =
        OggOpusReader::new(std::io::BufReader::new(file)).map_err(|e| format!("{e}"))?;
    let channels = reader.head().channel_count as usize;
    if channels == 0 {
        return Err("Jumlah channel tidak valid.".into());
    }
    let mut decoder = reader
        .head()
        .decoder(TARGET_RATE as i32)
        .map_err(|e| format!("{e}"))?;
    let mut trim =
        Trim::new(reader.head(), TARGET_RATE as i32, channels).map_err(|e| format!("{e}"))?;

    let mut block = vec![0.0f32; MAX_PACKET_SAMPLES * channels];
    let mut pcm: Vec<f32> = Vec::new();
    for packet in reader.packets() {
        let packet = packet.map_err(|e| format!("{e}"))?;
        let n = decoder
            .decode(&packet.data, MAX_PACKET_SAMPLES, &mut block)
            .map_err(|e| format!("{e}"))?;
        let kept = trim.keep(&packet, &block[..n * channels]);
        pcm.extend_from_slice(kept);
    }
    if pcm.is_empty() {
        return Err("Audio kosong.".into());
    }

    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "Perangkat output audio tidak ditemukan.".to_string())?;
    let supported = device
        .default_output_config()
        .map_err(|e| format!("Gagal membaca konfigurasi speaker: {e}"))?;
    let out_rate = supported.sample_rate().0;
    let out_channels = supported.channels() as usize;
    let out_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    let mapped = remap_channels(&pcm, channels, out_channels);
    let samples = resample_interleaved(&mapped, out_channels, TARGET_RATE, out_rate);
    let total = samples.len();
    if total == 0 {
        return Err("Audio kosong.".into());
    }
    let samples = Arc::new(samples);
    let cursor = Arc::new(AtomicUsize::new(0));

    let err_fn = |err| log::warn!("output stream error: {err}");
    let stream = match out_format {
        cpal::SampleFormat::F32 => {
            let cursor = Arc::clone(&cursor);
            let samples = Arc::clone(&samples);
            device.build_output_stream(
                &config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    let start = cursor.fetch_add(data.len(), Ordering::Relaxed);
                    if start >= total {
                        for d in data.iter_mut() {
                            *d = 0.0;
                        }
                        return;
                    }
                    let end = (start + data.len()).min(total);
                    let n = end - start;
                    data[..n].copy_from_slice(&samples[start..end]);
                    for d in &mut data[n..] {
                        *d = 0.0;
                    }
                },
                err_fn,
                None,
            )
        }
        cpal::SampleFormat::I16 => {
            let cursor = Arc::clone(&cursor);
            let samples = Arc::clone(&samples);
            device.build_output_stream(
                &config,
                move |data: &mut [i16], _: &cpal::OutputCallbackInfo| {
                    let start = cursor.fetch_add(data.len(), Ordering::Relaxed);
                    for (i, d) in data.iter_mut().enumerate() {
                        let v = start
                            .checked_add(i)
                            .and_then(|idx| samples.get(idx).copied())
                            .unwrap_or(0.0);
                        *d = (v.clamp(-1.0, 1.0) * 32767.0) as i16;
                    }
                },
                err_fn,
                None,
            )
        }
        cpal::SampleFormat::U16 => {
            let cursor = Arc::clone(&cursor);
            let samples = Arc::clone(&samples);
            device.build_output_stream(
                &config,
                move |data: &mut [u16], _: &cpal::OutputCallbackInfo| {
                    let start = cursor.fetch_add(data.len(), Ordering::Relaxed);
                    for (i, d) in data.iter_mut().enumerate() {
                        let v = start
                            .checked_add(i)
                            .and_then(|idx| samples.get(idx).copied())
                            .unwrap_or(0.0);
                        *d = ((v.clamp(-1.0, 1.0) * 32767.0) as i32 + 32768) as u16;
                    }
                },
                err_fn,
                None,
            )
        }
        cpal::SampleFormat::I32 => {
            let cursor = Arc::clone(&cursor);
            let samples = Arc::clone(&samples);
            device.build_output_stream(
                &config,
                move |data: &mut [i32], _: &cpal::OutputCallbackInfo| {
                    let start = cursor.fetch_add(data.len(), Ordering::Relaxed);
                    for (i, d) in data.iter_mut().enumerate() {
                        let v = start
                            .checked_add(i)
                            .and_then(|idx| samples.get(idx).copied())
                            .unwrap_or(0.0);
                        *d = (v.clamp(-1.0, 1.0) * 2_147_483_647.0) as i32;
                    }
                },
                err_fn,
                None,
            )
        }
        other => return Err(format!("Format output speaker tidak didukung: {other:?}")),
    }
    .map_err(|e| format!("Gagal membuka speaker: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("Gagal memutar audio: {e}"))?;
    while !stop.load(Ordering::Relaxed) {
        if cursor.load(Ordering::Relaxed) >= total {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    drop(stream);
    Ok(())
}
