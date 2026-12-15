//! Threshold-triggered GPUI window rendering active background operations.
//!
//! 1. Responsibility: Renders progress bars, elapsed timers, and Cancel buttons for slow operations.
//! 2. Why it exists: Keeps long-running work transparent and cancellable without cluttering chat.
//! 3. Architectural boundaries: Dedicated secondary GPUI window view.
//! 4. Dependencies: `gpui`, `tokio::sync`, `companion-{core,progress}`, `crate::{bridge,theme,typography}`.
//! 5. Relationships: Opened and auto-closed by `crates/app/src/gui.rs` via `ProgressSnapshot`.

use std::collections::HashSet;

use companion_core::{FontRole, OperationId, TypographyConfig};
use companion_progress::{OperationProgress, ProgressSnapshot};
use gpui::{Context, SharedString, Window, div, prelude::*, relative};
use tokio::sync::{mpsc, watch};

use crate::bridge::UiCommand;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// GPUI view for the dedicated background progress window.
pub struct ProgressWindowView {
    theme: ThemeColors,
    fonts: FontManager,
    cmd_tx: mpsc::Sender<UiCommand>,
    progress_rx: watch::Receiver<ProgressSnapshot>,
    cancelling: HashSet<OperationId>,
}

impl ProgressWindowView {
    /// Creates a new progress window view observing `progress_rx` with zero disk I/O.
    pub fn new(
        typography: TypographyConfig,
        cmd_tx: mpsc::Sender<UiCommand>,
        progress_rx: watch::Receiver<ProgressSnapshot>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut fonts = FontManager::from_config(typography);
        fonts.refresh_resolved_from_system(cx);

        let mut rx = progress_rx.clone();
        cx.spawn(async move |this, cx| {
            while rx.changed().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            theme: ThemeColors::default(),
            fonts,
            cmd_tx,
            progress_rx,
            cancelling: HashSet::new(),
        }
    }
}

impl Render for ProgressWindowView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.progress_rx.borrow().clone();
        self.cancelling
            .retain(|id| snap.active.iter().any(|op| op.id == *id));
        let theme = self.theme;

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(theme.bg_canvas)
            .text_color(theme.text_primary)
            .child(
                apply_font_role(div(), &self.fonts, FontRole::Headings)
                    .child(format!("Active Operations ({})", snap.active.len())),
            )
            .child(
                div()
                    .id("progress-ops-scroll")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .overflow_y_scroll()
                    .children(snap.active.into_iter().map(|op| {
                        let op_id = op.id;
                        let elapsed_secs = op.elapsed_ms as f64 / 1000.0;
                        let (pct, detail) = match op.state {
                            OperationProgress::Determinate { completed, total } => {
                                let ratio = if total == 0 {
                                    0.0
                                } else {
                                    (completed as f32 / total as f32).clamp(0.0, 1.0)
                                };
                                (ratio, format!("{completed}/{total}"))
                            }
                            OperationProgress::Indeterminate(msg) => {
                                (0.35, msg.unwrap_or_else(|| "Working...".to_owned()))
                            }
                        };

                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border_strong)
                            .bg(theme.bg_card)
                            .shadow(theme.card_shadow())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        apply_font_role(div(), &self.fonts, FontRole::GeneralUi)
                                            .child(op.label),
                                    )
                                    .child(
                                        apply_font_role(div(), &self.fonts, FontRole::Monospace)
                                            .text_color(theme.text_muted)
                                            .child(format!("{elapsed_secs:.1}s · {detail}")),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h_2()
                                    .rounded_full()
                                    .bg(theme.border)
                                    .overflow_hidden()
                                    .child(div().h_full().w(relative(pct)).bg(theme.accent)),
                            )
                            .children(op.cancellable.then(|| {
                                let is_cancelling = self.cancelling.contains(&op_id);
                                div()
                                    .id(SharedString::from(format!("cancel-op-{op_id}")))
                                    .mt_1()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(if is_cancelling {
                                        theme.warning
                                    } else {
                                        theme.danger
                                    })
                                    .cursor_pointer()
                                    .text_color(theme.text_on_accent)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.cancelling.insert(op_id) {
                                            if let Err(err) = this.cmd_tx.try_send(
                                                UiCommand::CancelOperation {
                                                    operation_id: op_id,
                                                },
                                            ) {
                                                tracing::warn!(%err, %op_id, "Failed to send CancelOperation");
                                            }
                                            cx.notify();
                                        }
                                    }))
                                    .child(if is_cancelling {
                                        "Cancelling..."
                                    } else {
                                        "Cancel"
                                    })
                            }))
                    })),
            )
    }
}
