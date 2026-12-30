//! Render the same controls used by the window, without a display or an audio device.
use super::*;
use crate::{
    PlayerPicker,
    game_settings::{GameMode, LocalHealthMode},
};
use egui::{Event, FullOutput, Pos2, RawInput, Shape, TextureId, vec2};

fn frame(
    ctx: &Context,
    width: f32,
    events: Vec<Event>,
    mut content: impl FnMut(&mut Ui),
) -> FullOutput {
    ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width + 16., 2400.))),
            events,
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let max = ui.available_width();
                content(ui);
                assert!(
                    ui.min_rect().width() <= max + 1.,
                    "content {} exceeds {max}",
                    ui.min_rect().width()
                );
            });
        },
    )
}

fn click_radio(enabled: bool) -> GameSettings {
    let ctx = Context::default();
    App::set_fonts(&ctx);
    let mut rules = GameSettings {
        game_mode: Some(GameMode::SharedHealth),
        ..Default::default()
    };
    let mut show = |ui: &mut Ui| rules.show_editor(ui, enabled);
    click_label(&ctx, 318., &mut show, &tr("Local-health-alt"));
    rules
}

fn click_label(ctx: &Context, width: f32, mut show: impl FnMut(&mut Ui), label: &str) {
    let first = frame(ctx, width, vec![], &mut show);
    let pos = first
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing setting label {label}"));
    for pressed in [true, false] {
        let events = vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            },
        ];
        frame(ctx, width, events, &mut show);
    }
}

#[test]
fn project_button_opens_only_the_official_repository_on_click() {
    let ctx = Context::default();
    App::set_fonts(&ctx);
    let mut links = vec![];
    click_label(
        &ctx,
        44.,
        |ui| {
            project_button(ui);
            let released = ui.input(|input| input.pointer.primary_released());
            ui.ctx().output(|out| {
                for command in &out.commands {
                    if let egui::OutputCommand::OpenUrl(link) = command {
                        assert!(released, "project links must require a click");
                        links.push(link.clone());
                    }
                }
            });
        },
        "GitHub",
    );
    assert_eq!(
        links,
        [OpenUrl::new_tab(
            "https://github.com/Akseleron/foxy-noita-coop"
        )]
    );
}

#[test]
fn project_button_has_a_localized_hint_in_each_language() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/lang");
    for locale in &LANGS {
        let lang = locale.id().to_string();
        let file = std::fs::read_to_string(root.join(&lang).join("main.ftl")).unwrap();
        let hint = file
            .lines()
            .find_map(|line| line.strip_prefix("button_open_project = "))
            .unwrap_or_else(|| panic!("missing project button in {lang}"));
        assert!(
            hint.contains("Foxy Noita Co-op") && hint.contains("GitHub"),
            "{lang}"
        );
    }
}

#[test]
fn detached_banner_waits_for_host_without_hiding_steam_retry() {
    let ctx = Context::default();
    App::set_fonts(&ctx);
    let now = Instant::now();
    let mut since = None;
    assert!(!long_resync(&mut since, true, now));
    let later = now + Duration::from_secs(60);
    assert!(long_resync(&mut since, true, later));
    assert!(!long_resync(&mut since, false, later));
    assert!(!long_resync(&mut since, true, later));

    let mut retry = false;
    click_label(
        &ctx,
        910.,
        |ui| {
            retry |= recovery_banner(ui, true, false, true, Some(("foxy-lobby-unverified", true)));
        },
        &tr("foxy-retry-lobby"),
    );
    assert!(retry);
    for (detached, ready, delayed, expected) in [
        (true, false, true, "foxy-resync-wait"),
        (true, true, false, "foxy-resync-relaunch"),
        (false, false, false, "foxy-protocol-waiting"),
    ] {
        let output = frame(&ctx, 460., vec![], |ui| {
            assert!(!recovery_banner(ui, detached, ready, delayed, None));
        });
        let labels = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(labels.contains(&tr(expected).as_str()), "{labels:?}");
        assert_eq!(labels.contains(&tr("foxy-resync-delayed").as_str()), delayed);
    }
}

#[test]
fn local_position_limit_all_choices_fit_and_restore_auto() {
    use crate::net::MotionRate::{Auto, Hz5, Hz10, Hz20};
    let ctx = Context::default();
    App::set_fonts(&ctx);
    for width in [318., 540., 850.] {
        let mut rate = Auto;
        let auto = tr("foxy-motion-auto");
        for (text, expected) in [
            ("20", Hz20),
            ("10", Hz10),
            ("5", Hz5),
            (auto.as_str(), Auto),
        ] {
            click_label(
                &ctx,
                width,
                |ui| crate::connection_view::motion_settings(ui, &mut rate),
                text,
            );
            assert_eq!(rate, expected);
        }
    }
}

#[test]
fn same_russian_editor_click_changes_host_but_not_guest_and_all_modes_fit() {
    struct English;
    impl Drop for English {
        fn drop(&mut self) {
            set_current_locale("en-US".parse().unwrap());
        }
    }
    let _reset = English;
    set_current_locale("ru-RU".parse().unwrap());
    let options = Context::default();
    App::set_fonts(&options);
    let mut quick = GameSettings {
        perk_ban_list: Some("EXPLODING_GOLD".into()),
        disabled_globals: Some("GENOME_MORE_LOVE,GLOBAL_GORE".into()),
        ..Default::default()
    };
    let original = quick.clone();
    frame(&options, 318., vec![], |ui| quick.quick_rules(ui));
    assert_eq!(quick, original);
    click_label(
        &options,
        318.,
        |ui| quick.quick_rules(ui),
        &tr("ew-share-gold"),
    );
    assert_eq!(quick.share_gold, Some(true));
    click_label(
        &options,
        318.,
        |ui| quick.quick_rules(ui),
        &tr("game_mode_LocalNormal"),
    );
    frame(&options, 318., vec![], |ui| quick.quick_rules(ui));
    click_label(
        &options,
        318.,
        |ui| quick.quick_rules(ui),
        &tr("game_mode_LocalAlternate"),
    );
    assert_eq!(
        quick.game_mode,
        Some(GameMode::LocalHealth(LocalHealthMode::Alternate))
    );
    quick.game_mode = None;
    quick.share_gold = None;
    assert_eq!(quick, original);
    assert_eq!(click_radio(false).game_mode, Some(GameMode::SharedHealth));
    assert_eq!(
        click_radio(true).game_mode,
        Some(GameMode::LocalHealth(LocalHealthMode::Alternate))
    );
    // Loading a legacy stationary profile must not start a timer or opt
    // into movement. Deliberately choosing either running preset should.
    let mut stationary = GameSettings {
        game_mode: Some(GameMode::LocalHealth(LocalHealthMode::Alternate)),
        local_health_alternate_dont_run: Some(true),
        share_gold: Some(true),
        ..Default::default()
    };
    let saved = stationary.clone();
    let controls = Context::default();
    App::set_fonts(&controls);
    frame(&controls, 540., vec![], |ui| stationary.quick_rules(ui));
    click_label(
        &controls,
        540.,
        |ui| stationary.show_editor(ui, false),
        &tr("game_mode_LocalHeartOnly"),
    );
    assert_eq!(stationary, saved);
    click_label(
        &controls,
        540.,
        |ui| stationary.show_editor(ui, true),
        &tr("game_mode_LocalHeartOnly"),
    );
    assert_eq!(
        stationary.game_mode,
        Some(GameMode::LocalHealth(LocalHealthMode::HeartOnly))
    );
    assert_eq!(stationary.local_health_alternate_dont_run, None);
    assert_eq!(stationary.share_gold, Some(true));

    for (preset, mode) in [
        ("game_mode_LocalAlternate", LocalHealthMode::Alternate),
        ("game_mode_LocalHeartOnly", LocalHealthMode::HeartOnly),
    ] {
        let options = Context::default();
        App::set_fonts(&options);
        let mut quick = saved.clone();
        click_label(
            &options,
            540.,
            |ui| quick.quick_rules(ui),
            &tr("foxy-heart-still-timed"),
        );
        frame(&options, 540., vec![], |ui| quick.quick_rules(ui));
        click_label(&options, 540., |ui| quick.quick_rules(ui), &tr(preset));
        assert_eq!(quick.game_mode, Some(GameMode::LocalHealth(mode)));
        assert_eq!(quick.local_health_alternate_dont_run, None);
        assert_eq!(quick.share_gold, Some(true));
    }
    let ctx = Context::default();
    App::set_fonts(&ctx);
    for mode in [
        GameMode::SharedHealth,
        GameMode::LocalHealth(LocalHealthMode::Normal),
        GameMode::LocalHealth(LocalHealthMode::Alternate),
        GameMode::LocalHealth(LocalHealthMode::HeartOnly),
        GameMode::LocalHealth(LocalHealthMode::PermaDeath),
        GameMode::LocalHealth(LocalHealthMode::PvP),
    ] {
        let key = format!("game_mode_{mode}");
        assert_ne!(tr(&key), key);
        for width in [318., 540., 850.] {
            let mut rules = GameSettings {
                game_mode: Some(mode),
                use_constant_seed: true,
                seed: 1,
                timed: Some(true),
                ..Default::default()
            };
            let original = rules.clone();
            frame(&ctx, width, vec![], |ui| {
                rules.show_active_mode(ui);
                rules.show_editor(ui, false);
            });
            assert_eq!(rules, original);
        }
    }
    for width in [318., 540., 850.] {
        let mut appearance = PlayerAppearance {
            player_picker: PlayerPicker::PlayerAlt,
            ..Default::default()
        };
        frame(&ctx, width, vec![], |ui| {
            appearance.mina_color_picker(ui, None, RgbaImage::new(7, 16))
        });
    }
}

#[test]
fn unchanged_lobby_preview_does_not_upload_a_new_texture_every_frame() {
    let ctx = Context::default();
    let mut img = RgbaImage::new(7, 16);
    for (color, expected) in [(0, 1), (0, 0), (255, 1), (255, 0)] {
        img.put_pixel(0, 0, image::Rgba([0, 0, 0, color]));
        let output = frame(&ctx, 318., vec![], |ui| {
            display_player_skin(ui, img.clone(), 4.)
        });
        let avatars = output
            .textures_delta
            .set
            .iter()
            .filter(|(id, _)| *id != TextureId::default())
            .count();
        assert_eq!(avatars, expected);
    }
}

#[test]
fn roster_distinguishes_same_named_participants_and_long_steam_ids() {
    use crate::net::PeerHealth;
    let ctx = Context::default();
    App::set_fonts(&ctx);
    let mut expected = Vec::new();
    let result = frame(&ctx, 154., vec![], |ui| {
        expected.clear();
        for (number, recovering) in [(2, true), (3, false), (u64::MAX, false)] {
            let id = OmniPeerId(number);
            let mut health = PeerHealth {
                id,
                ready: true,
                since_frame: None,
                stats: Default::default(),
            };
            health.stats.recovering = recovering;
            roster_label(ui, "Guest QA", "Guest", id, Some(health));
            expected.push(format!("ID {id}"));
            expected.push(tr(if recovering {
                "foxy-net-recovering"
            } else {
                "foxy-net-ok"
            }));
        }
        roster_label(ui, &"Широкое имя".repeat(4), "Guest", OmniPeerId(7), None);
    });
    let text = result
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.text()),
            _ => None,
        })
        .collect::<Vec<_>>();
    for label in &expected {
        assert!(
            text.contains(&label.as_str()),
            "Missing {label} in {text:?}"
        );
    }
}

mod lobby_controls {
    use super::*;

    struct Lobby {
        ctx: Context,
        page: ConnectedMenu,
        prompt: LeaveLobby,
        exits: usize,
        host: bool,
        width: f32,
    }

    impl Lobby {
        fn new(width: f32, host: bool) -> Self {
            let ctx = Context::default();
            App::set_fonts(&ctx);
            Self {
                ctx,
                page: ConnectedMenu::Normal,
                prompt: LeaveLobby::default(),
                exits: 0,
                host,
                width,
            }
        }

        fn render(&mut self, events: Vec<Event>) -> FullOutput {
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(self.width, 520.0));
            self.ctx.run(
                RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::SidePanel::left("players")
                        .resizable(false)
                        .exact_width(230.0)
                        .show(ctx, |ui| {
                            if self.prompt != LeaveLobby::Closed {
                                ui.disable();
                            }
                            self.prompt.footer(ui);
                        });
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if self.prompt != LeaveLobby::Closed {
                            ui.disable();
                        }
                        let available = ui.available_width();
                        lobby_tabs(ui, &mut self.page, tr("fox-updates"), true, true);
                        assert!(ui.min_rect().width() <= available + 1.0);
                    });
                    if self.prompt.confirmed(ctx, self.host, true, false) {
                        self.exits += 1;
                    }
                },
            )
        }

        fn position(&mut self, key: &str) -> Pos2 {
            self.render(Vec::new());
            let output = self.render(Vec::new());
            let label = tr(key);
            assert_ne!(label, key);
            let rect = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing lobby label {label}"));
            assert!(rect.left() >= 0.0 && rect.right() <= self.width && rect.bottom() <= 520.0);
            rect.center()
        }

        fn click(&mut self, pos: Pos2) {
            for pressed in [true, false] {
                self.render(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]);
            }
        }

        fn key(&mut self, key: Key) {
            for pressed in [true, false] {
                self.render(vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Default::default(),
                }]);
            }
        }

        fn open(&mut self) {
            let exit = self.position("ew-back-out");
            assert!(exit.x < 230.0 && exit.y > 450.0);
            self.click(exit);
            assert!(self.prompt == LeaveLobby::Open);
            assert_eq!(self.exits, 0);
            self.position(if self.host {
                "ew-leave-host"
            } else {
                "ew-leave-guest"
            });
            self.position("ew-leave-running");
        }
    }

    #[test]
    fn updates_are_safe_and_backdrop_cannot_activate_a_tab() {
        for width in [560.0, 800.0, 1200.0] {
            let mut lobby = Lobby::new(width, false);
            let updates = lobby.position("fox-updates");
            assert!(updates.x > 230.0 && updates.y < 200.0);
            lobby.click(updates);
            assert!(lobby.page == ConnectedMenu::Updates);
            assert!(lobby.prompt == LeaveLobby::Closed);
            let other = lobby.position("ew-tab-lobby");
            lobby.open();
            lobby.click(other);
            assert!(lobby.prompt == LeaveLobby::Closed);
            assert!(lobby.page == ConnectedMenu::Updates);
            assert_eq!(lobby.exits, 0);
        }
    }

    #[test]
    fn enter_escape_and_stay_cancel_and_only_confirm_leaves_once() {
        for host in [false, true] {
            let mut lobby = Lobby::new(800.0, host);
            for key in [Key::Enter, Key::Escape] {
                lobby.open();
                lobby.key(key);
                assert!(lobby.prompt == LeaveLobby::Closed);
                assert_eq!(lobby.exits, 0);
            }
            lobby.open();
            let stay = lobby.position("ew-leave-stay");
            lobby.click(stay);
            assert!(lobby.prompt == LeaveLobby::Closed);
            assert_eq!(lobby.exits, 0);
            lobby.open();
            let confirm = lobby.position("ew-leave-confirm");
            lobby.click(confirm);
            lobby.render(Vec::new());
            assert!(lobby.prompt == LeaveLobby::Closed);
            assert_eq!(lobby.exits, 1);
        }
    }

    #[test]
    fn opening_click_and_cancel_plus_confirm_cannot_exit() {
        let mut prompt = LeaveLobby::Opening;
        assert!(!prompt.decide(false, true));
        assert!(prompt == LeaveLobby::Open);
        assert!(!prompt.decide(true, true));
        assert!(prompt == LeaveLobby::Closed);
        assert!(!prompt.decide(false, true));
    }
}
