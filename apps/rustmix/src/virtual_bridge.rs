//! Connects `rustmix-virtual` (`VirtualAudioHost`) to the single canonical
//! WASAPI streams from `rustmix-audio` (`AudioRenderStream`, `AudioCaptureStream`)
//! and the real DSP processors from `rustmix-dsp` (`ParametricEqProcessor`, `MicDspChain`).

use std::sync::{Arc, Mutex};

use rustmix_audio::{AudioCaptureStream, AudioRenderStream};
use rustmix_core::ParametricEq;
use rustmix_dsp::{MicDspChain, MicDspConfig, ParametricEqProcessor};
use rustmix_virtual::{
    ChannelDspHook, DEFAULT_SAMPLE_RATE, HostConfig, MicDspHook, PcmSink, PcmSource,
    RustMixChannel, VirtualAudioHost,
};

struct WasapiSinkAdapter {
    stream: AudioRenderStream,
    label: String,
}

impl PcmSink for WasapiSinkAdapter {
    fn push_samples(&mut self, samples: &[f32]) -> Result<(), String> {
        self.stream
            .push_samples(samples)
            .map_err(|e| e.to_string())
    }

    fn device_name(&self) -> Option<&str> {
        Some(&self.label)
    }
}

struct WasapiSourceAdapter {
    stream: AudioCaptureStream,
    label: String,
}

impl PcmSource for WasapiSourceAdapter {
    fn drain_samples(&mut self, out: &mut Vec<f32>) -> Result<(), String> {
        out.clear();
        self.stream.drain_samples(out);
        Ok(())
    }

    fn device_name(&self) -> Option<&str> {
        Some(&self.label)
    }
}

/// Shared live handles to the per-channel EQ and Mic DSP configs plugged into
/// [`VirtualAudioHost`].
#[derive(Clone)]
pub struct DspHookControls {
    pub channel_eqs: Arc<Mutex<[ParametricEq; 4]>>,
    pub mic_config: Arc<Mutex<MicDspConfig>>,
}

impl Default for DspHookControls {
    fn default() -> Self {
        Self {
            channel_eqs: Arc::new(Mutex::new([
                ParametricEq::flat(),
                ParametricEq::flat(),
                ParametricEq::flat(),
                ParametricEq::flat(),
            ])),
            mic_config: Arc::new(Mutex::new(MicDspConfig::default())),
        }
    }
}

fn channel_eq_index(ch: RustMixChannel) -> Option<usize> {
    match ch {
        RustMixChannel::Game => Some(0),
        RustMixChannel::Chat => Some(1),
        RustMixChannel::Media => Some(2),
        RustMixChannel::Aux => Some(3),
        RustMixChannel::Mic => None,
    }
}

/// Start [`VirtualAudioHost`] with canonical `rustmix-audio` streams and live
/// `rustmix-dsp` hooks (per-channel parametric EQ + `MicDspChain`).
pub fn start_virtual_host() -> Result<(VirtualAudioHost, DspHookControls), String> {
    let sink: Option<Box<dyn PcmSink>> = AudioRenderStream::open(None)
        .ok()
        .map(|stream| {
            let label = stream.device_id().to_owned();
            Box::new(WasapiSinkAdapter { stream, label }) as Box<dyn PcmSink>
        });

    let source: Option<Box<dyn PcmSource>> = AudioCaptureStream::open(None)
        .ok()
        .map(|stream| {
            let label = stream.device_id().to_owned();
            Box::new(WasapiSourceAdapter { stream, label }) as Box<dyn PcmSource>
        });

    let dsp_controls = DspHookControls::default();

    // Per-channel ParametricEqProcessor hook (48 kHz stereo)
    let eq_shared = Arc::clone(&dsp_controls.channel_eqs);
    let mut eq_procs = [
        ParametricEqProcessor::new(DEFAULT_SAMPLE_RATE, 2).map_err(|e| e.to_string())?,
        ParametricEqProcessor::new(DEFAULT_SAMPLE_RATE, 2).map_err(|e| e.to_string())?,
        ParametricEqProcessor::new(DEFAULT_SAMPLE_RATE, 2).map_err(|e| e.to_string())?,
        ParametricEqProcessor::new(DEFAULT_SAMPLE_RATE, 2).map_err(|e| e.to_string())?,
    ];
    let mut last_eqs = eq_shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    for (proc, eq) in eq_procs.iter_mut().zip(last_eqs.iter()) {
        proc.update_params(eq);
    }

    let channel_dsp: ChannelDspHook = Box::new(move |ch, samples| {
        let Some(idx) = channel_eq_index(ch) else {
            return;
        };
        if let Ok(guard) = eq_shared.try_lock()
            && guard[idx] != last_eqs[idx]
        {
            last_eqs[idx] = guard[idx].clone();
            eq_procs[idx].update_params(&last_eqs[idx]);
        }
        eq_procs[idx].process_interleaved(samples);
    });

    // MicDspChain hook (mono processing over stereo interleaved frames)
    let mic_shared = Arc::clone(&dsp_controls.mic_config);
    let mut last_mic_cfg = mic_shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let mut mic_chain =
        MicDspChain::new(DEFAULT_SAMPLE_RATE, &last_mic_cfg).map_err(|e| e.to_string())?;
    let mut mono_scratch = Vec::with_capacity(512);

    let mic_dsp: MicDspHook = Box::new(move |samples| {
        if let Ok(guard) = mic_shared.try_lock()
            && *guard != last_mic_cfg
        {
            last_mic_cfg = guard.clone();
            mic_chain.set_config(&last_mic_cfg);
        }
        mono_scratch.clear();
        mono_scratch.reserve(samples.len() / 2);
        for frame in samples.chunks_exact(2) {
            mono_scratch.push(f32::midpoint(frame[0], frame[1]));
        }
        mic_chain.process_buffer(&mut mono_scratch);
        for (frame, &mono) in samples.chunks_exact_mut(2).zip(mono_scratch.iter()) {
            frame[0] = mono;
            frame[1] = mono;
        }
    });

    let host = VirtualAudioHost::start(
        HostConfig::default(),
        sink,
        source,
        Some(channel_dsp),
        Some(mic_dsp),
    )
    .map_err(|e| e.to_string())?;

    Ok((host, dsp_controls))
}
