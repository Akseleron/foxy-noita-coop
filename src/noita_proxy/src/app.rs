use std::{
    fmt::Display,
    mem,
    net::SocketAddr,
    path::PathBuf,
    process::exit,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use arboard::Clipboard;
use image::{DynamicImage::ImageRgba8, RgbaImage};
use mod_manager::Modmanager;
use self_update::SelfUpdateManager;
use serde::{Deserialize, Serialize};
use steamworks::{LobbyId, SteamAPIInitError};
use tangled::Peer;
use tokio::time;
use tracing::{error, info};
use unic_langid::LanguageIdentifier;

use eframe::egui::{
    self, Align2, Button, Color32, Context, FontDefinitions, FontFamily, InnerResponse, Key,
    Layout, Margin, OpenUrl, Rect, RichText, ScrollArea, Slider, TextureOptions, ThemePreference,
    Ui, UiBuilder, Vec2, Visuals, Window,
};

use crate::{
    AudioSettings, DefaultSettings, GameSettings, ImageMap, NetManStopOnDrop, PlayerAppearance,
    bookkeeping::{
        mod_manager,
        noita_launcher::{LaunchTokenResult, NoitaLauncher},
        releases::Version,
        save_paths::SavePaths,
        save_state::SaveState,
        self_restart::SelfRestarter,
        self_update,
        settings::Settings,
    },
    cli::Args,
    lang::{set_current_locale, tr},
    log_view::LogView,
    moderation::{Action, Moderation, Review},
    lobby_code::{LobbyCode, LobbyError, LobbyKind},
    net::{
        NetManager, NetManagerInit, NetManagerPaths, ProtocolNotice, prepare_host_run_seed,
        omni::{OmniPeerId, PeerVariant},
        steam_networking,
    },
    parse_connect_addr,
    paths::{self, Paths},
    player_cosmetics::display_player_skin,
    steam_helper,
    util::steam_helper::LobbyExtraData,
};
use crate::{DEFAULT_PORT, lang::LANGS};

enum AppState {
    Connect,
    ModManager,
    TangledConnecting {
        peer: Peer,
    },
    ConnectedLobby {
        leave: LeaveLobby,
        netman: NetManStopOnDrop,
        noita_launcher: NoitaLauncher,
    },
    Error {
        message: String,
    },
    SelfUpdate,
    LangPick,
    AskSavestateReset,
    GogModeIssue(LobbyCode),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectedMenu {
    Normal,
    Settings,
    Mods,
    BanList,
    Review(Review),
    ConnectionInfo,
    Updates,
    VoIP,
    Map,
    NoitaLog,
    ProxyLog,
}

// Keep the destructive action outside the tab flow. The stable tabs never
// change position when the optional ban list or a mod query appears.
fn lobby_tabs(
    ui: &mut Ui,
    page: &mut ConnectedMenu,
    update_badge: String,
    has_bans: bool,
    has_mods: bool,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().interact_size.y = 24.0;
        for (tab, key) in [
            (ConnectedMenu::Normal, "ew-tab-lobby"),
            (ConnectedMenu::Settings, "ew-tab-game"),
            (ConnectedMenu::VoIP, "ew-tab-voice"),
            (ConnectedMenu::Map, "ew-tab-map"),
            (ConnectedMenu::NoitaLog, "ew-tab-noita-log"),
            (ConnectedMenu::ProxyLog, "ew-tab-proxy-log"),
            (ConnectedMenu::ConnectionInfo, "ew-tab-connection"),
        ] {
            ui.selectable_value(page, tab, tr(key));
        }
        ui.selectable_value(page, ConnectedMenu::Updates, update_badge);
        if has_bans {
            ui.selectable_value(page, ConnectedMenu::BanList, tr("ew-tab-bans"));
        }
        if has_mods {
            ui.selectable_value(page, ConnectedMenu::Mods, tr("ew-tab-mods"));
        }
    });
    ui.separator();
}

// Belongs to this particular ConnectedLobby, so a lost connection cannot
// leave a pending confirmation behind for the next session.
#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum LeaveLobby {
    #[default]
    Closed,
    Opening,
    Open,
}

impl LeaveLobby {
    fn footer(&mut self, ui: &mut Ui) {
        egui::TopBottomPanel::bottom("lobby_leave")
            .frame(egui::Frame::NONE.inner_margin(Margin::symmetric(0, 5)))
            .exact_height(38.0)
            .show_separator_line(true)
            .show_inside(ui, |ui| {
                let label = RichText::new(tr("ew-back-out")).color(ui.visuals().warn_fg_color);
                if ui
                    .add_sized([ui.available_width(), 28.0], Button::new(label))
                    .on_hover_ui(|ui| {
                        ui.label(tr("ew-back-out-help"));
                    })
                    .clicked()
                    && *self == Self::Closed
                {
                    *self = Self::Opening;
                }
            });
    }

    // Do not reuse the click that opened the prompt. Cancellation wins even
    // when a pointer release and Escape arrive in the same input frame.
    fn decide(&mut self, cancel: bool, confirm: bool) -> bool {
        let leave = *self == Self::Open && confirm && !cancel;
        if cancel || leave {
            *self = Self::Closed;
        } else if *self == Self::Opening {
            *self = Self::Open;
        }
        leave
    }

    fn confirmed(&mut self, ctx: &Context, host: bool, playing: bool, stopped: bool) -> bool {
        if *self == Self::Closed {
            return false;
        }
        let opening = *self == Self::Opening;
        let modal = egui::Modal::new(egui::Id::new("confirm_lobby_leave")).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 48.0).clamp(120.0, 380.0));
            ui.heading(tr("ew-leave-title"));
            ui.add_space(4.0);
            ui.label(tr(if stopped {
                "foxy-net-stopped"
            } else if host {
                "ew-leave-host"
            } else {
                "ew-leave-guest"
            }));
            if playing {
                ui.colored_label(ui.visuals().warn_fg_color, tr("ew-leave-running"));
            }
            ui.add_space(6.0);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = 28.0;
                let stay = ui.button(tr("ew-leave-stay"));
                if opening {
                    stay.request_focus();
                }
                let label = RichText::new(tr("ew-leave-confirm")).color(ui.visuals().warn_fg_color);
                let exit = ui.add_enabled(!opening, Button::new(label));
                (stay.clicked(), exit.clicked())
            })
            .inner
        });
        let (stay, leave) = modal.inner;
        self.decide(modal.should_close() || stay, modal.is_top_modal && leave)
    }
}

// This timer only reveals an exit route. It never gives up on a slow host,
// discards queued actions or starts another instance of Noita.
fn long_resync(since: &mut Option<Instant>, waiting: bool, now: Instant) -> bool {
    if !waiting {
        *since = None;
        return false;
    }
    now.saturating_duration_since(*since.get_or_insert(now)) >= Duration::from_secs(60)
}

fn recovery_banner(
    ui: &mut Ui,
    detached: bool,
    can_launch: bool,
    delayed: bool,
    steam_hint: Option<(&'static str, bool)>,
) -> bool {
    let key = match (detached, can_launch) {
        (true, true) => "foxy-resync-relaunch",
        (true, false) => "foxy-resync-wait",
        _ => "foxy-protocol-waiting",
    };
    ui.colored_label(Color32::YELLOW, tr(key));
    if detached && !can_launch && delayed {
        ui.label(tr("foxy-resync-delayed"));
    }
    if let Some((hint, can_retry)) = steam_hint {
        return ui
            .horizontal_wrapped(|ui| {
                ui.label(tr(hint));
                can_retry && ui.button(tr("foxy-retry-lobby")).clicked()
            })
            .inner;
    }
    false
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct AppSavedState {
    pub addr: String,
    pub nickname: Option<String>,
    pub times_started: u32,
    pub lang_id: Option<LanguageIdentifier>,
    #[serde(default)]
    pub game_settings: GameSettings,
    pub start_game_automatically: bool,
    pub motion_rate: crate::net::MotionRate,
    #[serde(default)]
    pub show_extra_debug_stuff: bool,
    #[serde(default)]
    pub record_all: bool,
    pub spacewars: bool,
    pub random_ports: bool,
    pub public_lobby: bool,
    pub allow_friends: bool,
}

impl Default for AppSavedState {
    fn default() -> Self {
        Self {
            addr: "127.0.0.1:5123".to_string(),
            nickname: None,
            times_started: 0,
            lang_id: None,
            game_settings: GameSettings::default(),
            start_game_automatically: false,
            motion_rate: Default::default(),
            show_extra_debug_stuff: false,
            record_all: false,
            spacewars: false,
            random_ports: false,
            public_lobby: false,
            allow_friends: true,
        }
    }
}

pub struct App {
    state: AppState,
    audio: AudioSettings,
    modmanager: Modmanager,
    steam_state: Result<steam_helper::SteamState, SteamAPIInitError>,
    app_saved_state: AppSavedState,
    run_save_state: SaveState,
    self_update: SelfUpdateManager,
    lobby_id_field: String,
    args: Args,
    /// `true` if we haven't started noita automatically yet.
    can_start_automatically: bool,
    player_image: RgbaImage,
    end_run_button: EndRunButton,
    appearance: PlayerAppearance,
    connected_menu: ConnectedMenu,
    moderation: Moderation,
    show_host_settings: bool,
    show_audio_settings: bool,
    running_on_steamdeck: bool,
    copied_lobby: bool,
    manual_lobby_code: Option<String>,
    my_lobby_kind: LobbyKind,
    show_lobby_list: bool,
    map: ImageMap,
    refresh_timer: time::Instant,
    resync_wait_since: Option<Instant>,
    connection: crate::connection_view::ConnectionView,
    noitalog: LogView,
    proxylog: LogView,
    clipboard: Option<Clipboard>,
    paths: Paths,
    profile_error: std::sync::Mutex<Option<String>>,
}

impl Drop for App {
    fn drop(&mut self) {
        self.set_settings()
    }
}
impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, args: Args) -> Self {
        cc.egui_ctx.set_theme(ThemePreference::Dark);
        let mut visuals = Visuals::dark();
        visuals.widgets.noninteractive.fg_stroke.color = Color32::from_gray(207);
        visuals.widgets.inactive.fg_stroke.color = Color32::from_gray(235);
        cc.egui_ctx.set_visuals(visuals);
        let save_paths = SavePaths::new_with_maybe_override(
            args.settings_path.clone(),
            args.save_state_path.clone(),
        );
        let (settings, profile_error) = save_paths.load_checked();
        let Settings {
            color: appearance,
            app: mut saved_state,
            audio,
            mut paths,
        } = settings;
        paths.proxy_settings = Some(save_paths.settings_path.clone());
        paths.proxy_save_state = Some(save_paths.save_state_path.clone());
        paths.steam_install = paths::get_steam_install();
        saved_state.times_started = saved_state.times_started.saturating_add(1);

        if let Some(path) = &args.exe_path {
            paths.noita_exe = Some(path.clone());
        }
        if paths
            .noita_exe
            .as_ref()
            .is_some_and(|p| p.parent().is_some())
        {
            paths::realize_noita_paths_from_noita_exe(&mut paths);
        }

        info!("Setting fonts...");
        Self::set_fonts(&cc.egui_ctx);
        let state = if let Some(lang_id) = &saved_state.lang_id {
            set_current_locale(lang_id.clone());
            AppState::ModManager
        } else {
            AppState::LangPick
        };

        info!("Installing image loaders...");
        egui_extras::install_image_loaders(&cc.egui_ctx);

        let my_lobby_kind = args.override_lobby_kind.unwrap_or({
            if saved_state.spacewars {
                LobbyKind::Gog
            } else {
                LobbyKind::Steam
            }
        });

        info!("Initializing steam state...");
        let steam_state = steam_helper::SteamState::new(my_lobby_kind == LobbyKind::Gog);

        info!("Checking if running on steam deck...");
        let running_on_steamdeck = steam_state
            .as_ref()
            .map(|steam| steam.client.utils().is_steam_running_on_steam_deck())
            .unwrap_or(false);
        let default_zoom_factor = if running_on_steamdeck { 0.3 } else { 1.0 };
        if running_on_steamdeck {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(10.0, 10.0)));
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        }

        cc.egui_ctx
            .set_zoom_factor(args.ui_zoom_factor.unwrap_or(default_zoom_factor));
        info!("Creating the app...");
        let run_save_state = SaveState::new(&save_paths.save_state_path);
        let player_image = if let Some(path) = &paths.noita_quantew_player_spritesheet
            && path.exists()
        {
            image::open(path)
                .unwrap_or(ImageRgba8(RgbaImage::new(20, 20)))
                .crop(1, 1, 7, 16)
                .into_rgba8()
        } else {
            RgbaImage::new(7, 17)
        };

        Self {
            profile_error: std::sync::Mutex::new(profile_error),
            state,
            audio,
            modmanager: Modmanager::default(),
            steam_state,
            app_saved_state: saved_state,
            self_update: SelfUpdateManager::new(),
            lobby_id_field: "".to_string(),
            args,
            can_start_automatically: false,
            run_save_state,
            player_image,
            end_run_button: EndRunButton::default(),
            appearance,
            connected_menu: ConnectedMenu::Normal,
            moderation: Moderation::default(),
            show_host_settings: false,
            show_audio_settings: false,
            running_on_steamdeck,
            copied_lobby: true,
            manual_lobby_code: None,
            my_lobby_kind,
            show_lobby_list: false,
            map: Default::default(),
            refresh_timer: time::Instant::now(),
            resync_wait_since: None,
            connection: Default::default(),
            noitalog: LogView::default(),
            proxylog: LogView::default(),
            clipboard: Clipboard::new().ok(),
            paths,
        }
    }

    fn set_settings(&self) {
        let mut audio = self.audio.clone();
        audio.input_devices.clear();
        audio.output_devices.clear();

        let result = Settings {
            color: self.appearance.clone(),
            app: self.app_saved_state.clone(),
            paths: self.paths.clone(),
            audio,
        }
        .save(self.paths.proxy_settings());
        match result {
            Ok(()) => *self.profile_error.lock().unwrap() = None,
            Err(e) => {
                error!("Failed to save settings: {e}");
                *self.profile_error.lock().unwrap() =
                    Some(format!("{} ({e})", self.paths.proxy_settings().display()));
            }
        }
    }

    fn get_netman_init(&self) -> NetManagerInit {
        let my_nickname = self.nickname();
        let noita_port = if self.app_saved_state.random_ports {
            0
        } else {
            21251
        };

        let paths = NetManagerPaths::try_from_paths(&self.paths).expect("necessary paths are some");

        NetManagerInit {
            motion_rate: self.app_saved_state.motion_rate,
            my_nickname,
            save_state: self.run_save_state.clone(),
            paths,
            player_png_desc: self
                .appearance
                .create_png_desc(self.paths.noita_save.clone()),
            noita_port,
        }
    }

    fn nickname(&self) -> crate::util::local_name::LocalName {
        crate::util::local_name::LocalName::new(
            self.app_saved_state.nickname.as_deref(),
            self.steam_state.as_ref().ok(),
            tr("foxy-name"),
        )
    }

    fn change_state_to_netman(&mut self, netman: Arc<NetManager>, player_path: PathBuf) {
        self.resync_wait_since = None;
        self.copied_lobby = false;
        self.manual_lobby_code = None;
        self.connection = Default::default();
        self.self_update.leave();
        self.connected_menu = ConnectedMenu::Normal;
        self.moderation = Moderation::default();
        let handle = netman.clone().start(player_path);
        self.state = AppState::ConnectedLobby {
            leave: LeaveLobby::default(),
            netman: NetManStopOnDrop(netman, Some(handle)),
            noita_launcher: NoitaLauncher::new(
                &self.paths,
                self.args.launch_cmd.as_deref(),
                self.steam_state.as_mut().ok(),
            ),
        };
        self.can_start_automatically = true;
    }

    fn start_server(&mut self) {
        let bind_addr = SocketAddr::new("::".parse().unwrap(), DEFAULT_PORT);
        let peer = match Peer::host(bind_addr, crate::net::omni::direct_settings()) {
            Ok(peer) => peer,
            Err(error) => return self.notify_error(format!("{} {error}", tr("foxy-bind-error"))),
        };
        let netman = NetManager::new(
            PeerVariant::Tangled(peer),
            self.get_netman_init(),
            self.audio.clone(),
        );
        self.set_netman_settings(&netman);
        self.change_state_to_netman(
            netman,
            self.paths.noita_quantew_player_spritesheet().clone(),
        );
    }

    fn set_netman_settings(&mut self, netman: &Arc<NetManager>) {
        let mut settings = netman.settings.lock().unwrap();
        *settings = self.app_saved_state.game_settings.clone();
        prepare_host_run_seed(&mut settings, &self.run_save_state);
        settings.progress =
            mod_manager::get_progress(self.paths.noita_save.as_deref()).unwrap_or_default();
        *netman.pending_settings.lock().unwrap() = settings.clone();
    }

    fn start_connect(&mut self, addr: SocketAddr) {
        let peer = match Peer::connect(addr, crate::net::omni::direct_settings()) {
            Ok(peer) => peer,
            Err(error) => {
                return self.notify_error(format!("{} {error}", tr("foxy-connect-error")));
            }
        };
        self.state = AppState::TangledConnecting { peer };
    }

    fn start_connect_step_2(&mut self, peer: Peer) {
        let netman = NetManager::new(
            PeerVariant::Tangled(peer),
            self.get_netman_init(),
            self.audio.clone(),
        );
        self.change_state_to_netman(
            netman,
            self.paths.noita_quantew_player_spritesheet().clone(),
        );
    }

    fn start_steam_host(&mut self) {
        let lobby_type = if self.app_saved_state.public_lobby {
            steamworks::LobbyType::Public
        } else if self.app_saved_state.allow_friends {
            steamworks::LobbyType::FriendsOnly
        } else {
            steamworks::LobbyType::Private
        };
        let Ok(steam) = &self.steam_state else {
            return self.notify_error(tr("foxy_steam_offline"));
        };
        let peer = steam_networking::SteamPeer::new_host(
            lobby_type,
            steam.client.clone(),
            self.app_saved_state
                .game_settings
                .max_players
                .unwrap_or(DefaultSettings::default().max_players),
            self.make_lobby_extra_data(),
        );
        let netman = NetManager::new(
            PeerVariant::Steam(peer),
            self.get_netman_init(),
            self.audio.clone(),
        );
        self.set_netman_settings(&netman);
        self.change_state_to_netman(
            netman,
            self.paths.noita_quantew_player_spritesheet().clone(),
        );
    }

    fn make_lobby_extra_data(&self) -> LobbyExtraData {
        LobbyExtraData {
            name: self.nickname().get().to_owned(),
            game_mode: Some(
                self.app_saved_state
                    .game_settings
                    .game_mode
                    .unwrap_or(DefaultSettings::default().game_mode),
            ),
        }
    }

    fn notify_error(&mut self, error: impl Display) {
        self.self_update.leave();
        self.state = AppState::Error {
            message: error.to_string(),
        }
    }

    fn start_steam_connect(&mut self, id: LobbyId) {
        let Ok(steam) = &self.steam_state else {
            return self.notify_error(tr("foxy_steam_offline"));
        };
        let peer = steam_networking::SteamPeer::new_connect(id, steam.client.clone());

        let netman = NetManager::new(
            PeerVariant::Steam(peer),
            self.get_netman_init(),
            self.audio.clone(),
        );
        self.change_state_to_netman(
            netman,
            self.paths.noita_quantew_player_spritesheet().clone(),
        );
    }

    fn connect_screen(&mut self, ctx: &Context) {
        if let Some(error) = self.profile_error.lock().unwrap().clone() {
            egui::TopBottomPanel::top("profile_error").show(ctx, |ui| {
                ui.colored_label(
                    Color32::LIGHT_RED,
                    format!("{} {error}", tr("foxy_profile_error")),
                );
            });
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            draw_bg(ui);

            let group_shrink = ui.spacing().item_spacing.x * 0.5;
            let rect = ui.max_rect();
            let (rect, bottom_panel) =
                rect.split_top_bottom_at_y(rect.bottom() - (36.0 + group_shrink * 2.0));

            let (rect, right_b_panel) =
                rect.split_left_right_at_x(rect.right() - (58.0 + group_shrink * 2.0));
            let (settings_rect, right) = rect.split_left_right_at_fraction(0.5);
            let steam_fraction = if self.steam_state.is_ok() { 0.43 } else { 0.24 };
            let (steam_connect_rect, other_rect) =
                right.split_top_bottom_at_fraction(steam_fraction);
            let (ip_connect_rect, info_rect) = other_rect
                .split_top_bottom_at_fraction(if self.steam_state.is_ok() { 0.49 } else { 0.43 });

            ui.allocate_new_ui(
                UiBuilder {
                    max_rect: Some(bottom_panel.shrink(group_shrink)),
                    ..Default::default()
                },
                |ui| {
                    filled_group(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.self_update.display_version(ui);

                        if self.self_update.request_update {
                            self.state = AppState::SelfUpdate;
                        }
                    });
                },
            );

            ui.allocate_new_ui(
                UiBuilder {
                    max_rect: Some(info_rect.shrink(group_shrink)),
                    ..Default::default()
                },
                |ui| {
                    filled_group(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        ScrollArea::vertical().id_salt("guide").show(ui, |ui| {
                            heading_with_underline(ui, tr("foxy-guide-title"));
                            self.app_saved_state.game_settings.quick_rules(ui);
                            ui.label(tr("foxy-guide-match"));
                            ui.label(tr("foxy-guide-share"));
                            ui.label(tr("foxy-guide-net"));
                        });
                    });
                },
            );

            ui.allocate_new_ui(
                UiBuilder {
                    max_rect: Some(right_b_panel.shrink(group_shrink)),
                    ..Default::default()
                },
                |ui| {
                    filled_group(ui, |ui| {
                        ui.set_min_size(ui.available_size());

                        self.panel_right_bar(ui);
                    })
                },
            );

            ui.allocate_new_ui(
                UiBuilder {
                    max_rect: Some(settings_rect.shrink(group_shrink)),
                    ..Default::default()
                },
                |ui| {
                    filled_group(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        ScrollArea::vertical()
                            .id_salt("local")
                            .auto_shrink(false)
                            .show(ui, |ui| {
                                self.show_local_settings(ui);
                                if ui
                                    .button(tr("ew-host-config"))
                                    .on_hover_text(tr("ew-host-config-help"))
                                    .clicked()
                                {
                                    self.show_host_settings = !self.show_host_settings
                                }
                                if self.show_host_settings {
                                    self.app_saved_state.game_settings.show_editor(ui, true)
                                }
                                if ui
                                    .button(tr("ew-audio-config"))
                                    .on_hover_text(tr("ew-audio-config-help"))
                                    .clicked()
                                {
                                    self.show_audio_settings = !self.show_audio_settings
                                }
                                if self.show_audio_settings {
                                    self.audio.show_ui(ui, true);
                                }
                                if self.running_on_steamdeck
                                    && ui
                                        .button(tr("ew-close-proxy"))
                                        .on_hover_text(tr("ew-close-proxy-help"))
                                        .clicked()
                                {
                                    exit(0)
                                }
                            });
                    });
                },
            );
            ui.allocate_new_ui(
                UiBuilder {
                    max_rect: Some(steam_connect_rect.shrink(group_shrink)),
                    ..Default::default()
                },
                |ui| {
                    filled_group(ui, |ui| {
                        ui.set_min_size(ui.available_size());

                        ScrollArea::vertical()
                            .id_salt("steam")
                            .show(ui, |ui| self.panel_connect_by_steam(ui));
                    });
                },
            );
            ui.allocate_new_ui(
                UiBuilder {
                    max_rect: Some(ip_connect_rect.shrink(group_shrink)),
                    ..Default::default()
                },
                |ui| {
                    filled_group(ui, |ui| {
                        ui.set_min_size(ui.available_size());

                        ScrollArea::vertical()
                            .id_salt("ip")
                            .show(ui, |ui| self.panel_connect_by_ip(ui));
                    });
                },
            );
        });

        if self.show_lobby_list {
            let mut connect_to = None;
            Window::new(tr("Lobby-list"))
                .open(&mut self.show_lobby_list)
                .show(ctx, |ui| {
                    ui.set_min_height(100.0);
                    let steam_state = self.steam_state.as_mut().unwrap();
                    ui.horizontal(|ui| {
                        if ui.button(tr("Refresh")).clicked() {
                            steam_state.update_lobby_list(&mut self.refresh_timer);
                        }
                    });
                    ScrollArea::vertical().show(ui, |ui| {
                        match steam_state.list_lobbies(&mut self.refresh_timer) {
                            steam_helper::MaybeLobbyList::Pending => {
                                ui.label(tr("Lobby-list-pending"));
                            }
                            steam_helper::MaybeLobbyList::List(lobby_ids) => {
                                let mut shown_anything = false;
                                for id in lobby_ids.iter() {
                                    let info = steam_state.lobby_info(*id);
                                    if info.version != Some(Version::network()) {
                                        continue;
                                    }
                                    shown_anything = true;
                                    ui.group(|ui| {
                                        ui.set_max_height(50.0);
                                        ui.horizontal(|ui| {
                                            ui.colored_label(Color32::WHITE, info.data.name);
                                            ui.with_layout(
                                                Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.label(format!(
                                                        "{}/{}",
                                                        info.member_count, info.member_limit
                                                    ));
                                                    if let Some(game_mode) = &info.data.game_mode {
                                                        ui.label(" - ");
                                                        let color = game_mode.color();
                                                        ui.colored_label(
                                                            color,
                                                            game_mode.lobby_label(),
                                                        );
                                                    }
                                                },
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            let mut enabled = false;
                                            if let Some(version) = info.version {
                                                enabled = version == Version::network();
                                                let color = if enabled {
                                                    Color32::GRAY
                                                } else {
                                                    Color32::RED
                                                };
                                                ui.colored_label(
                                                    color,
                                                    format!("Foxy Noita Co-op {version}"),
                                                );
                                            } else if info.is_noita_online {
                                                ui.colored_label(
                                                    Color32::LIGHT_BLUE,
                                                    "Noita Online",
                                                );
                                            } else {
                                                ui.label(tr("other-lobby"));
                                            }
                                            ui.with_layout(
                                                Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.add_enabled_ui(enabled, |ui| {
                                                        if ui.small_button(tr("Join")).clicked() {
                                                            connect_to = Some(*id);
                                                        }
                                                    });
                                                },
                                            );
                                        });
                                    });
                                }
                                if !shown_anything {
                                    ui.label(tr("No-public-lobbies-at-the-moment"));
                                }
                            }
                            steam_helper::MaybeLobbyList::Errored => {
                                ui.label(tr("foxy-lobbies-error"));
                            }
                        }
                    });
                });
            if let Some(lobby) = connect_to {
                self.start_steam_connect(lobby);
            }
        }
    }

    fn panel_right_bar(&mut self, ui: &mut Ui) {
        let lang_label = self
            .app_saved_state
            .lang_id
            .clone()
            .unwrap_or_default()
            .language;
        if square_button_text(ui, &lang_label.to_string().to_uppercase(), 21.0)
            .on_hover_text(tr("button_set_lang"))
            .clicked()
        {
            self.state = AppState::LangPick;
        }
        project_button(ui);
        let secret_active = ui.input(|i| i.modifiers.ctrl && i.key_down(Key::D));
        if secret_active
            && ui
                .button(tr("foxy-reset"))
                .on_hover_text(tr("foxy-reset-help"))
                .clicked()
        {
            // The profile destination is owned by the launcher and still
            // needed when the app is dropped, even on the language screen.
            self.app_saved_state = Default::default();
            self.state = AppState::LangPick;
        }
    }

    fn panel_connect_by_steam(&mut self, ui: &mut Ui) {
        heading_with_underline(ui, tr("connect_steam"));

        match &self.steam_state {
            Ok(_) => {
                if ui
                    .button(tr("connect_steam_create"))
                    .on_hover_text(tr("ew-steam-host-help"))
                    .clicked()
                {
                    self.set_settings();
                    self.start_steam_host();
                }
                ui.checkbox(
                    &mut self.app_saved_state.public_lobby,
                    tr("Make-lobby-public"),
                )
                .on_hover_text(tr("ew-public-lobby-help"));
                ui.checkbox(
                    &mut self.app_saved_state.allow_friends,
                    tr("ew-allow-friends"),
                )
                .on_hover_text(tr("ew-allow-friends-help"));
                if ui
                    .button(tr("connect_steam_connect"))
                    .on_hover_text(tr("ew-steam-clipboard-help"))
                    .clicked()
                {
                    let id = self.clipboard.as_mut().and_then(|c| c.get_text().ok());
                    match id {
                        Some(id) => {
                            self.set_settings();
                            self.connect_to_steam_lobby(id);
                        }
                        None => self.notify_error(tr("foxy-clipboard-error")),
                    }
                }
                if ui
                    .button(tr("Open-lobby-list"))
                    .on_hover_text(tr("ew-steam-lobbies-help"))
                    .clicked()
                {
                    self.show_lobby_list = true;
                }

                if cfg!(target_os = "linux") {
                    ui.add_space(4.0);
                    ui.label(tr("connect_steam_workaround_label"));
                    ui.text_edit_singleline(&mut self.lobby_id_field)
                        .on_hover_text(tr("ew-steam-code-help"));
                    if ui
                        .button(tr("connect_steam_connect_2"))
                        .on_hover_text(tr("ew-steam-code-connect-help"))
                        .clicked()
                    {
                        self.set_settings();
                        self.connect_to_steam_lobby(self.lobby_id_field.clone());
                    }
                }
            }
            Err(err) => {
                ui.label(tr("foxy_steam_offline"))
                    .on_hover_text(err.to_string());
            }
        }
    }

    fn panel_connect_by_ip(&mut self, ui: &mut Ui) {
        heading_with_underline(ui, tr("connect_ip"));

        ui.label(tr("ip_note"));
        if ui
            .button(tr("ip_host"))
            .on_hover_text(tr("ew-ip-host-help"))
            .clicked()
        {
            self.set_settings();
            self.start_server();
        }

        ui.text_edit_singleline(&mut self.app_saved_state.addr)
            .on_hover_text(tr("ew-ip-address-help"));
        ui.add_enabled_ui(!self.app_saved_state.addr.trim().is_empty(), |ui| {
            if ui
                .button(tr("ip_connect"))
                .on_hover_text(tr("ew-ip-connect-help"))
                .clicked()
            {
                match parse_connect_addr(&self.app_saved_state.addr) {
                    Ok(addr) => {
                        self.set_settings();
                        self.start_connect(addr);
                    }
                    Err(err) => self.notify_error(format!("{} {err}", tr("foxy-address-error"))),
                }
            }
        });
    }

    fn show_local_settings(&mut self, ui: &mut Ui) {
        heading_with_underline(ui, tr("connect_settings_local"));
        {
            let mut temp = self.app_saved_state.nickname.clone().unwrap_or(
                if let Ok(steam) = &self.steam_state {
                    steam.get_user_name(steam.get_my_id())
                } else {
                    tr("ew-no-nickname")
                },
            );
            if ui
                .horizontal(|ui| {
                    ui.label(tr("ew-nickname"));
                    ui.add(
                        egui::TextEdit::singleline(&mut temp).desired_width(ui.available_width()),
                    )
                    .on_hover_text(tr("ew-nickname-help"))
                })
                .inner
                .changed()
            {
                self.app_saved_state.nickname = Some(temp)
            }
        }
        ui.checkbox(
            &mut self.app_saved_state.start_game_automatically,
            tr("connect_settings_autostart"),
        )
        .on_hover_text(tr("ew-local-autostart-help"));
        ui.checkbox(
            &mut self.app_saved_state.spacewars,
            tr("connect_settings_spacewars"),
        )
        .on_hover_text(tr("ew-local-gog-help"));
        ui.checkbox(
            &mut self.app_saved_state.random_ports,
            tr("connect_settings_random_ports"),
        )
        .on_hover_text(tr("ew-local-ports-help"));
        if self.player_image.width() == 1 {
            self.player_image = image::open(self.paths.noita_quantew_player_spritesheet())
                .unwrap_or(ImageRgba8(RgbaImage::new(20, 20)))
                .crop(1, 1, 7, 16)
                .into_rgba8();
        }
        ui.add_space(20.0);
        self.appearance.mina_color_picker(
            ui,
            self.paths.noita_save.clone(),
            self.player_image.clone(),
        );
    }

    fn connect_to_steam_lobby(&mut self, lobby_id_raw: String) {
        let lobby_id_raw = lobby_id_raw
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>();
        let lobby = LobbyCode::parse(&lobby_id_raw);

        match lobby {
            Ok(lobby) => {
                if self.my_lobby_kind == lobby.kind {
                    self.start_steam_connect(lobby.code)
                } else {
                    self.state = AppState::GogModeIssue(lobby);
                }
            }
            Err(LobbyError::NotALobbyCode) => {
                self.notify_error(tr("connect_steam_connect_invalid_lobby_id"))
            }
            Err(LobbyError::CodeVersionMismatch) => self.notify_error(tr("foxy-new-code")),
        }
    }

    fn set_fonts(ctx: &Context) {
        let mut font_definitions = FontDefinitions::default();

        font_definitions.font_data.insert(
            "noto_sans".to_owned(),
            egui::FontData::from_static(include_bytes!("../assets/font/NotoSans-Regular.ttf"))
                .into(),
        );
        font_definitions.font_data.insert(
            "noto_sans_jp".to_owned(),
            egui::FontData::from_static(include_bytes!("../assets/font/NotoSansJP-Light.ttf"))
                .into(),
        );
        font_definitions.font_data.insert(
            "noto_sans_sc".to_owned(),
            egui::FontData::from_static(include_bytes!(
                "../assets/font/NotoSansSChinese-Light.ttf"
            ))
            .into(),
        );
        font_definitions.font_data.insert(
            "noto_sans_kr".to_owned(),
            egui::FontData::from_static(include_bytes!("../assets/font/NotoSansKR-Light.ttf"))
                .into(),
        );

        font_definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .push("noto_sans".to_owned());
        font_definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .push("noto_sans_jp".to_owned());

        font_definitions
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("noto_sans".to_owned());
        font_definitions
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("noto_sans_jp".to_owned());

        font_definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .push("noto_sans_sc".to_owned());
        font_definitions
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("noto_sans_sc".to_owned());

        font_definitions
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .push("noto_sans_kr".to_owned());
        font_definitions
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("noto_sans_kr".to_owned());

        ctx.set_fonts(font_definitions);
    }

    fn switch_to_connect(&mut self) {
        if let Some(lobby) = self.args.auto_connect_to.take() {
            // Mode switches must first pass through the same path and bundle
            // validation as a regular GUI launch. Joining leaves host saves alone.
            self.connect_to_steam_lobby(lobby.serialize());
            return;
        }
        self.state = if self.run_save_state.has_savestate() {
            AppState::AskSavestateReset
        } else {
            AppState::Connect
        };
    }

    fn show_lobby(&mut self, ctx: &Context) {
        let AppState::ConnectedLobby {
            leave,
            netman,
            noita_launcher,
        } = &mut self.state
        else {
            panic!("Called in incorrect state");
        };
        let stopped = netman.stopped.load(Ordering::Relaxed);
        // Do not launch a new process just because a previous host session
        // was ready once. Existing game sockets continue to receive recovery.
        let offered = netman.accept_local.load(Ordering::Acquire);
        let recovering = netman.recovering.load(Ordering::Relaxed);
        let accept_local = offered && !recovering && !stopped;
        let resync = netman.resync_relaunch.load(Ordering::Relaxed);
        let local_connected = netman.local_connected.load(Ordering::Relaxed);
        let delayed = long_resync(
            &mut self.resync_wait_since,
            resync && !accept_local && !stopped,
            Instant::now(),
        );
        let playing = local_connected || noita_launcher.check_if_noita_running();
        self.self_update.tick(ctx, Some(netman), playing);
        egui::TopBottomPanel::bottom("noita_status").show(ctx, |ui| {
            if *leave != LeaveLobby::Closed {
                ui.disable();
            }
            ui.add_space(3.0);
            if let Some(error) = self.run_save_state.issue() {
                ui.colored_label(
                    egui::Color32::RED,
                    format!("{} {error}", tr("foxy_checkpoint_error")),
                );
            }
            if stopped {
                return;
            }
            let notice = *netman.protocol_notice.lock().unwrap();
            if let Some((id, kind)) = notice {
                let key = match kind {
                    ProtocolNotice::Incompatible => "foxy-protocol-version",
                    ProtocolNotice::PeerPaused => "foxy-protocol-peer",
                    ProtocolNotice::HostPaused => "foxy-protocol-recovery",
                    ProtocolNotice::RetryBlocked => "foxy-resync-blocked",
                };
                ui.colored_label(Color32::LIGHT_RED, format!("{} ({})", tr(key), id.as_hex()));
                if !netman.peer.is_host()
                    && kind.allows_retry(id, netman.peer.host_id())
                    && !resync
                    && ui.button(tr("foxy-resync-request")).clicked()
                {
                    netman.resync_requested.store(true, Ordering::Release);
                }
            }
            // An unrelated peer warning must not hide a Steam retry.
            if recovering || resync {
                let steam = match &netman.peer {
                    PeerVariant::Steam(s) if !accept_local => Some(s),
                    _ => None,
                };
                let hint = steam.and_then(|s| s.recovery_hint());
                if recovery_banner(ui, resync, accept_local, delayed, hint)
                    && let Some(s) = steam
                {
                    s.request_recovery();
                }
            } else if netman.seed_retry_needed.load(Ordering::Relaxed) {
                if let Some((local, expected)) = *netman.map_retry.lock().unwrap() {
                    ui.colored_label(
                        Color32::YELLOW,
                        format!("NG+ {local} → NG+ {expected}. {}", tr("foxy-map-retry")),
                    );
                } else {
                    ui.colored_label(Color32::YELLOW, tr("ew-seed-retry"));
                }
            } else if local_connected {
                ui.colored_label(Color32::GREEN, tr("noita_connected"));
            } else if accept_local {
                ui.colored_label(Color32::YELLOW, tr("noita_can_connect"));
            } else {
                ui.label(tr("noita_not_yet"));
            }
        });
        egui::SidePanel::left("players")
            .resizable(false)
            .exact_width(230.0)
            .show(ctx, |ui| {
                if *leave != LeaveLobby::Closed {
                    ui.disable();
                }
                leave.footer(ui);
                ui.add_space(3.0);
                ui.strong(tr("ew-lobby-players"));
                ui.separator();
                show_player_list(ui, netman, &mut self.connected_menu, &mut self.connection);
            });
        let mods = netman.active_mods.lock().unwrap().current();
        egui::CentralPanel::default().show(ctx, |ui| {
            if *leave != LeaveLobby::Closed {
                ui.disable();
            }
            let has_bans = !netman.ban_list.lock().unwrap().is_empty();
            lobby_tabs(
                ui,
                &mut self.connected_menu,
                self.self_update.badge(),
                has_bans,
                mods.is_some(),
            );
            if stopped {
                ui.colored_label(Color32::LIGHT_RED, tr("foxy-net-stopped"));
                if let Some(err) = netman.error.lock().unwrap().as_ref() {
                    ui.label(err.to_string());
                }
                ui.separator();
            }
            if let Some(game) = self.paths.noita_exe().parent() {
                self.noitalog
                    .poll(&game.join("logger.txt"), std::time::Instant::now());
            }
            match self.connected_menu {
                ConnectedMenu::Normal => {
                    ScrollArea::vertical()
                        .id_salt("page-Normal")
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if netman.peer.is_steam() {
                                if let Some(id) = netman.peer.lobby_id() {
                                    if ui.button(tr("netman_save_lobby")).clicked()
                                        || !self.copied_lobby
                                    {
                                        let lobby_code = LobbyCode {
                                            kind: self.my_lobby_kind,
                                            code: id,
                                        };
                                        let code = lobby_code.serialize();
                                        let copied = self
                                            .clipboard
                                            .as_mut()
                                            .is_some_and(|c| c.set_text(&code).is_ok());
                                        self.manual_lobby_code = (!copied).then_some(code);
                                        self.copied_lobby = true;
                                    }
                                    if let Some(code) = self.manual_lobby_code.as_deref() {
                                        ui.label(tr("foxy-copy-error"));
                                        ui.add(
                                            egui::TextEdit::singleline(&mut &*code)
                                                .desired_width(f32::INFINITY),
                                        );
                                    }
                                } else {
                                    ui.label(tr("ew-lobby-not-created"));
                                }
                            }
                            self.appearance.mina_color_picker(
                                ui,
                                self.paths.noita_save.clone(),
                                self.player_image.clone(),
                            );
                            ui.add_space(15.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .button(tr("ew-save-colors"))
                                    .on_hover_text(tr("ew-colors-save-help"))
                                    .clicked()
                                {
                                    let desc = self
                                        .appearance
                                        .create_png_desc(self.paths.noita_save.clone());
                                    netman.new_desc(desc);
                                };
                                ui.label(tr("ew-colors-restart"))
                            });
                            ui.add_space(15.0);
                            if let Some(reason) = netman.appearance_error.lock().unwrap().as_ref() {
                                ui.colored_label(
                                    egui::Color32::YELLOW,
                                    format!("{} {reason}", tr("ew-color-write")),
                                );
                            }
                            if let Some(addr) = netman.actual_noita_addr.get()
                                && *addr != SocketAddr::from(([127, 0, 0, 1], 21251))
                                && !local_connected
                            {
                                ui.label(format!("{} {addr}", tr("foxy-bridge-custom")));
                            }
                            if accept_local && !local_connected {
                                let peers = netman.visible_players();
                                let mut issues = 0;
                                let mut unknown = 0;
                                for p in peers {
                                    match netman.integrity_status(p) {
                                        "mismatch" => issues += 1,
                                        "unverified" => unknown += 1,
                                        _ => {}
                                    }
                                }
                                if issues > 0 || unknown > 0 {
                                    ui.colored_label(
                                        egui::Color32::YELLOW,
                                        format!(
                                            "{}: {} / {}: {}",
                                            tr("ew-integrity-mismatch"),
                                            issues,
                                            tr("ew-integrity-unverified"),
                                            unknown
                                        ),
                                    );
                                } else {
                                    ui.label(tr("ew-integrity-ready"));
                                }
                                if ui.small_button(tr("ew-integrity-recheck")).clicked() {
                                    netman.refresh_integrity();
                                }
                                if let Some(error) = &noita_launcher.last_error {
                                    ui.colored_label(
                                        Color32::LIGHT_RED,
                                        format!("{} {error}", tr("foxy_launch_error")),
                                    );
                                }
                                match noita_launcher.launch_token() {
                                    LaunchTokenResult::Ok(mut token) => {
                                        let start_auto = !resync
                                            && *leave == LeaveLobby::Closed
                                            && self.can_start_automatically
                                            && self.app_saved_state.start_game_automatically;
                                        if start_auto
                                            || ui
                                                .button(tr("launcher_start_game"))
                                                .on_hover_text(tr("ew-start-game-help"))
                                                .clicked()
                                        {
                                            self.self_update.cancel();
                                            let verified = netman.refresh_integrity();
                                            token.start_game(
                                                netman.actual_noita_addr.get().copied(),
                                                verified,
                                            );
                                            self.can_start_automatically = false;
                                        }
                                    }
                                    LaunchTokenResult::AlreadyStarted => {
                                        ui.label(tr(if resync {
                                            "foxy-resync-old-running"
                                        } else {
                                            "launcher_already_started"
                                        }));
                                    }
                                    LaunchTokenResult::CantStart => {
                                        ui.label(tr("launcher_no_command"));
                                        ui.label(tr("launcher_no_command_2"));
                                        ui.label(tr("launcher_no_command_3"));
                                    }
                                }
                            } else {
                                ui.label(tr("launcher_only_when_awaiting"));
                            }
                            if accept_local && let Ok(active) = netman.settings.try_lock() {
                                active.show_active_mode(ui);
                                if netman.dirty.load(Ordering::Relaxed) {
                                    ui.small(tr("ew-rules-next-host"));
                                }
                            }
                            if netman.peer.is_host() {
                                ui.add_space(15.0);
                                self.end_run_button.show(ui, netman);
                                ui.add_space(15.0);
                                {
                                    let mut temp = netman.no_more_players.load(Ordering::Relaxed);
                                    if ui
                                        .checkbox(&mut temp, tr("ew-lobby-no-join"))
                                        .on_hover_text(tr("ew-lobby-no-join-help"))
                                        .changed()
                                    {
                                        netman.no_more_players.store(temp, Ordering::Relaxed);
                                    }
                                }
                                {
                                    let mut temp =
                                        netman.no_chunkmap_to_players.load(Ordering::Relaxed);
                                    if ui
                                        .checkbox(&mut temp, tr("ew-lobby-no-send-map"))
                                        .on_hover_text(tr("ew-lobby-no-send-map-help"))
                                        .changed()
                                    {
                                        netman
                                            .no_chunkmap_to_players
                                            .store(temp, Ordering::Relaxed);
                                    }
                                }
                                {
                                    let mut temp = netman.no_chunkmap.load(Ordering::Relaxed);
                                    if ui
                                        .checkbox(&mut temp, tr("ew-lobby-no-save-map"))
                                        .on_hover_text(tr("ew-lobby-no-save-map-help"))
                                        .changed()
                                    {
                                        netman.no_chunkmap.store(temp, Ordering::Relaxed);
                                    }
                                }
                            }
                        })
                        .inner
                }
                ConnectedMenu::Mods => {
                    ScrollArea::vertical()
                        .id_salt("page-Mods")
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let Some(request) = mods else {
                                self.connected_menu = ConnectedMenu::Normal;
                                return;
                            };
                            let peer = request.peer;
                            let name = netman.nicknames.lock().unwrap().get(&peer).cloned();
                            ui.heading(name.unwrap_or_else(|| peer.to_string()));
                            ui.label(tr("foxy-mods-source"));
                            if request.waiting(std::time::Instant::now()) {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(tr("foxy-mods-wait"));
                                });
                                return;
                            }
                            if ui.add_enabled(
                                request.refresh_ready(std::time::Instant::now()),
                                egui::Button::new(tr("foxy-mods-retry")),
                            ).clicked() {
                                netman.request_mods(peer);
                            }
                            ui.separator();
                            match request.names {
                                Some(ref names) if !names.is_empty() => {
                                    for name in names.iter() {
                                        ui.label(name.as_str());
                                    }
                                }
                                Some(_) => { ui.label(tr("foxy-mods-empty")); }
                                None => { ui.label(tr("foxy-mods-timeout")); }
                            }
                        })
                        .inner
                }
                ConnectedMenu::Map => self.map.ui(ui, netman, ctx),
                ConnectedMenu::Review(request) => {
                    if self.moderation.review(ui, netman, request) {
                        self.connected_menu = ConnectedMenu::Normal;
                    }
                }
                ConnectedMenu::BanList => {
                    ScrollArea::vertical()
                        .id_salt("page-BanList")
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if self.moderation.bans(ui, netman) {
                                self.connected_menu = ConnectedMenu::Normal;
                            }
                        })
                        .inner
                }
                ConnectedMenu::Settings => {
                    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        if netman.peer.is_host() {
                            if let Ok(active) = netman.settings.try_lock() {
                                active.show_active_mode(ui);
                            }
                            ui.heading(tr("ew-rules-next"));
                            ui.label(tr("ew-rules-next-host"));
                            // The editor retains the saved host defaults, and its
                            // edits are published as read-only next-run previews.
                            self.app_saved_state.game_settings.show_editor(ui, true);
                            netman.update_pending_settings(&self.app_saved_state.game_settings);
                            if netman.dirty.load(Ordering::Relaxed) {
                                ui.separator();
                                egui::CollapsingHeader::new(tr("ew-rules-current"))
                                    .id_salt("host-applied-game-rules")
                                    .show(ui, |ui| {
                                        let mut active = netman.settings.lock().unwrap().clone();
                                        active.show_editor(ui, false);
                                    });
                            }
                        } else if !netman.accept_local.load(Ordering::SeqCst) {
                            ui.label(tr("ew-rules-wait-host"));
                        } else {
                            let mut active = netman.settings.lock().unwrap().clone();
                            let preview = netman.guest_settings_preview.lock().unwrap().clone();
                            if let Some(mut next) =
                                preview.filter(|next| !active.same_run_rules(next))
                            {
                                ui.label(tr("ew-rules-guest-different"));
                                egui::CollapsingHeader::new(tr("ew-rules-next"))
                                    .id_salt("guest-next-game-rules")
                                    .default_open(false)
                                    .show(ui, |ui| next.show_editor(ui, false));
                                ui.separator();
                            }
                            ui.heading(tr("ew-rules-current"));
                            ui.label(tr("ew-rules-guest-current"));
                            active.show_editor(ui, false);
                        }
                    });
                }
                ConnectedMenu::Updates => {
                    ScrollArea::vertical().id_salt("updates").show(ui, |ui| {
                        self.self_update.panel(ui, Some(netman.peer.is_host()), playing);
                    });
                }
                ConnectedMenu::ConnectionInfo => {
                    if self.connection.show(
                        ui,
                        netman,
                        self.steam_state.as_ref().ok(),
                        &mut self.app_saved_state.motion_rate,
                    ) {
                        self.connected_menu = ConnectedMenu::ProxyLog;
                    }
                }
                ConnectedMenu::VoIP => {
                    ScrollArea::vertical()
                        .id_salt("page-VoIP")
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if let Some((input, output)) = *netman.audio_devices.lock().unwrap() {
                                if !input {
                                    ui.colored_label(egui::Color32::YELLOW, tr("ew-no-microphone"));
                                }
                                if !output {
                                    ui.colored_label(egui::Color32::YELLOW, tr("ew-no-output"));
                                }
                            }
                            let mut save = self.audio.show_ui(ui, false);
                            for peer in netman.visible_players() {
                                if netman.peer.my_id() != peer {
                                    ui.label(format!(
                                        "{} {}",
                                        tr("ew-peer-volume"),
                                        netman
                                            .nicknames
                                            .lock()
                                            .unwrap()
                                            .get(&peer)
                                            .unwrap_or(&peer.to_string())
                                    ));
                                    if ui
                                        .add(Slider::new(
                                            self.audio.volume.entry(peer).or_insert(1.0),
                                            0.0..=8.0,
                                        ))
                                        .changed()
                                    {
                                        save = true;
                                    }
                                }
                            }
                            if save {
                                *netman.audio.lock().unwrap() = self.audio.clone()
                            }
                        })
                        .inner
                }
                ConnectedMenu::NoitaLog => self.noitalog.show(ui, self.clipboard.as_mut()),
                ConnectedMenu::ProxyLog => {
                    let path = std::env::current_exe()
                        .map(|p| p.with_file_name(paths::DEFAULT_PROXY_LOG_NAME))
                        .unwrap_or_else(|_| paths::DEFAULT_PROXY_LOG_NAME.into());
                    self.proxylog.poll(&path, std::time::Instant::now());
                    self.proxylog.show(ui, self.clipboard.as_mut());
                }
            }
            if self.app_saved_state.show_extra_debug_stuff {
                ui.checkbox(
                    &mut self.app_saved_state.record_all,
                    tr("Record-everything-sent-to-noita"),
                );
            }
        });
        // Server kicks and terminal network exits are not user requests.
        let goto_menu = netman.back_out.load(Ordering::Relaxed)
            || (*leave != LeaveLobby::Closed
                && leave.confirmed(ctx, netman.peer.is_host(), playing, stopped));
        netman
            .enable_recorder
            .store(self.app_saved_state.record_all, Ordering::Relaxed);
        if goto_menu {
            self.self_update.leave();
            self.state = AppState::Connect;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(500));
        match &mut self.state {
            AppState::Connect => {
                self.connect_screen(ctx);
            }
            AppState::ConnectedLobby { netman, .. } => {
                if let steam_networking::ExtraPeerState::CouldNotConnect(err) = netman.peer.state()
                {
                    self.notify_error(err);
                    return;
                }
                self.show_lobby(ctx);
            }
            AppState::Error { message } => {
                let add_contents = |ui: &mut Ui| {
                    ui.heading(tr("error_occured"));
                    ui.label(&*message);
                    ui.button(tr("button_back")).clicked()
                };
                if egui::CentralPanel::default().show(ctx, add_contents).inner {
                    self.state = AppState::Connect;
                }
            }
            AppState::ModManager => {
                egui::CentralPanel::default().show(ctx, draw_bg);
                Window::new(tr("modman"))
                    .auto_sized()
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.set_max_width(600.0);
                        self.modmanager.update(
                            ctx,
                            ui,
                            &mut self.paths,
                            self.steam_state.as_mut().ok(),
                            &self.args,
                        )
                    });
                if self.modmanager.is_done() {
                    self.switch_to_connect();
                }
            }
            AppState::SelfUpdate => {
                egui::CentralPanel::default().show(ctx, draw_bg);
                Window::new(tr("foxy_bundle_help"))
                    .auto_sized()
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.set_max_width(600.0);
                        self.self_update.self_update(ui);
                        if !self.self_update.request_update {
                            self.state = AppState::Connect;
                        }
                    });
            }
            AppState::LangPick => {
                if let Some(lang) = self.args.language.as_deref()
                    && let Ok(li) = lang.parse::<LanguageIdentifier>()
                {
                    self.app_saved_state.lang_id = Some(li.clone());
                    set_current_locale(li);
                    self.state = AppState::ModManager;
                    return;
                }
                egui::CentralPanel::default().show(ctx, draw_bg);
                Window::new(tr("lang_picker"))
                    .auto_sized()
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        for lang in &LANGS {
                            ui.set_max_width(200.0);
                            ui.vertical_centered_justified(|ui| {
                                if ui.button(lang.name()).clicked() {
                                    self.app_saved_state.lang_id = Some(lang.id());
                                    set_current_locale(lang.id())
                                }
                            });
                        }
                        if ui.button(tr("button_confirm")).clicked() {
                            self.state = AppState::ModManager;
                        }
                    });
            }
            AppState::AskSavestateReset => {
                Window::new(tr("An-in-progress-run-has-been-detected"))
                    .auto_sized()
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(ctx, |ui| {
                        ui.label(tr("savestate_desc"));
                        if let Some(error) = self.run_save_state.issue() {
                            ui.colored_label(
                                egui::Color32::RED,
                                format!("{} {error}", tr("foxy_checkpoint_error")),
                            );
                        }
                        ui.horizontal(|ui| {
                            if ui.button(tr("Continue")).clicked() {
                                self.state = AppState::Connect;
                            }
                            if ui.button(tr("New-game")).clicked() {
                                match self.run_save_state.reset() {
                                    Ok(()) => self.state = AppState::Connect,
                                    Err(e) => self.run_save_state.report(Err(e)),
                                }
                            }
                        });
                    });
            }
            AppState::TangledConnecting { peer } => {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.label(tr("ip_wait_for_connection"));
                });
                if peer.state() == tangled::PeerState::Disconnected {
                    self.state = AppState::Error {
                        message: tr("ip_could_not_connect"),
                    };
                    return;
                }
                if peer.my_id().is_some() {
                    let AppState::TangledConnecting { peer } =
                        mem::replace(&mut self.state, AppState::Connect)
                    else {
                        unreachable!();
                    };
                    self.start_connect_step_2(peer);
                }
            }
            AppState::GogModeIssue(target_lobby) => {
                let mut button_back = false;
                let mut button_restart = false;
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.label(format!(
                        "Mismathing modes: Host is in {:?} mode, you're in {:?} mode",
                        target_lobby.kind, self.my_lobby_kind
                    ));
                    button_restart = ui
                        .add(Button::new(tr("Switch-mode-and-restart")).fill(Color32::RED))
                        .clicked();
                    button_back = ui.button(tr("button_back")).clicked();
                });
                if button_restart {
                    let target_lobby = *target_lobby;
                    self.set_settings();
                    let Err(err) = SelfRestarter::new(&self.args, &self.paths).and_then(|mut r| {
                        r.override_lobby_kind(target_lobby.kind)
                            .connect_to(target_lobby)
                            .restart()
                    });
                    self.notify_error(format!("{} {err}", tr("foxy-restart-error")));
                }
                if button_back {
                    self.state = AppState::Connect;
                }
            }
        };
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.set_settings()
    }
}

#[derive(Default)]
struct EndRunButton {
    end_run_confirmation: bool,
}

impl EndRunButton {
    fn show(&mut self, ui: &mut Ui, netman: &mut NetManStopOnDrop) {
        ui.horizontal(|ui| {
            let dirty = netman.dirty.load(Ordering::Relaxed);
            let button = Button::new(tr("launcher_end_run"))
                .small()
                .fill(Color32::LIGHT_RED);
            if !self.end_run_confirmation
                && if dirty {
                    ui.add(button).clicked()
                } else {
                    ui.button(tr("launcher_end_run")).clicked()
                }
            {
                self.end_run_confirmation = true
            } else if self.end_run_confirmation
                && ui.button(tr("launcher_end_run_confirm")).clicked()
            {
                self.end_run_confirmation = false;
                netman.end_run.store(true, Ordering::Relaxed);
            };
            if dirty {
                ui.label(tr("ew-pending"));
            }
        });
    }
}

fn filled_group<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    let style = ui.style();
    let frame = egui::Frame {
        inner_margin: Margin::same(6), // same and symmetric looks best in corners when nesting groups
        stroke: style.visuals.widgets.noninteractive.bg_stroke,
        fill: Color32::from_rgba_premultiplied(21, 22, 26, 236),
        ..Default::default()
    };
    frame.show(ui, add_contents)
}

fn heading_with_underline(ui: &mut Ui, text: impl Into<RichText>) {
    ui.vertical_centered_justified(|ui| {
        ui.heading(text);
    });
    ui.separator();
}

fn square_button_text(ui: &mut Ui, text: &str, size: f32) -> egui::Response {
    let side = ui.available_width();
    ui.add_sized([side, side], Button::new(RichText::new(text).size(size)))
}

fn project_button(ui: &mut Ui) {
    let (project_url, _) = crate::bookkeeping::releases::github_origins();
    ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = 1.0;
        if square_button_text(ui, "GitHub", 11.0)
            .on_hover_text(format!("{}\n{project_url}", tr("button_open_project")))
            .clicked()
        {
            ui.ctx().open_url(OpenUrl::new_tab(project_url));
        }
    });
}

fn draw_bg(ui: &mut Ui) {
    // Stay legible behind the translucent connection groups at every zoom.
    let rect = ui.max_rect();
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, Color32::from_rgb(15, 23, 31));
    let side = rect.height().min(rect.width()) * 0.72;
    let badge = Rect::from_center_size(rect.center(), Vec2::splat(side));
    egui::Image::new(egui::include_image!("../assets/icon.png"))
        .texture_options(TextureOptions::NEAREST)
        .tint(Color32::from_white_alpha(26))
        .paint_at(ui, badge);
}

fn roster_label(
    ui: &mut Ui,
    username: &str,
    role: &str,
    peer: OmniPeerId,
    health: Option<crate::net::PeerHealth>,
) {
    ui.add(egui::Label::new(RichText::new(username).size(14.0)).truncate())
        .on_hover_text(username);
    ui.label(RichText::new(role).size(11.0));
    ui.label(RichText::new(format!("ID {peer}")).monospace().size(11.0));
    if let Some(sample) = health {
        let (key, color) = crate::connection_view::state_label(sample);
        let text = tr(key);
        ui.add(egui::Label::new(RichText::new(&text).color(color).size(11.0)).truncate())
            .on_hover_text(text);
    }
}

fn show_player_list(
    ui: &mut Ui,
    netman: &mut NetManStopOnDrop,
    page: &mut ConnectedMenu,
    connection: &mut crate::connection_view::ConnectionView,
) {
    connection.sample(netman);
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let me = netman.peer.my_id();
        let host = netman.peer.host_id();
        let can_moderate = netman.peer.is_host();
        // One role translation per kind in this frame, even for a large room.
        let guest_role = std::cell::OnceCell::new();
        for (peer, health) in connection.roster(me) {
            let role = if peer == host {
                std::borrow::Cow::Owned(tr("player_host"))
            } else if peer == me {
                std::borrow::Cow::Owned(tr("player_me"))
            } else {
                std::borrow::Cow::Borrowed(guest_role.get_or_init(|| tr("player_player")).as_str())
            };
            let username = connection
                .name(peer)
                .map(std::borrow::Cow::Borrowed)
                .unwrap_or_else(|| std::borrow::Cow::Owned(peer.to_string()));
            let mina = connection.portraits.get(&peer);
            ui.push_id(("player", peer), |ui| {
                ui.group(|ui| {
                    let (color, label) = match netman.integrity_status(peer) {
                        "verified" => (egui::Color32::LIGHT_GREEN, tr("ew-integrity-verified")),
                        "mismatch" => (egui::Color32::LIGHT_RED, tr("ew-integrity-mismatch")),
                        _ => (egui::Color32::YELLOW, tr("ew-integrity-unverified")),
                    };
                    ui.colored_label(color, label).on_hover_ui(|ui| {
                        ui.label(tr("ew-integrity-explain"));
                    });
                    ui.horizontal(|ui| {
                        if let Some(img) = mina {
                            display_player_skin(ui, img, 4.0);
                        }
                        ui.vertical(|ui| roster_label(ui, &username, &role, peer, health));
                    });
                    if peer != me {
                        ui.horizontal_wrapped(|ui| {
                            if can_moderate {
                                if ui.button(tr("foxy-kick")).clicked() {
                                    *page = ConnectedMenu::Review(Review::new(peer, Action::Kick));
                                }
                                if ui.button(tr("foxy-ban")).clicked() {
                                    *page = ConnectedMenu::Review(Review::new(peer, Action::Ban));
                                }
                            }
                            if ui.button(tr("foxy-mods")).clicked() {
                                netman.request_mods(peer);
                                *page = ConnectedMenu::Mods;
                            }
                        });
                    }
                })
            });
        }
    });
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
