//! Non-blocking transient toast overlay strictly for Urgent and Critical Signals.
//!
//! 1. Responsibility: Renders high-priority alert banners cleanly without obscuring chat input.
//! 2. Why it exists: Ensures pressing operational or deadline signals remain visible unless suppressed.
//! 3. Architectural boundaries: Stateless GPUI helper; triggers Open Drawer or Dismiss callbacks.
//! 4. Dependencies: `gpui`, `companion-core`, `crate::{signals,theme,typography}`.
//! 5. Relationships: Rendered inside `crates/ui/src/chat/stage.rs`.

use companion_core::{FontRole, Signal, SignalId};
use gpui::{Context, Div, div, prelude::*};

use crate::signals::severity_color;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Renders a transient non-blocking Urgent/Critical toast strip above the chat workspace.
pub fn render_signal_toast<V: 'static>(
    signal: &Signal,
    toast_timeout_secs: u64,
    fonts: &FontManager,
    theme: &ThemeColors,
    cx: &mut Context<V>,
    on_open_drawer: impl Fn(&mut V) + 'static,
    on_dismiss_toast: impl Fn(&mut V, SignalId) + 'static,
) -> Div {
    let col = severity_color(signal.severity, theme);
    let bid = signal.id;
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px_4()
        .py_2()
        .border_b_1()
        .border_color(col)
        .bg(theme.bg_panel)
        .shadow(theme.card_shadow())
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    apply_font_role(div(), fonts, FontRole::GeneralUi)
                        .text_color(col)
                        .child(format!("[{}] {}", signal.severity.label(), signal.title)),
                )
                .child(
                    apply_font_role(div(), fonts, FontRole::ChatBody)
                        .text_color(theme.text_primary)
                        .child(signal.summary.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    apply_font_role(div(), fonts, FontRole::Monospace)
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.bg_card)
                        .text_color(theme.text_muted)
                        .child(format!("{}s", toast_timeout_secs.clamp(1, 60))),
                )
                .child(
                    div()
                        .id("signal-toast-open")
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(theme.accent)
                        .text_color(theme.text_on_accent)
                        .hover(|s| s.bg(theme.accent_secondary))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_open_drawer(this);
                            cx.notify();
                        }))
                        .child(
                            apply_font_role(div(), fonts, FontRole::GeneralUi).child("Open Drawer"),
                        ),
                )
                .child(
                    div()
                        .id("signal-toast-dismiss")
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .bg(theme.bg_card)
                        .text_color(theme.text_primary)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            on_dismiss_toast(this, bid);
                            cx.notify();
                        }))
                        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child("Hide")),
                ),
        )
}
