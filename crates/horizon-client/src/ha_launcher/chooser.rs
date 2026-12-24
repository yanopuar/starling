//! Explicit, scrollable selections. Values never cycle on repeated button taps.
use super::{
    Launcher,
    pages::{Action, button_rounded},
};
// This file is a submodule of `launcher`, so the launcher-wide text helpers
// in `ha_launcher` are one level further up.
use super::super::{LANGUAGES, language_code, tr, trf};
use crate::ha_launcher::catalog::RendererMode;
use crate::ha_launcher::client::android_display::DisplayOption;
use crate::ha_launcher::client::ui_theme::{Face, Ui, color::with_alpha};

pub(super) enum Kind {
    Display(DisplayOption),
    DisplayHz,
    CacheBudget,
    WorkerLimit,
    Renderer,
    RenderScale,
    Profile,
    InputHost,
    UiScale,
    ControlProfile,
    Language,
}
pub(super) struct Chooser {
    title: String,
    help: String,
    device: Option<String>,
    choices: Vec<(String, String, Action, bool)>,
    /// Starling: a Delete at the right of a choice (a profile's), by its index.
    deletes: Vec<Option<Action>>,
    pub scroll: f32,
}
impl Launcher {
    pub(super) fn open_chooser(&mut self, kind: Kind) {
        crate::ha_launcher::platform::hide();
        self.catalog.editing = None;
        let device = if matches!(kind, Kind::Renderer) {
            self.renderer.as_ref().map(|r| {
                trf(
                    "starling.launcher.chooser.gpu_info",
                    "GPU: %s / %s %s",
                    &[&r.info.name, &r.info.driver, &r.info.driver_info],
                )
            })
        } else {
            None
        };
        let c = &self.catalog.config;
        let mut deletes = Vec::new();
        let (title, help, choices) = match kind {
            Kind::Display(option) => {
                let current = option.value(&c.game_settings(&self.home));
                (
                    option.name().to_owned(),
                    tr(
                        "starling.launcher.chooser.display.help",
                        "Saved for the selected game instance.",
                    ),
                    (0..=option.max())
                        .map(|value| {
                            (
                                option.choice_name(value).into(),
                                String::new(),
                                Action::ChooseDisplay(option, value),
                                current == value,
                            )
                        })
                        .collect(),
                )
            }
            Kind::CacheBudget => (
                tr(
                    "starling.launcher.chooser.cache_budget.title",
                    "Reusable RAM cache",
                ),
                tr(
                    "starling.launcher.chooser.cache_budget.help",
                    "Decoded sounds (80%) and empty mesh buffers (20%). Recreated at the same quality. Smaller budgets can increase CPU work. Not total RAM/VRAM. Applies on next Play.",
                ),
                [0, 16, 32, 64, 128, 256]
                    .into_iter()
                    .map(|mib| {
                        (
                            if mib == 0 {
                                tr(
                                    "starling.launcher.chooser.cache_budget.engine_default",
                                    "Engine default (80 MiB)",
                                )
                            } else {
                                format!("{mib} MiB")
                            },
                            String::new(),
                            Action::ChooseCacheBudget(mib),
                            c.cache_budget_mib == mib,
                        )
                    })
                    .collect(),
            ),
            Kind::WorkerLimit => (
                tr(
                    "starling.launcher.chooser.worker_limit.title",
                    "Chunk worker limit",
                ),
                tr(
                    "starling.launcher.chooser.worker_limit.help",
                    "Ceiling for generation and meshing workers, not all app threads. Lower values can reduce CPU contention but slow loading. Applies on next Play.",
                ),
                (0..=64u32)
                    .map(|limit| {
                        (
                            if limit == 0 {
                                tr(
                                    "starling.launcher.chooser.worker_limit.no_limit",
                                    "No additional limit",
                                )
                            } else {
                                trf(
                                    "starling.launcher.chooser.worker_limit.workers",
                                    "%s worker(s)",
                                    &[&limit],
                                )
                            },
                            String::new(),
                            Action::ChooseWorkerLimit(limit),
                            c.worker_limit == limit,
                        )
                    })
                    .collect(),
            ),
            Kind::DisplayHz => (
                tr(
                    "starling.launcher.chooser.display_hz.title",
                    "Display refresh rate",
                ),
                tr(
                    "starling.launcher.chooser.display_hz.help",
                    "An Android display preference, not a game FPS cap. Unsupported rates may be ignored.",
                ),
                crate::ha_launcher::device_preferences::DISPLAY_RATES
                    .into_iter()
                    .map(|hz| {
                        (
                            if hz == 0 {
                                tr(
                                    "starling.launcher.chooser.display_hz.system_default",
                                    "System default",
                                )
                            } else {
                                format!("{hz} Hz")
                            },
                            String::new(),
                            Action::ChooseDisplayHz(hz),
                            c.device.display_hz == hz,
                        )
                    })
                    .collect(),
            ),
            Kind::RenderScale => {
                let current = c.game_render_scale(&self.home).percent();
                let mut choices: Vec<_> = crate::ha_launcher::display::RenderScale::PRESETS
                    .into_iter()
                    .map(|percent| {
                        (
                            format!("{percent}%"),
                            if percent == 100 {
                                tr(
                                    "starling.launcher.chooser.render_scale.native",
                                    "Native resolution",
                                )
                            } else if percent > 100 {
                                tr(
                                    "starling.launcher.chooser.render_scale.higher",
                                    "Higher 3D rendering resolution",
                                )
                            } else {
                                tr(
                                    "starling.launcher.chooser.render_scale.lower",
                                    "Lower 3D rendering resolution",
                                )
                            },
                            Action::ChooseRenderScale(
                                crate::ha_launcher::display::RenderScale::new(percent),
                            ),
                            current == percent,
                        )
                    })
                    .collect();
                choices.push((
                    tr(
                        "starling.launcher.chooser.render_scale.custom",
                        "Custom percentage...",
                    ),
                    tr(
                        "starling.launcher.chooser.render_scale.custom_hint",
                        "Enter a value from 25 to 200",
                    ),
                    Action::Field("render_scale"),
                    false,
                ));
                (
                    tr(
                        "starling.launcher.chooser.render_scale.title",
                        "Client resolution",
                    ),
                    tr(
                        "starling.launcher.chooser.render_scale.help",
                        "Small screens retain a usable menu size.",
                    ),
                    choices,
                )
            }
            Kind::InputHost => (
                tr("starling.launcher.chooser.input.title", "Input mode"),
                tr(
                    "starling.launcher.chooser.input.help",
                    "Mouse mode uses a physical keyboard. Touch mode keeps the Android keyboard.",
                ),
                crate::ha_launcher::catalog::InputHost::ALL
                    .into_iter()
                    .map(|mode| {
                        (
                            mode.label().into(),
                            String::new(),
                            Action::ChooseInputHost(mode),
                            c.input_host == mode,
                        )
                    })
                    .collect(),
            ),
            Kind::Renderer => (
                tr("starling.launcher.chooser.renderer.title", "Rendering mode"),
                tr(
                    "starling.launcher.chooser.renderer.help",
                    "Uses the system GPU driver. Applies on the next game launch.",
                ),
                vec![
                    (
                        tr(
                            "starling.launcher.chooser.renderer.opengl",
                            "OpenGL ES / experimental",
                        ),
                        tr(
                            "starling.launcher.chooser.renderer.opengl_desc",
                            "For older GPUs. Requires ES 3.0+ and sufficient driver limits.",
                        ),
                        Action::ChooseRenderer(RendererMode::OpenGl),
                        c.renderer == RendererMode::OpenGl,
                    ),
                    (
                        tr(
                            "starling.launcher.chooser.renderer.vulkan_batching",
                            "Vulkan / GPU batching",
                        ),
                        tr(
                            "starling.launcher.chooser.renderer.vulkan_batching_desc",
                            "Optimized Vulkan pipeline with per-page draw batching and high-throughput chunk streaming.",
                        ),
                        Action::ChooseRenderer(RendererMode::Vulkan),
                        c.renderer == RendererMode::Vulkan,
                    ),
                    (
                        tr(
                            "starling.launcher.chooser.renderer.vulkan_compat",
                            "Vulkan / compatibility",
                        ),
                        tr(
                            "starling.launcher.chooser.renderer.vulkan_compat_desc",
                            "Standard Vulkan rendering path with direct per-section draws.",
                        ),
                        Action::ChooseRenderer(RendererMode::VulkanCompatibility),
                        c.renderer == RendererMode::VulkanCompatibility,
                    ),
                ],
            ),
            Kind::Profile => {
                let mut ids = vec![0, c.profile];
                ids.extend(
                    std::fs::read_dir(self.home.join("profiles"))
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter(|e| e.path().is_dir())
                        .filter_map(|e| {
                            e.file_name()
                                .to_str()?
                                .strip_prefix("profile-")?
                                .parse::<u32>()
                                .ok()
                        }),
                );
                ids.sort_unstable();
                ids.dedup();
                let next = ids.last().copied().unwrap_or(0).checked_add(1);
                // Every profile but the game folder itself (0) can be deleted.
                deletes = ids
                    .iter()
                    .map(|&id| (id != 0).then_some(Action::DeleteProfile(id)))
                    .collect();
                let mut choices: Vec<_> = ids
                    .into_iter()
                    .map(|id| {
                        (
                            // As the Play page counts them: Profile 1 is the game folder (0).
                            trf(
                                "starling.launcher.chooser.profile.name",
                                "Profile %s",
                                &[&(id + 1)],
                            ),
                            if id == 0 {
                                tr(
                                    "starling.launcher.chooser.profile.default",
                                    "Default profile",
                                )
                            } else {
                                tr(
                                    "starling.launcher.chooser.profile.separate",
                                    "Separate saves, mods and packs",
                                )
                            },
                            Action::ChooseProfile(id),
                            id == c.profile,
                        )
                    })
                    .collect();
                if let Some(id) = next {
                    choices.push((
                        tr("starling.launcher.chooser.profile.create", "Create profile"),
                        trf(
                            "starling.launcher.chooser.profile.create_named",
                            "Create Profile %s",
                            &[&(id + 1)],
                        ),
                        Action::ChooseProfile(id),
                        false,
                    ));
                }
                (
                    tr("starling.launcher.chooser.profile.title", "Choose profile"),
                    tr(
                        "starling.launcher.chooser.profile.help",
                        "Each profile keeps its own game settings and saves.",
                    ),
                    choices,
                )
            }
            Kind::UiScale => (
                tr(
                    "starling.launcher.chooser.ui_scale.title",
                    "Launcher UI scale",
                ),
                tr(
                    "starling.launcher.chooser.ui_scale.help",
                    "Adapts the launcher to your phone's DPI. Increase or decrease if touch controls and text feel too small or too large.",
                ),
                vec![
                    (
                        0u32,
                        tr(
                            "starling.launcher.chooser.ui_scale.auto",
                            "Auto (Phone DPI)",
                        ),
                        tr(
                            "starling.launcher.chooser.ui_scale.auto_desc",
                            "Automatically matches your display's DPI density",
                        ),
                    ),
                    (
                        85,
                        tr(
                            "starling.launcher.chooser.ui_scale.compact",
                            "85% (Compact)",
                        ),
                        tr(
                            "starling.launcher.chooser.ui_scale.compact_desc",
                            "Fits more rows on screen",
                        ),
                    ),
                    (
                        100,
                        tr(
                            "starling.launcher.chooser.ui_scale.default",
                            "100% (Default DPI)",
                        ),
                        tr(
                            "starling.launcher.chooser.ui_scale.default_desc",
                            "Standard phone DPI scaling",
                        ),
                    ),
                    (
                        115,
                        tr("starling.launcher.chooser.ui_scale.large", "115% (Large)"),
                        tr(
                            "starling.launcher.chooser.ui_scale.large_desc",
                            "Larger buttons, cards and text",
                        ),
                    ),
                    (
                        130,
                        tr(
                            "starling.launcher.chooser.ui_scale.extra_large",
                            "130% (Extra Large)",
                        ),
                        tr(
                            "starling.launcher.chooser.ui_scale.extra_large_desc",
                            "Maximum touch comfort on high-DPI phones",
                        ),
                    ),
                ]
                .into_iter()
                .map(|(pct, title, desc)| {
                    (
                        title,
                        desc,
                        Action::ChooseUiScale(pct),
                        c.ui_scale_percent == pct,
                    )
                })
                .collect(),
            ),
            Kind::ControlProfile => {
                let game_home = c.game_home(&self.home);
                let touch = crate::ha_launcher::client::touch::Settings::load_from(
                    &game_home.join("horizon-touch.json"),
                );
                let style = touch.control_style;
                let presets =
                    crate::ha_launcher::client::touch::Settings::list_presets(&game_home, style);
                let choices = presets
                    .into_iter()
                    .enumerate()
                    .map(|(idx, meta)| {
                        let active = touch.preset_id.eq_ignore_ascii_case(&meta.id);
                        let mut title = meta.name.clone();
                        if meta.is_default {
                            title = format!(
                                "{}  {}",
                                title,
                                tr(
                                    "starling.launcher.chooser.control.protected_default",
                                    "[Protected Default]"
                                )
                            );
                        }
                        let sub = format!(
                            "{}  •  controls/{}/{}.json",
                            meta.description,
                            style.storage_subdir(),
                            meta.id
                        );
                        (title, sub, Action::ChooseControlProfile(idx as u32), active)
                    })
                    .collect();
                (
                    match style {
                        crate::ha_launcher::client::touch::ControlStyle::Mcpe => tr(
                            "starling.launcher.chooser.control.mcpe_title",
                            "MCPE Control Presets",
                        ),
                        crate::ha_launcher::client::touch::ControlStyle::GoyControl => tr(
                            "starling.launcher.chooser.control.goy_title",
                            "GoyControl Control Presets",
                        ),
                    },
                    match style {
                        crate::ha_launcher::client::touch::ControlStyle::Mcpe => tr(
                            "starling.launcher.chooser.control.mcpe_help",
                            "Independent MCPE presets stored in controls/mcpe/. Default is protected.",
                        ),
                        crate::ha_launcher::client::touch::ControlStyle::GoyControl => tr(
                            "starling.launcher.chooser.control.goy_help",
                            "Independent GoyControl presets stored in controls/goycontrol/. Default is protected.",
                        ),
                    },
                    choices,
                )
            }
            Kind::Language => {
                let current = language_code();
                let mut choices: Vec<_> = LANGUAGES
                    .iter()
                    .map(|(code, name)| {
                        (
                            (*name).to_owned(),
                            (*code).to_owned(),
                            Action::ChooseLanguage(*code),
                            current == *code,
                        )
                    })
                    .collect();
                if !LANGUAGES.iter().any(|(code, _)| *code == current) {
                    // A language the game offered that is not compiled in here:
                    // shown first as the current one. Its code is a runtime
                    // string, not a &'static str ChooseLanguage can carry, so
                    // tapping it only dismisses the chooser.
                    choices.insert(
                        0,
                        (
                            current.clone(),
                            tr(
                                "starling.launcher.chooser.language.current",
                                "Current language",
                            ),
                            Action::Dismiss,
                            true,
                        ),
                    );
                }
                (
                    tr("starling.launcher.chooser.language.title", "Language"),
                    tr(
                        "starling.launcher.chooser.language.help",
                        "Applies to the launcher and the game.",
                    ),
                    choices,
                )
            }
        };
        self.chooser = Some(Chooser {
            title,
            help,
            choices,
            deletes,
            device,
            scroll: 0.0,
        });
    }
}
impl Chooser {
    pub(super) fn confirm_delete(name: String) -> Self {
        Self {
            title: tr(
                "starling.launcher.chooser.remove_addon.title",
                "Remove add-on?",
            ),
            help: tr(
                "starling.launcher.chooser.remove_addon.help",
                "Deletes only the selected file from this profile. This cannot be undone.",
            ),
            device: Some(name),
            choices: vec![
                (
                    tr("starling.launcher.common.remove", "Remove"),
                    String::new(),
                    Action::ConfirmDeleteLocal,
                    false,
                ),
                (
                    tr("starling.launcher.common.cancel", "Cancel"),
                    String::new(),
                    Action::Dismiss,
                    true,
                ),
            ],
            deletes: Vec::new(),
            scroll: 0.0,
        }
    }
    /// Starling: deleting profile `id` (its folder: worlds, mods, packs, settings) asks first;
    /// Cancel goes back to the profiles.
    pub(super) fn confirm_delete_profile(id: u32) -> Self {
        Self {
            title: tr(
                "starling.launcher.chooser.delete_profile.title",
                "Delete profile?",
            ),
            help: tr(
                "starling.launcher.chooser.delete_profile.help",
                "Deletes its worlds, mods, packs and settings. This cannot be undone.",
            ),
            device: Some(trf(
                "starling.launcher.chooser.profile.name",
                "Profile %s",
                &[&(id + 1)],
            )),
            choices: vec![
                (
                    tr("starling.launcher.common.delete", "Delete"),
                    trf(
                        "starling.launcher.chooser.delete_profile.delete_named",
                        "Delete Profile %s for good",
                        &[&(id + 1)],
                    ),
                    Action::ConfirmDeleteProfile(id),
                    false,
                ),
                (
                    tr("starling.launcher.common.cancel", "Cancel"),
                    tr(
                        "starling.launcher.chooser.delete_profile.back",
                        "Back to the profiles",
                    ),
                    Action::Profile,
                    true,
                ),
            ],
            deletes: Vec::new(),
            scroll: 0.0,
        }
    }
    pub(super) fn navigation(&self, width: f32) -> Vec<([f32; 4], Action)> {
        self.choices
            .iter()
            .enumerate()
            .map(|(i, (_, _, action, _))| {
                (
                    [
                        32.0,
                        137.0 + i as f32 * 84.0 - self.scroll,
                        width - 64.0,
                        76.0,
                    ],
                    *action,
                )
            })
            .collect()
    }
    pub(super) fn viewport(&self, height: f32) -> [f32; 3] {
        [
            137.0,
            height - 100.0,
            (self.choices.len() as f32 * 84.0 - (height - 237.0)).max(0.0),
        ]
    }
    pub fn draw(&mut self, ui: &mut Ui, targets: &mut Vec<([f32; 4], Action)>, modal_anim: f32) {
        let (w, h) = (ui.w, ui.h);
        let theme = crate::ha_launcher::client::ui_theme::active_theme();
        let slide = (1.0 - modal_anim.clamp(0.0, 1.0)) * 16.0;
        targets.clear();
        ui.draw_theme_background(0.0, 0.0, w, h, &theme);
        ui.text(
            Face::SemiBold,
            24.0,
            32.0,
            32.0 + slide,
            theme.text_primary,
            &self.title,
        );
        ui.text(
            Face::Regular,
            14.0,
            32.0,
            74.0 + slide,
            theme.text_muted,
            &self.help,
        );
        if let Some(device) = &self.device {
            ui.hint_line(32.0, 100.0 + slide, w - 64.0, device, theme.accent);
        }
        let top = 132.0 + slide;
        let bottom = h - 94.0;
        self.scroll = self.scroll.clamp(
            0.0,
            (self.choices.len() as f32 * 84.0 - (bottom - top)).max(0.0),
        );
        ui.set_clip(Some([0.0, top, w, (bottom - top).max(1.0)]));
        for (i, (label, detail, action, selected)) in self.choices.iter().enumerate() {
            let y = top + i as f32 * 84.0 - self.scroll;
            if y + 76.0 < top || y > bottom {
                continue;
            }
            ui.rounded(
                32.0,
                y,
                w - 64.0,
                74.0,
                10.0,
                if *selected {
                    theme.surface_selected
                } else {
                    theme.surface
                },
            );
            ui.stroke_rounded(
                32.0,
                y,
                w - 64.0,
                74.0,
                10.0,
                if *selected { 1.6 } else { 1.0 },
                if *selected {
                    theme.accent
                } else {
                    theme.border
                },
            );
            ui.stroke_rounded(
                48.0,
                y + 26.0,
                22.0,
                22.0,
                11.0,
                1.8,
                if *selected {
                    theme.accent
                } else {
                    theme.text_muted
                },
            );
            if *selected {
                ui.rounded(53.0, y + 31.0, 12.0, 12.0, 6.0, theme.accent);
            }
            ui.text(
                Face::SemiBold,
                17.0,
                84.0,
                y + 11.0,
                theme.text_primary,
                label,
            );
            ui.text(
                Face::Regular,
                13.0,
                84.0,
                y + 40.0,
                theme.text_muted,
                detail,
            );
            if let Some(c) = ui.clip_rect([32.0, y, w - 64.0, 74.0]) {
                targets.push((c, *action));
            }
            // After the card's own target: the last one under a finger wins.
            if let Some(delete) = self.deletes.get(i).copied().flatten() {
                let r = [w - 48.0 - 96.0, y + 17.0, 96.0, 40.0];
                ui.rounded(r[0], r[1], r[2], r[3], 10.0, with_alpha(theme.danger, 0.16));
                ui.border(r[0], r[1], r[2], r[3], 10.0, theme.danger);
                ui.centered_fit(
                    Face::Medium,
                    14.0,
                    r,
                    theme.danger,
                    &tr("starling.launcher.common.delete", "Delete"),
                );
                if let Some(c) = ui.clip_rect(r) {
                    targets.push((c, delete));
                }
            }
        }
        ui.set_clip(None);
        button_rounded(
            ui,
            targets,
            [32.0, h - 74.0, 160.0, 44.0],
            &tr("starling.launcher.common.cancel", "Cancel"),
            Action::Dismiss,
            false,
            10.0,
        );
    }
}
