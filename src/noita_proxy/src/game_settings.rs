use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

use eframe::egui::{Color32, DragValue, Slider, TextEdit, Ui};

use std::fmt::Display;
use std::str::FromStr;

use super::tr;

/// Noita's Lua world seed is a nonzero unsigned 32-bit value. Keep the
/// existing u64 Rust/wire fields so older peer proxies can still decode them.
pub(crate) const MAX_WORLD_SEED: u64 = u32::MAX as u64;

pub(crate) fn random_world_seed() -> u64 {
    u64::from(rand::random_range(1..=u32::MAX))
}

pub(crate) fn valid_world_seed(seed: u64) -> bool {
    (1..=MAX_WORLD_SEED).contains(&seed)
}

pub(crate) fn normalize_fixed_seed(seed: u64) -> u64 {
    seed.clamp(1, MAX_WORLD_SEED)
}

#[derive(Debug, Decode, Encode, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct GameSettings {
    pub seed: u64,
    pub world_num: u16,
    pub debug_mode: Option<bool>,
    pub use_constant_seed: bool,
    pub duplicate: Option<bool>,
    pub enemy_hp_mult: Option<f32>,
    pub game_mode: Option<GameMode>,
    pub friendly_fire: Option<bool>,
    pub randomize_perks: Option<bool>,
    pub progress: Vec<String>,
    pub max_players: Option<u32>,
    pub health_per_player: Option<u32>,
    pub health_lost_on_revive: Option<u32>,
    pub no_material_damage: Option<bool>,
    pub global_hp_loss: Option<bool>,
    pub perk_ban_list: Option<String>,
    pub disabled_globals: Option<String>,
    pub spell_ban_list: Option<String>,
    pub physics_damage: Option<bool>,
    pub share_gold: Option<bool>,
    pub nice_terraforming: Option<bool>,
    pub same_loadout: Option<bool>,
    pub disable_kummitus: Option<bool>,
    pub give_host_sampo: Option<bool>,
    pub home_on_players: Option<bool>,
    pub pvp_kill_steal: Option<u32>,
    pub dont_steal: Option<bool>,
    pub wait_on_players: Option<bool>,
    pub time_in_hm: Option<u32>,
    pub time_out_hm: Option<u32>,
    pub chest_on_win: Option<bool>,
    pub wait_for_time: Option<bool>,
    pub timed: Option<bool>,
    pub local_health_alternate_dont_run: Option<bool>,
    pub revive_on_drop: Option<bool>,
}

pub struct DefaultSettings {
    pub debug_mode: bool,
    //item_dedup: bool,
    pub enemy_hp_mult: f32,
    pub game_mode: GameMode,
    pub friendly_fire: bool,
    pub randomize_perks: bool,
    pub max_players: u32,
    pub health_per_player: u32,
    pub health_lost_on_revive: u32,
    pub no_material_damage: bool,
    pub global_hp_loss: bool,
    pub perk_ban_list: String,
    pub spell_ban_list: String,
    pub physics_damage: bool,
    pub share_gold: bool,
    pub nice_terraforming: bool,
    pub same_loadout: bool,
    pub duplicate: bool,
    pub disable_kummitus: bool,
    pub give_host_sampo: bool,
    pub home_on_players: bool,
    pub pvp_kill_steal: u32,
    pub dont_steal: bool,
    pub wait_on_players: bool,
    pub time_in_hm: u32,
    pub time_out_hm: u32,
    pub chest_on_win: bool,
    pub wait_for_time: bool,
    pub timed: bool,
    pub local_health_alternate_dont_run: bool,
    pub revive_on_drop: bool,
}

impl Default for DefaultSettings {
    fn default() -> Self {
        DefaultSettings {
            debug_mode: false,
            //item_dedup: true,
            randomize_perks: true,
            enemy_hp_mult: 1.0,
            game_mode: GameMode::LocalHealth(LocalHealthMode::Normal),
            friendly_fire: false,
            max_players: 250,
            health_per_player: 100,
            health_lost_on_revive: 0,
            no_material_damage: false,
            global_hp_loss: false,
            perk_ban_list: String::new(),
            spell_ban_list: String::new(),
            physics_damage: true,
            share_gold: false,
            nice_terraforming: true,
            same_loadout: false,
            duplicate: false,
            disable_kummitus: false,
            give_host_sampo: false,
            home_on_players: false,
            pvp_kill_steal: 50,
            dont_steal: true,
            wait_on_players: true,
            time_in_hm: 300,
            time_out_hm: 600,
            chest_on_win: true,
            wait_for_time: false,
            timed: true,
            local_health_alternate_dont_run: false,
            revive_on_drop: false,
        }
    }
}

#[derive(Debug, Decode, Encode, Clone, Serialize, Deserialize, PartialEq, Eq, Copy)]
pub enum LocalHealthMode {
    Normal,
    Alternate,
    PermaDeath,
    PvP,
    // Keep Alternate as the timed, backwards-compatible profile.
    HeartOnly,
}

#[derive(Debug, Decode, Encode, Clone, Serialize, Deserialize, PartialEq, Eq, Copy)]
pub enum GameMode {
    SharedHealth,
    LocalHealth(LocalHealthMode),
    // MestariMina, // TODO later
}
const MODE_OPTIONS: [(GameMode, &str, &str); 6] = [
    (
        GameMode::SharedHealth,
        "Shared-health",
        "ew-shared-health-help",
    ),
    (
        GameMode::LocalHealth(LocalHealthMode::Normal),
        "Local-health",
        "ew-local-health-help",
    ),
    (
        GameMode::LocalHealth(LocalHealthMode::Alternate),
        "Local-health-alt",
        "ew-local-health-alt-help",
    ),
    (
        GameMode::LocalHealth(LocalHealthMode::HeartOnly),
        "game_mode_LocalHeartOnly",
        "foxy-heart-only-help",
    ),
    (
        GameMode::LocalHealth(LocalHealthMode::PermaDeath),
        "Local-health-perma",
        "ew-local-health-perma-help",
    ),
    (
        GameMode::LocalHealth(LocalHealthMode::PvP),
        "PvP",
        "ew-pvp-help",
    ),
];

impl GameMode {
    // Steam carries only the mode. Movement is available after joining.
    pub(crate) fn lobby_label(self) -> String {
        match self {
            Self::LocalHealth(LocalHealthMode::Alternate) => tr("foxy-heart-lobby-timed"),
            Self::LocalHealth(LocalHealthMode::HeartOnly) => tr("foxy-heart-lobby-only"),
            _ => tr(&format!("game_mode_{self}")),
        }
    }

    pub fn color(&self) -> Color32 {
        match self {
            GameMode::SharedHealth => Color32::LIGHT_BLUE,
            GameMode::LocalHealth(LocalHealthMode::Normal) => Color32::GOLD,
            GameMode::LocalHealth(LocalHealthMode::Alternate) => Color32::GREEN,
            GameMode::LocalHealth(LocalHealthMode::HeartOnly) => Color32::LIGHT_GREEN,
            GameMode::LocalHealth(LocalHealthMode::PermaDeath) => Color32::ORANGE,
            GameMode::LocalHealth(LocalHealthMode::PvP) => Color32::RED,
        }
    }
}

impl Display for GameMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let desc = match self {
            GameMode::SharedHealth => "Shared",
            GameMode::LocalHealth(LocalHealthMode::Normal) => "LocalNormal",
            GameMode::LocalHealth(LocalHealthMode::Alternate) => "LocalAlternate",
            GameMode::LocalHealth(LocalHealthMode::HeartOnly) => "LocalHeartOnly",
            GameMode::LocalHealth(LocalHealthMode::PermaDeath) => "LocalPermadeath",
            GameMode::LocalHealth(LocalHealthMode::PvP) => "PvP",
        };
        write!(f, "{desc}")
    }
}

impl FromStr for GameMode {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "Shared" => Ok(GameMode::SharedHealth),
            "LocalNormal" => Ok(GameMode::LocalHealth(LocalHealthMode::Normal)),
            "LocalAlternate" => Ok(GameMode::LocalHealth(LocalHealthMode::Alternate)),
            "LocalHeartOnly" => Ok(GameMode::LocalHealth(LocalHealthMode::HeartOnly)),
            "LocalPermadeath" => Ok(GameMode::LocalHealth(LocalHealthMode::PermaDeath)),
            "PvP" => Ok(GameMode::LocalHealth(LocalHealthMode::PvP)),
            _ => Err(()),
        }
    }
}

impl GameSettings {
    /// Compare rules rather than the state of a particular running world.
    pub(crate) fn same_run_rules(&self, other: &Self) -> bool {
        let mut a = self.clone();
        let mut b = other.clone();
        a.world_num = 0;
        b.world_num = 0;
        a.progress.clear();
        b.progress.clear();
        if !a.use_constant_seed && !b.use_constant_seed {
            a.seed = 0;
            b.seed = 0;
        }
        for rules in [&mut a, &mut b] {
            rules.disabled_globals =
                Some(crate::perk_options::wire(rules.disabled_globals.as_deref()));
            rules.perk_ban_list = Some(crate::perk_options::normalized(
                rules.perk_ban_list.as_deref().unwrap_or_default(),
            ));
        }
        a == b
    }

    fn select_preset(&mut self, mode: GameMode) {
        self.game_mode = Some(mode);
        // Only a deliberate preset choice may change a legacy stationary heart.
        if matches!(
            mode,
            GameMode::LocalHealth(LocalHealthMode::Alternate | LocalHealthMode::HeartOnly)
        ) && self.local_health_alternate_dont_run == Some(true)
        {
            self.local_health_alternate_dont_run = None;
        }
    }

    fn stationary_label(&self, mode: GameMode) -> Option<String> {
        if self.local_health_alternate_dont_run != Some(true) {
            return None;
        }
        match mode {
            GameMode::LocalHealth(LocalHealthMode::Alternate) => Some(tr("foxy-heart-still-timed")),
            GameMode::LocalHealth(LocalHealthMode::HeartOnly) => Some(tr("foxy-heart-still-only")),
            _ => None,
        }
    }

    fn mode_label(&self, mode: GameMode) -> String {
        self.stationary_label(mode)
            .unwrap_or_else(|| tr(&format!("game_mode_{mode}")))
    }

    pub(crate) fn show_active_mode(&self, ui: &mut Ui) {
        let mode = self
            .game_mode
            .unwrap_or(DefaultSettings::default().game_mode);
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("foxy-heart-current"));
            ui.colored_label(mode.color(), self.mode_label(mode));
        });
    }

    fn show_income_rule(&mut self, ui: &mut Ui, default: bool) {
        let mut enabled = self.share_gold.unwrap_or(default);
        if ui
            .checkbox(&mut enabled, tr("ew-share-gold"))
            .on_hover_text(tr("ew-share-gold-help"))
            .on_disabled_hover_text(tr("ew-share-gold-help"))
            .changed()
        {
            self.share_gold = Some(enabled);
        }
    }

    /// The two frequently used host rules edit the same model as the full
    /// rules page. Opening this panel must never modify a saved profile.
    pub(crate) fn quick_rules(&mut self, ui: &mut Ui) {
        use eframe::egui::{ComboBox, RichText};
        let def = DefaultSettings::default();
        let mut current = self.game_mode.unwrap_or(def.game_mode);
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("foxy-guide-mode"));
            ComboBox::from_id_salt("before-host-mode")
                .selected_text(RichText::new(self.mode_label(current)).color(current.color()))
                .width(230.)
                .truncate()
                .show_ui(ui, |ui| {
                    for (mode, _, help) in MODE_OPTIONS {
                        let response = ui
                            .selectable_value(&mut current, mode, tr(&format!("game_mode_{mode}")))
                            .on_hover_text(tr(help));
                        if response.changed()
                            || (response.clicked() && self.stationary_label(mode).is_some())
                        {
                            self.select_preset(mode);
                        }
                    }
                });
        });
        self.show_income_rule(ui, def.share_gold);
        let count = crate::perk_options::count(
            self.disabled_globals.as_deref(),
            self.perk_ban_list.as_deref(),
        );
        ui.horizontal_wrapped(|ui| {
            ui.small(format!("{}   {count}/11", tr("ew-global-perks")))
                .on_hover_text(tr("ew-team-copy"));
            if self.friendly_fire.unwrap_or(def.friendly_fire) {
                ui.colored_label(Color32::LIGHT_RED, tr("foxy-friendly-active"));
            }
        });
        ui.separator();
    }

    pub fn show_editor(&mut self, ui: &mut Ui, enabled: bool) {
        ui.scope(|ui| {
            if !enabled {
                // Keep the text legible even when the guest cannot edit it.
                // Disabling the Ui still blocks pointer and keyboard input.
                ui.visuals_mut().widgets.noninteractive.weak_bg_fill = Color32::from_gray(104);
                ui.disable();
            }
            let def = DefaultSettings::default();
            let game_settings = self;
            let stacked = ui.available_width() < 630.0;
            let layout = if stacked {
                eframe::egui::Layout::top_down(eframe::egui::Align::Min)
            } else {
                eframe::egui::Layout::left_to_right(eframe::egui::Align::Min)
            };
            ui.with_layout(layout, |ui| {
                ui.vertical(|ui| {
                    if !stacked {
                        ui.set_max_width(252.0);
                    }
                    let mut temp = game_settings.game_mode.unwrap_or(def.game_mode);
                    ui.strong(tr("Game-mode"));
                    for (mode, label, help) in MODE_OPTIONS {
                        let label = if label == "PvP" {
                            label.to_owned()
                        } else if temp == mode {
                            game_settings
                                .stationary_label(mode)
                                .unwrap_or_else(|| tr(label))
                        } else {
                            tr(label)
                        };
                        if ui
                            .radio_value(&mut temp, mode, label)
                            .on_hover_text(tr(help))
                            .on_disabled_hover_text(tr(help))
                            .changed()
                        {
                            game_settings.select_preset(temp);
                        }
                    }
                });
                ui.vertical(|ui| {
                    ui.style_mut().wrap_mode = Some(eframe::egui::TextWrapMode::Wrap);
                    match game_settings.game_mode.unwrap_or(def.game_mode) {
                        GameMode::SharedHealth => {
                            ui.label(tr("shared_health_desc_1"));
                            ui.label(tr("shared_health_desc_2"));
                            ui.label(tr("shared_health_desc_3"));
                            ui.add_space(5.0);
                            ui.label(tr("Health-per-player"))
                                .on_hover_text(tr("ew-health-per-player-help"))
                                .on_disabled_hover_text(tr("ew-health-per-player-help"));
                            let mut temp = game_settings
                                .health_per_player
                                .unwrap_or(def.health_per_player);
                            if ui
                                .add(Slider::new(&mut temp, 0..=100))
                                .on_hover_text(tr("ew-health-per-player-help"))
                                .on_disabled_hover_text(tr("ew-health-per-player-help"))
                                .changed()
                            {
                                game_settings.health_per_player = Some(temp)
                            }
                        }
                        GameMode::LocalHealth(mode) => match mode {
                            LocalHealthMode::Normal => {
                                ui.label(tr("local_health_desc_1"));
                                ui.add_space(5.0);
                                ui.label(tr("Health-percent-lost-on-reviving"))
                                    .on_hover_text(tr("ew-health-percent-lost-on-reviving-help"))
                                    .on_disabled_hover_text(tr(
                                        "ew-health-percent-lost-on-reviving-help",
                                    ));
                                {
                                    let mut temp = game_settings
                                        .health_lost_on_revive
                                        .unwrap_or(def.health_lost_on_revive);
                                    if ui
                                        .add(Slider::new(&mut temp, 0..=100))
                                        .on_hover_text(tr(
                                            "ew-health-percent-lost-on-reviving-help",
                                        ))
                                        .changed()
                                    {
                                        game_settings.health_lost_on_revive = Some(temp)
                                    }
                                }
                                {
                                    let mut temp =
                                        game_settings.global_hp_loss.unwrap_or(def.global_hp_loss);
                                    if ui
                                        .checkbox(&mut temp, tr("global_hp_loss"))
                                        .on_hover_text(tr("ew-global-hp-loss-help"))
                                        .on_disabled_hover_text(tr("ew-global-hp-loss-help"))
                                        .changed()
                                    {
                                        game_settings.global_hp_loss = Some(temp)
                                    }
                                }
                                {
                                    let mut temp = game_settings
                                        .no_material_damage
                                        .unwrap_or(def.no_material_damage);
                                    if ui
                                        .checkbox(&mut temp, tr("no_material_damage"))
                                        .on_hover_text(tr("ew-no-material-damage-help"))
                                        .on_disabled_hover_text(tr("ew-no-material-damage-help"))
                                        .changed()
                                    {
                                        game_settings.no_material_damage = Some(temp)
                                    }
                                }
                                ui.add_space(1.0);
                                {
                                    let mut temp =
                                        game_settings.physics_damage.unwrap_or(def.physics_damage);
                                    if ui
                                        .checkbox(&mut temp, tr("physics_damage"))
                                        .on_hover_text(tr("ew-physics-damage-help"))
                                        .on_disabled_hover_text(tr("ew-physics-damage-help"))
                                        .changed()
                                    {
                                        game_settings.physics_damage = Some(temp)
                                    }
                                }
                            }
                            LocalHealthMode::Alternate | LocalHealthMode::HeartOnly => {
                                ui.label(tr("local_health_desc_1"));
                                ui.label(tr(if mode == LocalHealthMode::Alternate {
                                    "ew-local-health-alt-help"
                                } else {
                                    "foxy-heart-only-help"
                                }));
                                ui.add_space(5.0);
                                ui.label(tr("Health-percent-lost-on-reviving"))
                                    .on_hover_text(tr("ew-health-percent-lost-on-reviving-help"))
                                    .on_disabled_hover_text(tr(
                                        "ew-health-percent-lost-on-reviving-help",
                                    ));
                                {
                                    let mut temp = game_settings
                                        .health_lost_on_revive
                                        .unwrap_or(def.health_lost_on_revive);
                                    if ui
                                        .add(Slider::new(&mut temp, 0..=100))
                                        .on_hover_text(tr(
                                            "ew-health-percent-lost-on-reviving-help",
                                        ))
                                        .changed()
                                    {
                                        game_settings.health_lost_on_revive = Some(temp)
                                    }
                                }
                                {
                                    let mut temp =
                                        game_settings.global_hp_loss.unwrap_or(def.global_hp_loss);
                                    if ui
                                        .checkbox(&mut temp, tr("global_hp_loss"))
                                        .on_hover_text(tr("ew-global-hp-loss-help"))
                                        .on_disabled_hover_text(tr("ew-global-hp-loss-help"))
                                        .changed()
                                    {
                                        game_settings.global_hp_loss = Some(temp)
                                    }
                                }
                                {
                                    let mut temp = game_settings
                                        .local_health_alternate_dont_run
                                        .unwrap_or(def.local_health_alternate_dont_run);
                                    if ui
                                        .checkbox(&mut temp, tr("local_health_alternate_dont_run"))
                                        .on_hover_text(tr(
                                            "ew-local-health-alternate-dont-run-help",
                                        ))
                                        .changed()
                                    {
                                        game_settings.local_health_alternate_dont_run = Some(temp)
                                    }
                                }
                                ui.label(tr("ew-revive-on-drop-help"));
                            }
                            LocalHealthMode::PermaDeath => {
                                ui.label(tr("local_health_desc_1"));
                            }

                            LocalHealthMode::PvP => {
                                ui.label(tr("ew-pvp-mode"));
                                ui.add_space(5.0);
                                {
                                    ui.label(tr("ew-pvp-steal"))
                                        .on_hover_text(tr("ew-pvp-steal-help"))
                                        .on_disabled_hover_text(tr("ew-pvp-steal-help"));
                                    let mut temp =
                                        game_settings.pvp_kill_steal.unwrap_or(def.pvp_kill_steal);
                                    if ui
                                        .add(Slider::new(&mut temp, 0..=100))
                                        .on_hover_text(tr("ew-pvp-steal-help"))
                                        .on_disabled_hover_text(tr("ew-pvp-steal-help"))
                                        .changed()
                                    {
                                        game_settings.pvp_kill_steal = Some(temp)
                                    }
                                }
                                {
                                    let mut temp =
                                        game_settings.dont_steal.unwrap_or(def.dont_steal);
                                    if ui
                                        .checkbox(&mut temp, tr("ew-pvp-no-steal"))
                                        .on_hover_text(tr("ew-pvp-no-steal-help"))
                                        .on_disabled_hover_text(tr("ew-pvp-no-steal-help"))
                                        .changed()
                                    {
                                        game_settings.dont_steal = Some(temp)
                                    }
                                }
                                {
                                    let mut temp =
                                        game_settings.chest_on_win.unwrap_or(def.chest_on_win);
                                    if ui
                                        .checkbox(&mut temp, tr("ew-pvp-chest"))
                                        .on_hover_text(tr("ew-pvp-chest-help"))
                                        .on_disabled_hover_text(tr("ew-pvp-chest-help"))
                                        .changed()
                                    {
                                        game_settings.chest_on_win = Some(temp)
                                    }
                                }
                                let mut timed = game_settings.timed.unwrap_or(def.timed);
                                if ui
                                    .checkbox(&mut timed, tr("ew-pvp-timed"))
                                    .on_hover_text(tr("ew-pvp-timed-help"))
                                    .on_disabled_hover_text(tr("ew-pvp-timed-help"))
                                    .changed()
                                {
                                    game_settings.timed = Some(timed)
                                }
                                if timed {
                                    {
                                        let mut temp = game_settings
                                            .wait_for_time
                                            .unwrap_or(def.wait_for_time);
                                        if ui
                                            .checkbox(&mut temp, tr("ew-pvp-wait-time"))
                                            .on_hover_text(tr("ew-pvp-wait-time-help"))
                                            .on_disabled_hover_text(tr("ew-pvp-wait-time-help"))
                                            .changed()
                                        {
                                            game_settings.wait_for_time = Some(temp)
                                        }
                                    }
                                    {
                                        ui.label(tr("ew-pvp-time-hm"))
                                            .on_hover_text(tr("ew-pvp-time-hm-help"))
                                            .on_disabled_hover_text(tr("ew-pvp-time-hm-help"));
                                        let mut temp =
                                            game_settings.time_in_hm.unwrap_or(def.time_in_hm);
                                        if ui
                                            .add(Slider::new(&mut temp, 30..=1200))
                                            .on_hover_text(tr("ew-pvp-time-hm-help"))
                                            .on_disabled_hover_text(tr("ew-pvp-time-hm-help"))
                                            .changed()
                                        {
                                            game_settings.time_in_hm = Some(temp)
                                        }
                                    }
                                    {
                                        ui.label(tr("ew-pvp-time-round"))
                                            .on_hover_text(tr("ew-pvp-time-round-help"))
                                            .on_disabled_hover_text(tr("ew-pvp-time-round-help"));
                                        let mut temp =
                                            game_settings.time_out_hm.unwrap_or(def.time_out_hm);
                                        if ui
                                            .add(Slider::new(&mut temp, 30..=1200))
                                            .on_hover_text(tr("ew-pvp-time-round-help"))
                                            .on_disabled_hover_text(tr("ew-pvp-time-round-help"))
                                            .changed()
                                        {
                                            game_settings.time_out_hm = Some(temp)
                                        }
                                    }
                                } else {
                                    let mut temp = game_settings
                                        .wait_on_players
                                        .unwrap_or(def.wait_on_players);
                                    if ui
                                        .checkbox(&mut temp, tr("ew-pvp-wait-players"))
                                        .on_hover_text(tr("ew-pvp-wait-players-help"))
                                        .on_disabled_hover_text(tr("ew-pvp-wait-players-help"))
                                        .changed()
                                    {
                                        game_settings.wait_on_players = Some(temp)
                                    }
                                }
                            }
                        },
                    }
                });
            });
            if cfg!(debug_assertions) {
                ui.add_space(10.0);
                ui.label(tr("connect_settings_debug"));
                {
                    let mut temp = game_settings.debug_mode.unwrap_or(def.debug_mode);
                    if ui
                        .checkbox(&mut temp, tr("connect_settings_debug_en"))
                        .changed()
                    {
                        game_settings.debug_mode = Some(temp)
                    }
                }
            }
            ui.add_space(10.0);
            ui.label(tr("ew-world"));
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(
                    &mut game_settings.use_constant_seed,
                    tr("connect_settings_debug_fixed_seed"),
                )
                .on_hover_text(tr("ew-connect-settings-debug-fixed-seed-help"))
                .on_disabled_hover_text(tr("ew-connect-settings-debug-fixed-seed-help"));
                ui.add_space(10.0);
                if game_settings.use_constant_seed {
                    ui.label(tr("connect_settings_seed"))
                        .on_hover_text(tr("ew-connect-settings-seed-help"))
                        .on_disabled_hover_text(tr("ew-connect-settings-seed-help"));
                    ui.add(DragValue::new(&mut game_settings.seed).range(1..=MAX_WORLD_SEED))
                        .on_hover_text(tr("ew-connect-settings-seed-help"))
                        .on_disabled_hover_text(tr("ew-connect-settings-seed-help"));
                }
            });
            {
                let mut temp = game_settings.duplicate.unwrap_or(def.duplicate);
                if ui
                    .checkbox(&mut temp, tr("ew-duplicate"))
                    .on_hover_text(tr("ew-duplicate-help"))
                    .on_disabled_hover_text(tr("ew-duplicate-help"))
                    .changed()
                {
                    game_settings.duplicate = Some(temp)
                }
            }
            {
                let mut temp = game_settings
                    .nice_terraforming
                    .unwrap_or(def.nice_terraforming);
                if ui
                    .checkbox(&mut temp, tr("ew-terraform"))
                    .on_hover_text(tr("ew-terraform-help"))
                    .on_disabled_hover_text(tr("ew-terraform-help"))
                    .changed()
                {
                    game_settings.nice_terraforming = Some(temp)
                }
            }
            {
                let mut temp = game_settings
                    .disable_kummitus
                    .unwrap_or(def.disable_kummitus);
                if ui
                    .checkbox(&mut temp, tr("ew-kummitus"))
                    .on_hover_text(tr("ew-kummitus-help"))
                    .on_disabled_hover_text(tr("ew-kummitus-help"))
                    .changed()
                {
                    game_settings.disable_kummitus = Some(temp)
                }
            }
            {
                let mut temp = game_settings.give_host_sampo.unwrap_or(def.give_host_sampo);
                if ui
                    .checkbox(&mut temp, tr("ew-sampo"))
                    .on_hover_text(tr("ew-sampo-help"))
                    .on_disabled_hover_text(tr("ew-sampo-help"))
                    .changed()
                {
                    game_settings.give_host_sampo = Some(temp)
                }
            }
            {
                let mut temp = game_settings.enemy_hp_mult.unwrap_or(def.enemy_hp_mult);
                ui.label(tr("connect_settings_enemy_hp_scale"))
                    .on_hover_text(tr("ew-connect-settings-enemy-hp-scale-help"))
                    .on_disabled_hover_text(tr("ew-connect-settings-enemy-hp-scale-help"));
                if ui
                    .add(Slider::new(&mut temp, 1.0..=1000.0).logarithmic(true))
                    .on_hover_text(tr("ew-connect-settings-enemy-hp-scale-help"))
                    .on_disabled_hover_text(tr("ew-connect-settings-enemy-hp-scale-help"))
                    .changed()
                {
                    game_settings.enemy_hp_mult = Some(temp)
                }
            }
            {
                let mut temp = game_settings
                    .spell_ban_list
                    .clone()
                    .unwrap_or(def.spell_ban_list);
                ui.label(tr("ew-spell-ban"))
                    .on_hover_text(tr("ew-spell-ban-help"))
                    .on_disabled_hover_text(tr("ew-spell-ban-help"));
                if ui
                    .add_sized(
                        [ui.available_width() - 30.0, 20.0],
                        TextEdit::singleline(&mut temp),
                    )
                    .on_hover_text(tr("ew-spell-ban-help"))
                    .on_disabled_hover_text(tr("ew-spell-ban-help"))
                    .changed()
                {
                    game_settings.spell_ban_list = Some(temp)
                }
            }
            ui.add_space(10.0);
            ui.label(tr("ew-players"));
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("connect_settings_max_players"))
                    .on_hover_text(tr("ew-connect-settings-max-players-help"))
                    .on_disabled_hover_text(tr("ew-connect-settings-max-players-help"));
                let mut temp = game_settings.max_players.unwrap_or(def.max_players);
                if ui
                    .add(Slider::new(&mut temp, 2..=250))
                    .on_hover_text(tr("ew-connect-settings-max-players-help"))
                    .on_disabled_hover_text(tr("ew-connect-settings-max-players-help"))
                    .changed()
                {
                    game_settings.max_players = Some(temp)
                }
            });
            {
                let mut temp = game_settings.friendly_fire.unwrap_or(def.friendly_fire);
                if ui
                    .checkbox(&mut temp, tr("Enable-friendly-fire"))
                    .on_hover_text(tr("ew-enable-friendly-fire-help"))
                    .on_disabled_hover_text(tr("ew-enable-friendly-fire-help"))
                    .changed()
                {
                    game_settings.friendly_fire = Some(temp)
                }
            }
            game_settings.show_income_rule(ui, def.share_gold);
            {
                let mut temp = game_settings.same_loadout.unwrap_or(def.same_loadout);
                if ui
                    .checkbox(&mut temp, tr("Player-have-same-starting-loadout"))
                    .on_hover_text(tr("ew-player-have-same-starting-loadout-help"))
                    .on_disabled_hover_text(tr("ew-player-have-same-starting-loadout-help"))
                    .changed()
                {
                    game_settings.same_loadout = Some(temp)
                }
            }
            {
                let mut temp = game_settings.home_on_players.unwrap_or(def.home_on_players);
                if ui
                    .checkbox(&mut temp, tr("ew-homing"))
                    .on_hover_text(tr("ew-homing-help"))
                    .on_disabled_hover_text(tr("ew-homing-help"))
                    .changed()
                {
                    game_settings.home_on_players = Some(temp)
                }
            }
            ui.add_space(10.0);
            ui.label(tr("ew-perks"));
            {
                let mut temp = game_settings.randomize_perks.unwrap_or(def.randomize_perks);
                if ui
                    .checkbox(
                        &mut temp,
                        tr("Have-perk-pools-be-independent-of-each-other"),
                    )
                    .on_hover_text(tr("ew-have-perk-pools-be-independent-of-each-other-help"))
                    .on_disabled_hover_text(tr(
                        "ew-have-perk-pools-be-independent-of-each-other-help",
                    ))
                    .changed()
                {
                    game_settings.randomize_perks = Some(temp)
                }
            }
            {
                let mut temp = game_settings
                    .perk_ban_list
                    .clone()
                    .unwrap_or(def.perk_ban_list);
                ui.label(tr("ew-perk-ban"))
                    .on_hover_text(tr("ew-perk-ban-help"))
                    .on_disabled_hover_text(tr("ew-perk-ban-help"));
                if ui
                    .add_sized(
                        [ui.available_width() - 30.0, 20.0],
                        TextEdit::singleline(&mut temp),
                    )
                    .on_hover_text(tr("ew-perk-ban-help"))
                    .on_disabled_hover_text(tr("ew-perk-ban-help"))
                    .changed()
                {
                    game_settings.perk_ban_list = Some(temp)
                }
            }
            crate::perk_options::show(
                ui,
                &mut game_settings.disabled_globals,
                &mut game_settings.perk_ban_list,
            );
            ui.add_space(8.0);
            if ui
                .button(tr("apply_default_settings"))
                .on_hover_text(tr("ew-apply-default-settings-help"))
                .on_disabled_hover_text(tr("ew-apply-default-settings-help"))
                .clicked()
            {
                *game_settings = GameSettings::default()
            }
        });
    }
}

#[cfg(test)]
mod heart_mode_tests {
    use super::*;
    use crate::net::messages::NetMsg;

    #[test]
    fn legacy_statue_profile_and_steam_mode_survive_start_and_preview() {
        let legacy: GameSettings = ron::from_str(
            "(game_mode:Some(LocalHealth(Alternate)),local_health_alternate_dont_run:Some(true))",
        )
        .unwrap();
        assert_eq!(
            legacy.game_mode,
            Some(GameMode::LocalHealth(LocalHealthMode::Alternate))
        );
        assert_eq!(legacy.local_health_alternate_dont_run, Some(true));
        for (index, key, mode) in [
            (0, "LocalNormal", LocalHealthMode::Normal),
            (1, "LocalAlternate", LocalHealthMode::Alternate),
            (2, "LocalPermadeath", LocalHealthMode::PermaDeath),
            (3, "PvP", LocalHealthMode::PvP),
            (4, "LocalHeartOnly", LocalHealthMode::HeartOnly),
        ] {
            assert_eq!(mode as u8, index);
            let mode = GameMode::LocalHealth(mode);
            assert_eq!(mode.to_string(), key);
            assert_eq!(key.parse::<GameMode>(), Ok(mode));
            let mut next = legacy.clone();
            next.select_preset(mode);
            assert!(!legacy.same_run_rules(&next));
            let encoded = bitcode::encode(&NetMsg::GameSettingsPreview {
                settings: Some(next.clone()),
            });
            assert!(matches!(bitcode::decode::<NetMsg>(&encoded),
                Ok(NetMsg::GameSettingsPreview { settings: Some(preview) }) if preview == next));
            for (applied, init) in [(&legacy, true), (&next, false)] {
                let encoded = bitcode::encode(&NetMsg::StartGame {
                    settings: applied.clone(),
                    init,
                });
                assert!(matches!(bitcode::decode::<NetMsg>(&encoded),
                    Ok(NetMsg::StartGame { settings, init: first }) if &settings == applied && first == init));
            }
        }
    }
}
