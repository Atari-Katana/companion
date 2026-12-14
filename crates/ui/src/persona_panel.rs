//! Persona management drawer and live Emotion & Memory State Inspector.
//!
//! 1. Responsibility: Renders persona switcher, CRUD controls, voice metadata editor, and PAD inspector.
//! 2. Why it exists: Gives users atomic persona management and transparent affective/memory state.
//! 3. Architectural boundaries: Stateless GPUI panel builder emitting `UiCommand`s.
//! 4. Dependencies: `gpui`, `dreadnought-{core,emotion}`, `crate::{bridge,theme,typography}`.
//! 5. Relationships: Toggled from `ChatWorkspaceView` header in `crates/ui/src/chat/view.rs`.

use dreadnought_core::{FontRole, PersonaId, PersonaRecord};
use dreadnought_emotion::EmotionInspectorState;
use gpui::{Context, Div, SharedString, div, prelude::*, relative};

use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Read-only view model for [`render_persona_panel`].
pub struct PersonaPanelProps<'a> {
    /// All available personas.
    pub personas: &'a [PersonaRecord],
    /// Currently active persona record.
    pub active_persona: Option<&'a PersonaRecord>,
    /// Live affective inspector state for the active persona.
    pub emotion: Option<&'a EmotionInspectorState>,
    /// Count of Engram facts stored in the active persona's scope.
    pub fact_count: usize,
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Actions dispatched by [`render_persona_panel`].
pub struct PersonaPanelCallbacks<FSwitch, FCreate, FUpdate, FDelete> {
    /// Switch active persona.
    pub on_switch: FSwitch,
    /// Create a new persona preset.
    pub on_create: FCreate,
    /// Cycle/update active persona voice metadata or system prompt.
    pub on_update_voice: FUpdate,
    /// Safeguarded persona deletion.
    pub on_delete: FDelete,
}

/// Renders the Persona Management + Voice Metadata + Emotion & Memory Inspector panel.
pub fn render_persona_panel<V: 'static>(
    props: PersonaPanelProps<'_>,
    callbacks: PersonaPanelCallbacks<
        impl Fn(&mut V, PersonaId) + Clone + 'static,
        impl Fn(&mut V) + 'static,
        impl Fn(&mut V, PersonaRecord) + Clone + 'static,
        impl Fn(&mut V, PersonaId) + Clone + 'static,
    >,
    cx: &mut Context<V>,
) -> Div {
    let fonts = props.fonts;
    let theme = props.theme;
    let active_id = props.active_persona.map(|p| p.id);
    let can_delete = props.personas.len() > 1;

    let mut roster = div().flex().flex_wrap().gap_2();
    for p in props.personas {
        let pid = p.id;
        let is_active = active_id == Some(pid);
        let on_sw = callbacks.on_switch.clone();
        let on_del = callbacks.on_delete.clone();
        let mut chip = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(if is_active {
                theme.accent
            } else {
                theme.border
            })
            .bg(if is_active {
                theme.bg_user
            } else {
                theme.bg_card
            })
            .child(
                div()
                    .id(SharedString::from(format!("switch-persona-{pid}")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, _| on_sw(this, pid)))
                    .child(
                        apply_font_role(div(), fonts, FontRole::GeneralUi)
                            .text_color(theme.text_primary)
                            .child(p.name.clone()),
                    ),
            );
        if can_delete {
            chip = chip.child(
                div()
                    .id(SharedString::from(format!("del-persona-{pid}")))
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_color(theme.danger)
                    .on_click(cx.listener(move |this, _, _, _| on_del(this, pid)))
                    .child("×"),
            );
        }
        roster = roster.child(chip);
    }

    let create_btn = div()
        .id("create-persona-btn")
        .px_3()
        .py_1()
        .rounded_md()
        .bg(theme.accent)
        .cursor_pointer()
        .text_color(theme.bg_code)
        .on_click(cx.listener(move |this, _, _, _| (callbacks.on_create)(this)))
        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child("+ New Persona"));

    let mut panel = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.bg_panel)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    apply_font_role(div(), fonts, FontRole::Headings)
                        .text_color(theme.text_primary)
                        .child("Personas & Affective State Inspector"),
                )
                .child(create_btn),
        )
        .child(roster);

    if let Some(active) = props.active_persona {
        let mut updated_voice = active.clone();
        updated_voice.voice_config.provider_label =
            if updated_voice.voice_config.provider_label == "none" {
                "kokoro".to_owned()
            } else {
                "none".to_owned()
            };
        if updated_voice.voice_config.voice_id.is_empty() {
            updated_voice.voice_config.voice_id = "af_sky".to_owned();
        }
        let on_upd = callbacks.on_update_voice.clone();
        let portrait = active
            .portrait_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "default".to_owned());

        panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_card)
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_color(theme.text_muted)
                        .child(format!(
                            "Persona v{} · Portrait: {} · Engram Scoped Facts: {}",
                            active.schema_version, portrait, props.fact_count
                        )),
                )
                .child(
                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                        .text_color(theme.text_primary)
                        .child(format!("System Prompt: {}", active.system_prompt)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            apply_font_role(div(), fonts, FontRole::Monospace)
                                .text_color(theme.text_muted)
                                .child(format!(
                                    "Voice Metadata (v{}): provider={} voice_id={} rate={:.2}x",
                                    active.voice_config.schema_version,
                                    active.voice_config.provider_label,
                                    if active.voice_config.voice_id.is_empty() {
                                        "unset"
                                    } else {
                                        &active.voice_config.voice_id
                                    },
                                    active.voice_config.speaking_rate
                                )),
                        )
                        .child(
                            div()
                                .id("toggle-voice-meta-btn")
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme.bg_panel)
                                .border_1()
                                .border_color(theme.border)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, _| {
                                    on_upd(this, updated_voice.clone());
                                }))
                                .child(
                                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                                        .child("Toggle Voice Preset"),
                                ),
                        ),
                ),
        );
    }

    if let Some(em) = props.emotion {
        panel = panel.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.bg_card)
                .child(
                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                        .text_color(theme.text_primary)
                        .child(format!(
                            "{} Emotion: {} · Basic: {} · Mixed: {} · Longing: {:.2}",
                            em.emoji,
                            em.dominant_label(),
                            em.basic_label,
                            em.is_mixed,
                            em.longing_intensity
                        )),
                )
                .child(render_pad_bar("Pleasure", em.pad[0], fonts, theme))
                .child(render_pad_bar("Arousal", em.pad[1], fonts, theme))
                .child(render_pad_bar("Dominance", em.pad[2], fonts, theme))
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .text_color(theme.text_muted)
                        .child(em.prompt_prose.clone()),
                ),
        );
    }

    panel
}

fn render_pad_bar(label: &str, value: f32, fonts: &FontManager, theme: &ThemeColors) -> Div {
    let normalized = ((value + 1.0) * 0.5).clamp(0.0, 1.0);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            apply_font_role(div(), fonts, FontRole::Monospace)
                .w_24()
                .text_color(theme.text_muted)
                .child(format!("{label}: {value:+.2}")),
        )
        .child(
            div()
                .flex_1()
                .h_2()
                .rounded_full()
                .bg(theme.bg_code)
                .overflow_hidden()
                .child(div().h_full().w(relative(normalized)).bg(theme.accent)),
        )
}
