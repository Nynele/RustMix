//! Real-time background microphone capture & DSP telemetry worker for the
//! live Material 3 Expressive Mic Audio Reactor.
//!
//! Uses `rustmix_audio::AudioCaptureStream` and `rustmix_dsp::MicDspChain`.
//! Only runs while the user is actively viewing the **Mic** page so idle CPU on
//! other views stays at **0%**.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rustmix_audio::AudioCaptureStream;
use rustmix_dsp::{MicDspChain, MicDspConfig};

pub const REACTOR_BARS: usize = 56;
const DEFAULT_SAMPLE_RATE: u32 = 48_000;

/// Snapshot rendered by the live Mic Audio Reactor canvas.
#[derive(Clone, Debug)]
pub struct MicReactorSnapshot {
    pub active: bool,
    pub error: Option<String>,
    /// Rolling processed output bars (`0.0..=1.0`, newest on the right).
    pub bars: Vec<f32>,
    pub input_db: f32,
    pub output_db: f32,
    pub noise_floor_db: f32,
    pub gate_open: bool,
    pub comp_gr_db: f32,
}

impl Default for MicReactorSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            error: None,
            bars: vec![0.0; REACTOR_BARS],
            input_db: -96.0,
            output_db: -96.0,
            noise_floor_db: -60.0,
            gate_open: false,
            comp_gr_db: 0.0,
        }
    }
}

struct SharedState {
    config: MicDspConfig,
    device_id: Option<String>,
    snapshot: MicReactorSnapshot,
}

/// Handle owning the background capture thread; dropping it stops capture cleanly.
pub struct MicReactorHandle {
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<SharedState>>,
    join: Option<JoinHandle<()>>,
}

fn db_to_bar(db: f32) -> f32 {
    // Map -60 dBFS..0 dBFS cleanly into 0.0..=1.0 for expressive bar height.
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

impl MicReactorHandle {
    pub fn spawn(device_id: Option<String>, config: MicDspConfig) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(SharedState {
            config,
            device_id,
            snapshot: MicReactorSnapshot::default(),
        }));
        let stop_bg = Arc::clone(&stop);
        let shared_bg = Arc::clone(&shared);

        let join = thread::Builder::new()
            .name("rustmix-m3-mic-reactor".to_string())
            .spawn(move || run_capture_loop(&stop_bg, &shared_bg))
            .ok();

        Self { stop, shared, join }
    }

    pub fn update_config(&self, config: MicDspConfig) {
        if let Ok(mut s) = self.shared.lock() {
            s.config = config;
        }
    }

    pub fn snapshot(&self) -> MicReactorSnapshot {
        self.shared.lock().map_or_default(|s| s.snapshot.clone())
    }
}

impl Drop for MicReactorHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

fn run_capture_loop(stop: &AtomicBool, shared: &Arc<Mutex<SharedState>>) {
    let (device_id, initial_cfg) = match shared.lock() {
        Ok(s) => (s.device_id.clone(), s.config.clone()),
        Err(_) => return,
    };

    let stream = match AudioCaptureStream::open(device_id.as_deref()) {
        Ok(s) => s,
        Err(err) => {
            if let Ok(mut s) = shared.lock() {
                s.snapshot.error = Some(err.to_string());
                s.snapshot.active = false;
            }
            return;
        }
    };

    let mut dsp = match MicDspChain::new(DEFAULT_SAMPLE_RATE, &initial_cfg) {
        Ok(c) => c,
        Err(err) => {
            if let Ok(mut s) = shared.lock() {
                s.snapshot.error = Some(err.to_string());
                s.snapshot.active = false;
            }
            return;
        }
    };

    if let Ok(mut s) = shared.lock() {
        s.snapshot.active = true;
        s.snapshot.error = None;
    }

    let mut ring: VecDeque<f32> = VecDeque::from(vec![0.0; REACTOR_BARS]);
    let mut raw: Vec<f32> = Vec::with_capacity(4096);
    let mut mono: Vec<f32> = Vec::with_capacity(2048);
    let mut last_peak = 0.0_f32;

    while !stop.load(Ordering::Relaxed) {
        if let Ok(s) = shared.lock() {
            dsp.set_config(&s.config);
        }

        raw.clear();
        stream.drain_samples(&mut raw);
        if !raw.is_empty() {
            // AudioCaptureStream delivers interleaved stereo f32 frames.
            mono.clear();
            for chunk in raw.as_chunks::<2>().0 {
                mono.push(f32::midpoint(chunk[0], chunk[1]));
            }
            if !mono.is_empty() {
                dsp.process_buffer(&mut mono);
                let meters = dsp.meters();
                let bar = db_to_bar(meters.output_peak_db.max(meters.output_rms_db));
                last_peak = bar.max(last_peak * 0.72);
                ring.pop_front();
                ring.push_back(last_peak);

                if let Ok(mut s) = shared.lock() {
                    s.snapshot.bars = ring.iter().copied().collect();
                    s.snapshot.input_db = meters.input_peak_db;
                    s.snapshot.output_db = meters.output_peak_db;
                    s.snapshot.noise_floor_db = meters.noise_floor_db;
                    s.snapshot.gate_open = meters.gate_open;
                    s.snapshot.comp_gr_db = meters.compressor_gain_reduction_db;
                }
            }
        } else {
            last_peak *= 0.82;
            ring.pop_front();
            ring.push_back(last_peak);
            if let Ok(mut s) = shared.lock() {
                s.snapshot.bars = ring.iter().copied().collect();
                s.snapshot.active = stream.is_healthy();
            }
        }

        thread::sleep(Duration::from_millis(28));
    }
}
