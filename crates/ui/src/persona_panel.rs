//! Persona management drawer and live Emotion & Memory State Inspector.
//!
//! 1. Responsibility: Renders persona switcher, CRUD inputs/2-step delete, voice editor, and PAD inspector.
//! 2. Why it exists: Gives users atomic persona management and transparent affective/memory state.
//! 3. Architectural boundaries: Stateless GPUI panel builder emitting `UiCommand`s.
//! 4. Dependencies: `gpui`, `companion-{core,emotion}`, `crate::{primitives,text_input,theme,typography}`.
//! 5. Relationships: Rendered in `crates/ui/src/layout/inspector.rs`.

use companion_core::{FontRole, PersonaId, PersonaRecord};
use companion_emotion::EmotionInspectorState;
use gpui::{Context, Div, KeyDownEvent, SharedString, Window, div, prelude::*, relative};

use crate::primitives::{ButtonTone, ui_button};
use crate::text_input::UiTextInput;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Identifies which interactive input inside the Persona panel received focus or key input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonaInputField {
    /// Persona display name field.
    Name,
    /// Persona system prompt field.
    Prompt,
    /// Voice provider label field.
    VoiceProvider,
    /// Voice identifier field.
    VoiceId,
}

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
    /// Pending two-step delete confirmation target, if any.
    pub pending_delete: Option<PersonaId>,
    /// Name text input.
    pub name_input: &'a UiTextInput,
    /// System prompt text input.
    pub prompt_input: &'a UiTextInput,
    /// Voice provider text input.
    pub voice_provider_input: &'a UiTextInput,
    /// Voice ID text input.
    pub voice_id_input: &'a UiTextInput,
    /// Current window for focus highlight.
    pub window: &'a Window,
    /// Active typography manager.
    pub fonts: &'a FontManager,
    /// Active theme palette.
    pub theme: &'a ThemeColors,
}

/// Actions dispatched by [`render_persona_panel`].
pub struct PersonaPanelCallbacks<
    FSwitch,
    FCreate,
    FSave,
    FUpdate,
    FSpeak,
    FReqDel,
    FConfDel,
    FCancelDel,
    FFocus,
    FKey,
> {
    /// Switch active persona.
    pub on_switch: FSwitch,
    /// Create a new persona from draft inputs.
    pub on_create: FCreate,
    /// Save edited name/prompt/voice onto the active persona.
    pub on_save_active: FSave,
    /// Quick-toggle voice preset on active persona.
    pub on_update_voice: FUpdate,
    /// Synthesize and speak a short sample line using the active persona's voice.
    pub on_speak_sample: FSpeak,
    /// Arm two-step delete confirmation for `PersonaId`.
    pub on_request_delete: FReqDel,
    /// Confirm safeguarded deletion of `PersonaId`.
    pub on_confirm_delete: FConfDel,
    /// Cancel pending deletion confirmation.
    pub on_cancel_delete: FCancelDel,
    /// Focus a persona text input.
    pub on_focus_input: FFocus,
    /// Key-down handler for a persona text input.
    pub on_key_input: FKey,
}

/// Renders the Persona Management + Voice Metadata + Emotion & Memory Inspector panel.
#[allow(clippy::too_many_arguments)]
pub fn render_persona_panel<V: 'static>(
    props: PersonaPanelProps<'_>,
    callbacks: PersonaPanelCallbacks<
        impl Fn(&mut V, PersonaId) + Clone + 'static,
        impl Fn(&mut V) + 'static,
        impl Fn(&mut V) + 'static,
        impl Fn(&mut V, PersonaRecord) + Clone + 'static,
        impl Fn(&mut V, String) + 'static,
        impl Fn(&mut V, PersonaId) + Clone + 'static,
        impl Fn(&mut V, PersonaId) + Clone + 'static,
        impl Fn(&mut V) + Clone + 'static,
        impl Fn(&mut V, PersonaInputField, &mut Window) + Clone + 'static,
        impl Fn(&mut V, PersonaInputField, &KeyDownEvent, &mut Window, &mut Context<V>)
        + Clone
        + 'static,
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
        let on_req = callbacks.on_request_delete.clone();
        let on_conf = callbacks.on_confirm_delete.clone();
        let on_canc = callbacks.on_cancel_delete.clone();
        let mut chip = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .px_2p5()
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_sw(this, pid);
                        cx.notify();
                    }))
                    .child(
                        apply_font_role(div(), fonts, FontRole::GeneralUi)
                            .text_color(theme.text_primary)
                            .child(p.name.clone()),
                    ),
            );
        if can_delete {
            if props.pending_delete == Some(pid) {
                chip = chip
                    .child(
                        ui_button(
                            SharedString::from(format!("confirm-del-persona-{pid}")),
                            "Confirm?",
                            ButtonTone::Danger,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_conf(this, pid);
                            cx.notify();
                        })),
                    )
                    .child(
                        ui_button(
                            SharedString::from(format!("cancel-del-persona-{pid}")),
                            "Cancel",
                            ButtonTone::Ghost,
                            theme,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_canc(this);
                            cx.notify();
                        })),
                    );
            } else {
                chip = chip.child(
                    div()
                        .id(SharedString::from(format!("del-persona-{pid}")))
                        .px_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .text_color(theme.danger)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_req(this, pid);
                            cx.notify();
                        }))
                        .child("×"),
                );
            }
        }
        roster = roster.child(chip);
    }

    let on_create = callbacks.on_create;
    let on_save = callbacks.on_save_active;
    let render_field = |input: &UiTextInput, field: PersonaInputField, cx: &mut Context<V>| {
        let on_focus = callbacks.on_focus_input.clone();
        let on_key = callbacks.on_key_input.clone();
        input.render(
            props.window,
            fonts,
            theme,
            cx,
            move |this, w| on_focus(this, field, w),
            move |this, ev, w, cx| on_key(this, field, ev, w, cx),
        )
    };

    let editor_box = div()
        .flex()
        .flex_col()
        .gap_1p5()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.bg_card)
        .child(render_field(props.name_input, PersonaInputField::Name, cx))
        .child(render_field(
            props.prompt_input,
            PersonaInputField::Prompt,
            cx,
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .child(div().flex_1().min_w_0().child(render_field(
                    props.voice_provider_input,
                    PersonaInputField::VoiceProvider,
                    cx,
                )))
                .child(div().flex_1().min_w_0().child(render_field(
                    props.voice_id_input,
                    PersonaInputField::VoiceId,
                    cx,
                ))),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .child(
                    ui_button(
                        "create-persona-btn",
                        "+ New Persona",
                        ButtonTone::Primary,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_create(this);
                        cx.notify();
                    })),
                )
                .children(props.active_persona.map(|_| {
                    ui_button(
                        "save-persona-btn",
                        "Save Active",
                        ButtonTone::Secondary,
                        theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        on_save(this);
                        cx.notify();
                    }))
                })),
        );

    let mut panel = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.bg_panel)
        .child(
            apply_font_role(div(), fonts, FontRole::Headings)
                .min_w_0()
                .text_color(theme.text_primary)
                .child("Personas & Affective State"),
        )
        .child(roster)
        .child(editor_box);

    if let Some(active) = props.active_persona {
        panel = panel.child(render_active_persona_card(
            active,
            props.fact_count,
            fonts,
            theme,
            callbacks.on_update_voice,
            callbacks.on_speak_sample,
            cx,
        ));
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
                        .min_w_0()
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
                        .min_w_0()
                        .text_color(theme.text_muted)
                        .child(em.prompt_prose.clone()),
                ),
        );
    }

    panel
}

fn render_active_persona_card<V: 'static>(
    active: &PersonaRecord,
    fact_count: usize,
    fonts: &FontManager,
    theme: &ThemeColors,
    on_update_voice: impl Fn(&mut V, PersonaRecord) + Clone + 'static,
    on_speak_sample: impl Fn(&mut V, String) + 'static,
    cx: &mut Context<V>,
) -> Div {
    let mut updated_voice = active.clone();
    updated_voice.voice_config.provider_label =
        match updated_voice.voice_config.provider_label.as_str() {
            "none" => "system".to_owned(),
            "system" => "kokoro".to_owned(),
            _ => "none".to_owned(),
        };
    if updated_voice.voice_config.voice_id.is_empty() {
        updated_voice.voice_config.voice_id = "af_sky".to_owned();
    }
    let portrait = active
        .portrait_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "default".to_owned());
    let voice_id = if active.voice_config.voice_id.is_empty() {
        "unset"
    } else {
        &active.voice_config.voice_id
    };
    let sample_text = format!("Hello, I am {}.", active.name);
    let voice_summary = format!(
        "Voice: provider={} id={} rate={:.2}x",
        active.voice_config.provider_label, voice_id, active.voice_config.speaking_rate
    );
    let mut voice_controls = div().flex().flex_wrap().items_center().gap_1();
    for (id, label, next_persona) in [
        (
            "voice-rate-dec-btn",
            "-0.1x",
            stepped_persona_rate(active, -0.1),
        ),
        (
            "voice-rate-inc-btn",
            "+0.1x",
            stepped_persona_rate(active, 0.1),
        ),
        (
            "toggle-voice-meta-btn",
            "Toggle Voice Preset",
            updated_voice,
        ),
    ] {
        let on_upd = on_update_voice.clone();
        voice_controls =
            voice_controls.child(ui_button(id, label, ButtonTone::Ghost, theme).on_click(
                cx.listener(move |this, _, _, cx| {
                    on_upd(this, next_persona.clone());
                    cx.notify();
                }),
            ));
    }
    voice_controls = voice_controls.child(
        ui_button("test-voice-btn", "Test Voice", ButtonTone::Secondary, theme).on_click(
            cx.listener(move |this, _, _, cx| {
                on_speak_sample(this, sample_text.clone());
                cx.notify();
            }),
        ),
    );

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
                .min_w_0()
                .text_color(theme.text_muted)
                .child(format!(
                    "Persona v{} · Portrait: {portrait} · Facts: {fact_count}",
                    active.schema_version
                )),
        )
        .child(
            apply_font_role(div(), fonts, FontRole::GeneralUi)
                .min_w_0()
                .text_color(theme.text_primary)
                .child(format!("System Prompt: {}", active.system_prompt)),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_1p5()
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .min_w_0()
                        .text_color(theme.text_muted)
                        .child(voice_summary),
                )
                .child(voice_controls),
        )
}

fn stepped_persona_rate(active: &PersonaRecord, delta: f32) -> PersonaRecord {
    let mut next = active.clone();
    next.voice_config.speaking_rate =
        (((active.voice_config.speaking_rate + delta) * 10.0).round() / 10.0).clamp(0.5, 2.0);
    next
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
                .flex_shrink_0()
                .text_color(theme.text_muted)
                .child(format!("{label}: {value:+.2}")),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_2()
                .rounded_full()
                .bg(theme.border)
                .overflow_hidden()
                .child(div().h_full().w(relative(normalized)).bg(theme.accent)),
        )
}
