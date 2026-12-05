// SPDX-License-Identifier: LGPL-2.1-or-later

//! A portable snapshot of the v1.07 factory instrument data.
//!
//! Conversion needs a local licensed ROM pair. A snapshot contains initialized
//! patch and rhythm memory, a wave directory and the LA32's decoded log-PCM
//! words. It contains no microcontroller program or bus-order PCM ROM image.

use std::sync::Arc;

use crate::analog::AnalogMode;
use crate::display::Display;
use crate::engine::Engine;
use crate::layout::{layout_for, Layout};
use crate::memory::Memory;
use crate::pcm::{self, Wave};
use crate::rom;

const PROFILE: &str = "ctrl_mt32_1_07";
const PCM_WORDS: usize = 256 * 1024;
const WAVES: usize = 128;
const WAVE_BYTES: usize = 11;
const MESSAGE_BYTES: usize = 20;
const PATCH_BYTES: usize = Memory::FACTORY_BYTES + WAVES * WAVE_BYTES + 2 * MESSAGE_BYTES;
// Constrain the fixed-profile snapshot to known initial settings and
// parameter limits. Arbitrary parameter limits are unsafe for this engine.
const FACTORY_SHA1: &str = "b903df0b846a46181479bcb309d778fc64751edf";

/// Uncompressed length of a v1.07 factory snapshot.
pub const V107_SNAPSHOT_BYTES: usize = PATCH_BYTES + 2 * PCM_WORDS;

/// Immutable sound data for the original v1.07 model.
pub struct FactoryModel {
    memory: Arc<Memory>,
    waves: Arc<[Wave]>,
    pcm: Arc<[i16]>,
    startup: [u8; MESSAGE_BYTES],
    sysex_error: [u8; MESSAGE_BYTES],
}

impl FactoryModel {
    /// Serialize the sound data read from an original v1.07 ROM pair.
    pub fn compile_v107(control: &[u8], pcm_rom: &[u8]) -> Result<Vec<u8>, String> {
        if !rom::identify(control).is_some_and(|info| info.short_name == PROFILE)
            || !rom::identify(pcm_rom).is_some_and(|info| info.short_name == "pcm_mt32")
        {
            return Err("a v1.07 control ROM and an original MT-32 PCM ROM are required".into());
        }
        let layout = v107();
        let memory = Memory::power_on(control, &layout)?;
        let pcm = pcm::decode(pcm_rom);
        let waves = pcm::waves(control, &layout, pcm.len())?;
        let mut out = Vec::with_capacity(V107_SNAPSHOT_BYTES);
        memory.append_factory(&mut out);
        for wave in waves {
            out.extend_from_slice(&wave.addr.to_le_bytes());
            out.extend_from_slice(&wave.len.to_le_bytes());
            out.extend_from_slice(&wave.pitch.to_le_bytes());
            out.push(u8::from(wave.looped) | u8::from(wave.master_tune_immune) << 1);
        }
        for position in [layout.startup_message, layout.sysex_error_message] {
            let start = usize::from(position);
            out.extend_from_slice(&control[start..start + MESSAGE_BYTES]);
        }
        debug_assert_eq!(out.len(), PATCH_BYTES);
        // The byte planes compress independently. Both are kept losslessly.
        out.extend(pcm.iter().map(|sample| sample.to_le_bytes()[0]));
        out.extend(pcm.iter().map(|sample| sample.to_le_bytes()[1]));
        Ok(out)
    }

    /// Read the decoded model using the fixed v1.07 parameter schema.
    pub fn from_v107(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() != V107_SNAPSHOT_BYTES {
            return Err("invalid v1.07 LA snapshot length".into());
        }
        let (patch, pcm_bytes) = bytes.split_at(PATCH_BYTES);
        if crate::sha1::hex_digest(patch) != FACTORY_SHA1 {
            return Err("v1.07 factory patch data failed validation".into());
        }
        let (memory, tail) = patch.split_at(Memory::FACTORY_BYTES);
        let memory = Memory::from_factory(memory).ok_or("invalid factory memory")?;
        let (waves, messages) = tail.split_at(WAVES * WAVE_BYTES);
        let waves = waves
            .chunks_exact(WAVE_BYTES)
            .map(|entry| Wave {
                addr: u32::from_le_bytes(entry[..4].try_into().unwrap()),
                len: u32::from_le_bytes(entry[4..8].try_into().unwrap()),
                pitch: u16::from_le_bytes(entry[8..10].try_into().unwrap()),
                looped: entry[10] & 1 != 0,
                master_tune_immune: entry[10] & 2 != 0,
            })
            .collect::<Arc<[_]>>();
        let (low, high) = pcm_bytes.split_at(PCM_WORDS);
        let pcm = low
            .iter()
            .zip(high)
            .map(|(&lo, &hi)| i16::from_le_bytes([lo, hi]))
            .collect::<Arc<[_]>>();
        Ok(Self {
            memory: Arc::new(memory),
            waves,
            pcm,
            startup: messages[..MESSAGE_BYTES].try_into().unwrap(),
            sysex_error: messages[MESSAGE_BYTES..].try_into().unwrap(),
        })
    }

    /// Start a fresh synthesizer with this model, sharing immutable sound data.
    pub fn open(&self, mode: AnalogMode) -> Engine {
        let layout = v107();
        let display = Display::from_messages(&layout, self.startup, self.sysex_error);
        Engine::from_factory_state(
            layout,
            self.memory.clone(),
            self.pcm.clone(),
            self.waves.clone(),
            display,
            mode,
        )
    }
}

fn v107() -> Layout {
    let control = rom::KNOWN_ROMS
        .iter()
        .find(|info| info.short_name == PROFILE)
        .unwrap();
    *layout_for(control).expect("the v1.07 profile has a layout")
}
