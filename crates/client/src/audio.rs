use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
use d_remote_protocol::AudioFramePacket;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tracing::{debug, warn};

/// Captures system playback audio on the Host via Windows WASAPI Loopback.
/// Runs its `!Send` `cpal::Stream` on a dedicated thread so `AudioCapturer` is `Send`.
pub struct AudioCapturer {
    stop_tx: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl AudioCapturer {
    pub fn start(
        enabled: Arc<AtomicBool>,
        tx: mpsc::Sender<AudioFramePacket>,
    ) -> Result<Self> {
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<()>>(1);

        let thread = std::thread::spawn(move || {
            let init = (|| -> Result<cpal::Stream> {
                let host = cpal::default_host();
                let device = host.default_output_device().ok_or_else(|| {
                    anyhow!("no default audio output device found for loopback capture")
                })?;
                let supported = device.default_output_config()?;
                let sample_rate = supported.sample_rate().0;
                let channels = supported.channels();
                let sample_format = supported.sample_format();
                let config: cpal::StreamConfig = supported.into();

                let target_samples = ((sample_rate as usize * channels as usize) / 40).max(512);
                let acc = Arc::new(Mutex::new(Vec::<u8>::with_capacity(target_samples * 2)));
                let err_fn = |err| warn!("WASAPI loopback capture error: {}", err);

                let stream = match sample_format {
                    SampleFormat::F32 => {
                        let acc_c = Arc::clone(&acc);
                        device.build_input_stream(
                            &config,
                            move |data: &[f32], _| {
                                if !enabled.load(Ordering::Relaxed) {
                                    return;
                                }
                                let mut buf = acc_c.lock().unwrap();
                                for &s in data {
                                    let i16_val = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
                                    buf.extend_from_slice(&i16_val.to_le_bytes());
                                }
                                if buf.len() >= target_samples * 2 {
                                    let pcm16_le = std::mem::take(&mut *buf);
                                    let _ = tx.try_send(AudioFramePacket {
                                        sample_rate,
                                        channels,
                                        pcm16_le,
                                    });
                                }
                            },
                            err_fn,
                            None,
                        )?
                    }
                    SampleFormat::I16 => {
                        let acc_c = Arc::clone(&acc);
                        device.build_input_stream(
                            &config,
                            move |data: &[i16], _| {
                                if !enabled.load(Ordering::Relaxed) {
                                    return;
                                }
                                let mut buf = acc_c.lock().unwrap();
                                for &s in data {
                                    buf.extend_from_slice(&s.to_le_bytes());
                                }
                                if buf.len() >= target_samples * 2 {
                                    let pcm16_le = std::mem::take(&mut *buf);
                                    let _ = tx.try_send(AudioFramePacket {
                                        sample_rate,
                                        channels,
                                        pcm16_le,
                                    });
                                }
                            },
                            err_fn,
                            None,
                        )?
                    }
                    other => {
                        return Err(anyhow!("unsupported loopback sample format: {:?}", other));
                    }
                };

                stream.play()?;
                debug!(
                    "WASAPI loopback capture started ({} Hz, {} ch)",
                    sample_rate, channels
                );
                Ok(stream)
            })();

            match init {
                Ok(stream) => {
                    let _ = ready_tx.send(Ok(()));
                    let _ = stop_rx.recv();
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        });

        ready_rx
            .recv()
            .map_err(|_| anyhow!("audio capture thread exited unexpectedly"))??;

        Ok(Self {
            stop_tx: Some(stop_tx),
            thread: Some(thread),
        })
    }
}

impl Drop for AudioCapturer {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

/// Low-latency audio player on the Viewer side (`Send`-safe wrapper around `cpal::Stream`).
pub struct AudioPlayer {
    stop_tx: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    queue: Arc<Mutex<VecDeque<f32>>>,
    out_rate: u32,
    out_channels: u16,
}

impl AudioPlayer {
    pub fn start() -> Result<Self> {
        let queue: Arc<Mutex<VecDeque<f32>>> =
            Arc::new(Mutex::new(VecDeque::with_capacity(16384)));
        let q_thread = Arc::clone(&queue);
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(u32, u16)>>(1);

        let thread = std::thread::spawn(move || {
            let init = (|| -> Result<(cpal::Stream, u32, u16)> {
                let host = cpal::default_host();
                let device = host
                    .default_output_device()
                    .ok_or_else(|| anyhow!("no audio output device on viewer"))?;
                let supported = device.default_output_config()?;
                let out_rate = supported.sample_rate().0;
                let out_channels = supported.channels();
                let sample_format = supported.sample_format();
                let config: cpal::StreamConfig = supported.into();

                let err_fn = |err| warn!("audio playback error: {}", err);

                let stream = match sample_format {
                    SampleFormat::F32 => {
                        let q = Arc::clone(&q_thread);
                        device.build_output_stream(
                            &config,
                            move |out: &mut [f32], _| {
                                let mut guard = q.lock().unwrap();
                                for slot in out.iter_mut() {
                                    *slot = guard.pop_front().unwrap_or(0.0);
                                }
                            },
                            err_fn,
                            None,
                        )?
                    }
                    SampleFormat::I16 => {
                        let q = Arc::clone(&q_thread);
                        device.build_output_stream(
                            &config,
                            move |out: &mut [i16], _| {
                                let mut guard = q.lock().unwrap();
                                for slot in out.iter_mut() {
                                    let s = guard.pop_front().unwrap_or(0.0);
                                    *slot = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
                                }
                            },
                            err_fn,
                            None,
                        )?
                    }
                    other => {
                        return Err(anyhow!("unsupported playback sample format: {:?}", other));
                    }
                };

                stream.play()?;
                debug!(
                    "Viewer audio playback started ({} Hz, {} ch)",
                    out_rate, out_channels
                );
                Ok((stream, out_rate, out_channels))
            })();

            match init {
                Ok((stream, out_rate, out_channels)) => {
                    let _ = ready_tx.send(Ok((out_rate, out_channels)));
                    let _ = stop_rx.recv();
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        });

        let (out_rate, out_channels) = ready_rx
            .recv()
            .map_err(|_| anyhow!("audio playback thread exited unexpectedly"))??;

        Ok(Self {
            stop_tx: Some(stop_tx),
            thread: Some(thread),
            queue,
            out_rate,
            out_channels,
        })
    }

    /// Push incoming PCM16 audio frame from Host into the playback buffer.
    pub fn push_packet(&self, pkt: &AudioFramePacket) {
        if pkt.channels == 0 || pkt.sample_rate == 0 || pkt.pcm16_le.len() < 2 {
            return;
        }
        let in_ch = pkt.channels as usize;
        let out_ch = self.out_channels as usize;
        let total_i16 = pkt.pcm16_le.len() / 2;
        let in_frames = total_i16 / in_ch;
        if in_frames == 0 {
            return;
        }

        let mut samples = Vec::with_capacity(total_i16);
        for chunk in pkt.pcm16_le.chunks_exact(2) {
            let v = i16::from_le_bytes([chunk[0], chunk[1]]);
            samples.push(v as f32 / 32768.0);
        }

        let ratio = pkt.sample_rate as f64 / self.out_rate as f64;
        let out_frames = ((in_frames as f64) / ratio).round().max(1.0) as usize;

        let mut guard = self.queue.lock().unwrap();
        let max_buffered = (self.out_rate as usize * out_ch) / 4;
        if guard.len() > max_buffered {
            let drain_count = guard.len() - max_buffered / 2;
            guard.drain(..drain_count);
        }

        for f in 0..out_frames {
            let src_f = ((f as f64) * ratio).floor() as usize;
            let src_f = src_f.min(in_frames - 1);
            for ch in 0..out_ch {
                let src_ch = ch.min(in_ch - 1);
                guard.push_back(samples[src_f * in_ch + src_ch]);
            }
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}
