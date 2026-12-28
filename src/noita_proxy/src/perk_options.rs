//! UI boundary for the existing disabled_globals CSV. An unchecked perk
//! is still obtainable. It only stops copying the pickup to other players.
use crate::tr;
use eframe::egui::{TextEdit, Ui};

pub(crate) const RECOMMENDED: &str = "GENOME_MORE_LOVE,GENOME_MORE_HATRED,GLOBAL_GORE";
const EXPLOSIVE: &str = "EXPLODING_GOLD";
const TEAM: [(&str, &str); 8] = [
    ("NO_MORE_SHUFFLE", "ew-team-order"),
    ("EXTRA_MONEY", "ew-team-income"),
    ("GOLD_IS_FOREVER", "ew-team-keep"),
    ("EXTRA_MONEY_TRICK_KILL", "ew-team-trick"),
    ("TRICK_BLOOD_MONEY", "ew-team-blood"),
    ("EXTRA_SHOP_ITEM", "ew-team-shop"),
    ("PEACE_WITH_GODS", "ew-team-peace"),
    ("UNLIMITED_SPELLS", "ew-team-infinite"),
];
const OPTIONAL: [(&str, &str); 3] = [
    ("GENOME_MORE_LOVE", "ew-team-love"),
    ("GENOME_MORE_HATRED", "ew-team-hate"),
    ("GLOBAL_GORE", "ew-team-gore"),
];

fn ids(csv: &str) -> impl Iterator<Item = &str> {
    csv.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty() && *s != "-")
}

fn contains(csv: &str, id: &str) -> bool {
    ids(csv).any(|s| s == id)
}

fn set(csv: &mut String, id: &str, present: bool) {
    let mut list: Vec<_> = ids(csv).filter(|s| *s != id).collect();
    if present {
        list.push(id);
    }
    *csv = list.join(",");
}

// The local bridge tokenizes on spaces. Keep every comma-delimited
// entry. An explicit all-enabled setting must differ from a missing option.
pub(crate) fn normalized(csv: &str) -> String {
    let mut list: Vec<_> = ids(csv).collect();
    list.sort_unstable();
    list.dedup();
    list.join(",")
}

pub(crate) fn wire(disabled: Option<&str>) -> String {
    let list = normalized(disabled.unwrap_or(RECOMMENDED));
    if list.is_empty() { "-".into() } else { list }
}

fn toggle(ui: &mut Ui, excluded: &mut String, banned: &str, id: &str, key: &str) {
    let mut enabled = !contains(excluded, id);
    let unavailable = contains(banned, id);
    ui.add_enabled_ui(!unavailable, |ui| {
        if ui
            .checkbox(&mut enabled, tr(key))
            .on_hover_text(id)
            .on_disabled_hover_text(if unavailable {
                tr("ew-team-banned")
            } else {
                id.into()
            })
            .changed()
        {
            set(excluded, id, !enabled);
        }
    });
}

pub(crate) fn count(excluded: Option<&str>, banned: Option<&str>) -> usize {
    let csv = excluded.unwrap_or(RECOMMENDED);
    let list = banned.unwrap_or_default();
    TEAM.into_iter()
        .chain(OPTIONAL)
        .filter(|(k, _)| !contains(csv, k) && !contains(list, k))
        .count()
}

pub(crate) fn show(ui: &mut Ui, excluded: &mut Option<String>, banned: &mut Option<String>) {
    let mut csv = excluded.as_deref().unwrap_or(RECOMMENDED).to_owned();
    let mut blacklist = banned.clone().unwrap_or_default();
    ui.strong(tr("ew-global-perks"));
    ui.label(tr("ew-team-owner"));
    let mut deny = contains(&blacklist, EXPLOSIVE);
    if ui
        .checkbox(&mut deny, tr("ew-team-no-explosive"))
        .on_hover_text(EXPLOSIVE)
        .changed()
    {
        set(&mut blacklist, EXPLOSIVE, deny);
        *banned = (!blacklist.is_empty()).then_some(blacklist.clone());
    }
    ui.add_space(4.0);
    ui.label(tr("ew-team-copy"));
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr("ew-team-recommended")).clicked() {
            for (id, _) in TEAM {
                set(&mut csv, id, false);
            }
            for (id, _) in OPTIONAL {
                set(&mut csv, id, true);
            }
        }
        if ui.button(tr("ew-team-personal")).clicked() {
            for (id, _) in TEAM.into_iter().chain(OPTIONAL) {
                set(&mut csv, id, true);
            }
        }
    });
    let count = count(Some(&csv), Some(&blacklist));
    eframe::egui::CollapsingHeader::new(format!("{}   {count}/11", tr("ew-team-list")))
        .id_salt(("team_perk_rules", ui.is_enabled()))
        .default_open(!ui.is_enabled())
        .show(ui, |ui| {
            for (id, key) in TEAM {
                toggle(ui, &mut csv, &blacklist, id, key);
            }
            ui.separator();
            ui.strong(tr("ew-team-optional"));
            ui.label(tr("ew-team-world"));
            for (id, key) in OPTIONAL {
                toggle(ui, &mut csv, &blacklist, id, key);
            }
            ui.add_space(4.0);
            ui.label(tr("ew-team-exceptions"))
                .on_hover_text(tr("ew-global-perks-help"));
            ui.add(TextEdit::singleline(&mut csv).desired_width(f32::INFINITY))
                .on_hover_text(tr("ew-global-perks-help"))
                .on_disabled_hover_text(tr("ew-global-perks-help"));
        });
    if csv != excluded.as_deref().unwrap_or(RECOMMENDED) {
        *excluded = (csv != RECOMMENDED).then_some(csv);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn equivalent_perk_rules_do_not_require_a_new_run() {
        let current = crate::game_settings::GameSettings::default();
        let mut edited = current.clone();
        edited.disabled_globals = Some("GLOBAL_GORE, GENOME_MORE_HATRED,GENOME_MORE_LOVE".into());
        edited.perk_ban_list = Some(String::new());
        assert!(current.same_run_rules(&edited));
        edited.perk_ban_list = Some(EXPLOSIVE.to_owned());
        assert!(!current.same_run_rules(&edited));
        edited.perk_ban_list = None;
        edited.disabled_globals = Some(String::new());
        assert!(!current.same_run_rules(&edited));
    }

    #[test]
    fn personal_dangers_never_enter_team_options() {
        let rules = include_str!("../../../Noita/mods/quant.ew/files/core/perk_rules.lua");
        for (kind, options) in [("team", TEAM.as_slice()), ("optional", OPTIONAL.as_slice())] {
            let start = format!("group(\"{kind}\", [[");
            let list = rules
                .split_once(&start)
                .unwrap()
                .1
                .split_once("]]")
                .unwrap()
                .0;
            let ids: Vec<_> = list.split_whitespace().collect();
            assert_eq!(ids, options.iter().map(|p| p.0).collect::<Vec<_>>());
            assert!(!ids.contains(&EXPLOSIVE));
            for id in ids {
                assert_eq!(contains(&wire(None), id), kind == "optional");
            }
        }
    }

    #[test]
    fn explicit_empty_csv_differs_from_no_choice_and_preserves_extension_ids() {
        assert_eq!(
            wire(None),
            "GENOME_MORE_HATRED,GENOME_MORE_LOVE,GLOBAL_GORE"
        );
        assert_eq!(wire(Some(" , ")), "-");
        let mut csv = "CUSTOM, EXTRA_MONEY , CUSTOM2,EXTRA_MONEY".to_string();
        set(&mut csv, "EXTRA_MONEY", false);
        assert_eq!(csv, "CUSTOM,CUSTOM2");
        assert!(!contains(&csv, "CUST"));
        set(&mut csv, "EXTRA_MONEY", true);
        assert_eq!(wire(Some(&csv)), "CUSTOM,CUSTOM2,EXTRA_MONEY");
        assert_eq!(normalized("A,  B,,A\tC"), "A,B,C");
    }
}

#[cfg(test)]
#[test]
fn front_page_count_matches_the_usable_team_choices() {
    assert_eq!(count(None, None), 8);
    assert_eq!(count(Some("-"), None), 11);
    assert_eq!(
        count(
            Some("EXTRA_MONEY,GENOME_MORE_HATRED"),
            Some("EXTRA_MONEY, NEVER, EXTRA_SHOP_ITEM")
        ),
        8
    );
    assert_eq!(count(None, Some(EXPLOSIVE)), 8);
}
