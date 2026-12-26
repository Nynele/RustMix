//! `RustMix` desktop application entry point.

use rustmix_audio::{AudioBackend, StubAudioBackend};
use rustmix_core::Channel;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let channels = Channel::defaults();
    let backend = StubAudioBackend;
    match backend.list_devices() {
        Ok(devices) => {
            info!(
                channel_count = channels.len(),
                device_count = devices.len(),
                "RustMix scaffold initialized"
            );
        }
        Err(err) => {
            error!(
                channel_count = channels.len(),
                error = %err,
                "Failed to enumerate audio devices"
            );
        }
    }
}
