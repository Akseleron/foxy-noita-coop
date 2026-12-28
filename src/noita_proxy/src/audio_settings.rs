use bitcode::{Decode, Encode};
use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};

use eframe::egui::{ComboBox, Slider, Ui};

use std::collections::HashMap;

use crate::net::omni::OmniPeerId;
use crate::util::lang::tr;

#[derive(Debug, Serialize, Deserialize, Decode, Encode, Clone)]
#[serde(default)]
pub struct AudioSettings {
    pub volume: HashMap<OmniPeerId, f32>,
    pub dropoff: f32,
    pub range: u64,
    //walls_strength: f32,
    //max_wall_durability: u32,
    pub player_position: bool,
    pub global: bool,
    pub push_to_talk: bool,
    pub mute_out: bool,
    pub mute_in: bool,
    pub mute_in_while_polied: bool,
    pub mute_in_while_dead: bool,
    pub disabled: bool,
    pub loopback: bool,
    pub global_output_volume: f32,
    pub global_input_volume: f32,
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    #[serde(skip)]
    pub input_devices: Vec<String>,
    #[serde(skip)]
    pub output_devices: Vec<String>,
    #[serde(skip)]
    enumerated: bool,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            volume: Default::default(),
            dropoff: 1.0,
            range: 1024,
            global: false,
            //walls_strength: 1.0,
            //max_wall_durability: 14,
            player_position: true,
            push_to_talk: true,
            mute_out: false,
            mute_in: false,
            mute_in_while_polied: true,
            mute_in_while_dead: false,
            disabled: false,
            input_device: None,
            output_device: None,
            enumerated: false,
            input_devices: Vec::new(),
            output_devices: Vec::new(),
            global_output_volume: 1.0,
            global_input_volume: 1.0,
            loopback: false,
        }
    }
}

impl AudioSettings {
    pub fn show_ui(&mut self, ui: &mut Ui, main: bool) -> bool {
        let mut changed = false;
        ui.label(tr("ew-voice-dropoff"))
            .on_hover_text(tr("ew-voice-dropoff-help"));
        changed |= ui
            .add(Slider::new(&mut self.dropoff, 0.0..=128.0))
            .on_hover_text(tr("ew-voice-dropoff-help"))
            .changed();
        ui.label(tr("ew-voice-range"))
            .on_hover_text(tr("ew-voice-range-help"));
        changed |= ui
            .add(Slider::new(&mut self.range, 0..=4096))
            .on_hover_text(tr("ew-voice-range-help"))
            .changed();
        ui.label(tr("ew-voice-in-volume"))
            .on_hover_text(tr("ew-voice-in-volume-help"));
        changed |= ui
            .add(Slider::new(&mut self.global_input_volume, 0.0..=8.0))
            .on_hover_text(tr("ew-voice-in-volume-help"))
            .changed();
        ui.label(tr("ew-voice-out-volume"))
            .on_hover_text(tr("ew-voice-out-volume-help"));
        changed |= ui
            .add(Slider::new(&mut self.global_output_volume, 0.0..=8.0))
            .on_hover_text(tr("ew-voice-out-volume-help"))
            .changed();
        changed |= ui
            .checkbox(&mut self.loopback, tr("ew-voice-loopback"))
            .on_hover_text(tr("ew-voice-loopback-help"))
            .changed();
        changed |= ui
            .checkbox(&mut self.global, tr("ew-voice-global"))
            .on_hover_text(tr("ew-voice-global-help"))
            .changed();
        changed |= ui
            .checkbox(&mut self.push_to_talk, tr("ew-voice-ptt"))
            .on_hover_text(tr("ew-voice-ptt-help"))
            .changed();
        changed |= ui
            .checkbox(&mut self.player_position, tr("ew-voice-player-position"))
            .on_hover_text(tr("ew-voice-player-position-help"))
            .changed();
        changed |= ui
            .checkbox(&mut self.mute_in, tr("ew-voice-mute-in"))
            .on_hover_text(tr("ew-voice-mute-in-help"))
            .changed();
        changed |= ui
            .checkbox(&mut self.mute_in_while_polied, tr("ew-voice-mute-poly"))
            .on_hover_text(tr("ew-voice-mute-poly-help"))
            .changed();
        changed |= ui
            .checkbox(&mut self.mute_in_while_dead, tr("ew-voice-mute-dead"))
            .on_hover_text(tr("ew-voice-mute-dead-help"))
            .changed();
        changed |= ui
            .checkbox(&mut self.mute_out, tr("ew-voice-mute-out"))
            .on_hover_text(tr("ew-voice-mute-out-help"))
            .changed();
        if main {
            changed |= ui
                .checkbox(&mut self.disabled, tr("ew-voice-disabled"))
                .on_hover_text(tr("ew-voice-disabled-help"))
                .changed();
            let refresh = !self.disabled && ui.button(tr("ew-refresh-devices")).clicked();
            if !self.disabled && (!self.enumerated || refresh) {
                self.enumerated = true;
                let host = crate::net::audio::audio_host();
                self.input_devices = host
                    .input_devices()
                    .map(|devices| devices.filter_map(|d| d.name().ok()).collect())
                    .unwrap_or_default();
                self.output_devices = host
                    .output_devices()
                    .map(|devices| devices.filter_map(|d| d.name().ok()).collect())
                    .unwrap_or_default();
            }
            ComboBox::from_label(tr("ew-voice-input-device"))
                .selected_text(
                    self.input_device
                        .clone()
                        .unwrap_or_else(|| tr("ew-system-device")),
                )
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut self.input_device, None, tr("ew-system-device"))
                        .changed();
                    for device in &self.input_devices {
                        if ui
                            .selectable_label(self.input_device.as_deref() == Some(device), device)
                            .clicked()
                        {
                            self.input_device = Some(device.clone());
                            changed = true;
                        }
                    }
                })
                .response
                .on_hover_text(tr("ew-input-device-help"));
            ComboBox::from_label(tr("ew-voice-output-device"))
                .selected_text(
                    self.output_device
                        .clone()
                        .unwrap_or_else(|| tr("ew-system-device")),
                )
                .show_ui(ui, |ui| {
                    changed |= ui
                        .selectable_value(&mut self.output_device, None, tr("ew-system-device"))
                        .changed();
                    for device in &self.output_devices {
                        if ui
                            .selectable_label(self.output_device.as_deref() == Some(device), device)
                            .clicked()
                        {
                            self.output_device = Some(device.clone());
                            changed = true;
                        }
                    }
                })
                .response
                .on_hover_text(tr("ew-output-device-help"));
        }
        if ui
            .button(tr("ew-voice-defaults"))
            .on_hover_text(tr("ew-voice-defaults-help"))
            .clicked()
        {
            *self = Default::default();
            changed = true;
        }
        changed
    }
}
