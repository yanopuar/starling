//! The launcher's controls for the selected game's display settings.
use super::{Action, DisplayOption, Icon, SettingControl};
use crate::ha_launcher::client::settings::Settings;
use crate::ha_launcher::tr;

/// The badge on the safe-zone section headers. `SettingControl::SectionHeader` borrows its
/// text, so the caller keeps this alive beside the rows (as it keeps `values`).
pub(super) fn display_header() -> String {
    tr(
        "starling.launcher.settings.display.section_header",
        "Display",
    )
}

pub(super) fn values(settings: &Settings) -> [String; DisplayOption::ALL.len()] {
    DisplayOption::ALL.map(|option| {
        let value = option.value(settings);
        if option.margin_preview().is_some() {
            format!("{value}%")
        } else {
            format!("{} ›", option.choice_name(value))
        }
    })
}

pub(super) fn rows<'a>(
    settings: &Settings,
    values: &'a [String; DisplayOption::ALL.len()],
    display_header: &'a str,
) -> Vec<(String, String, SettingControl<'a>)> {
    use DisplayOption as D;
    let mut rows = Vec::new();
    for (option, label) in D::ALL.into_iter().zip(values) {
        let section = match option {
            D::SafeHorizontal => Some(tr(
                "starling.launcher.settings.display.hud_safe_zone",
                "HUD Safe Zone",
            )),
            D::ButtonsHorizontal => Some(tr(
                "starling.launcher.settings.display.button_safe_zone",
                "Button Safe Zone",
            )),
            D::InterfaceHorizontal => Some(tr(
                "starling.launcher.settings.display.interface_safe_zone",
                "Interface Safe Zone",
            )),
            _ => None,
        };
        if let Some(title) = section {
            rows.push((
                title,
                tr(
                    "starling.launcher.settings.display.margins_from_window_edges",
                    "Game margins from the current window edges",
                ),
                SettingControl::SectionHeader(display_header, Icon::Monitor),
            ));
        }
        let control = if option.margin_preview().is_some() {
            SettingControl::Slider {
                value_label: label,
                fraction: option.value(settings) as f32 / option.max() as f32,
                minus_action: Action::DisplayMarginDelta(option, -1),
                plus_action: Action::DisplayMarginDelta(option, 1),
            }
        } else {
            SettingControl::Button(label, Action::GameDisplay(option), false)
        };
        rows.push((
            option.name().to_owned(),
            tr(
                "starling.launcher.settings.display.shared_with_video_settings",
                "Shared with the game's Video Settings",
            ),
            control,
        ));
    }
    rows
}
