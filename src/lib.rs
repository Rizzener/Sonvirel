//! Reusable Sonvirel audio engine.
//!
//! The CLI and the Tauri desktop app share these modules so that device
//! handling, DSP, resampling and the live pipeline stay identical.

pub mod audio;
pub mod dsp;
pub mod hotkeys;
pub mod pipeline;
pub mod probe;
pub mod record;
pub mod resample;
pub mod ui;
