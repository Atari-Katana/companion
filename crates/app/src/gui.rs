//! GPUI desktop window launcher, GPU backend telemetry logger, and progress window manager.
//!
//! 1. Responsibility: Starts GPUI, opens main and threshold-triggered progress windows, and logs GPU specs.
//! 2. Why it exists: Keeps GPUI lifecycle code separate from Tokio background orchestration.
//! 3. Architectural boundaries: Application UI host (`crates/app`).
//! 4. Dependencies: `gpui`, `companion-ui`, `tracing`, `crate::AppRuntime`.
//! 5. Relationships: Called from `src/main.rs` after `AppRuntime::start`.

use std::cell::RefCell;
use std::rc::Rc;

use companion_ui::{ChatWorkspaceView, ProgressWindowView, UiBridge};
use gpui::{
    AnyWindowHandle, App, Application, Bounds, Focusable, TitlebarOptions, WindowBounds,
    WindowOptions, prelude::*, px, size,
};

use crate::AppRuntime;

fn detect_platform_label() -> String {
    let os = std::env::consts::OS;
    let display = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        "wayland"
    } else if std::env::var_os("DISPLAY").is_some() {
        "x11"
    } else {
        "headless"
    };
    format!("{os}/{display}")
}

/// Launches the GPUI desktop event loop and shuts down `runtime` when the app exits.
pub fn run_desktop(runtime: AppRuntime, bridge: UiBridge) {
    let typography = bridge.typography.clone();
    let cmd_tx = bridge.cmd_tx.clone();
    let progress_rx = bridge.progress_rx.clone();

    Application::new().run(move |cx: &mut App| {
        let platform_label = detect_platform_label();
        tracing::info!(
            platform = %platform_label,
            "Initialized GPUI platform backend"
        );

        let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
        let main_handle = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Companion".into()),
                    ..Default::default()
                }),
                app_id: Some("companion".to_owned()),
                ..Default::default()
            },
            |window, cx| {
                let gpu_specs = window.gpu_specs();
                match &gpu_specs {
                    Some(specs) => tracing::info!(
                        device = %specs.device_name,
                        driver = %specs.driver_name,
                        driver_info = %specs.driver_info,
                        software_emulated = specs.is_software_emulated,
                        "Active GPUI hardware-accelerated rendering backend"
                    ),
                    None => tracing::warn!(
                        "GPUI window.gpu_specs() returned None (headless/software fallback)"
                    ),
                }
                let view =
                    cx.new(|cx| ChatWorkspaceView::new(bridge, gpu_specs, platform_label, cx));
                let fh = view.read(cx).focus_handle(cx);
                window.focus(&fh);
                view
            },
        );
        if let Err(err) = main_handle {
            tracing::error!(error = %err, "Failed to open primary GPUI window");
            return;
        }

        // Threshold-triggered secondary Progress Window
        let progress_win: Rc<RefCell<Option<AnyWindowHandle>>> = Rc::new(RefCell::new(None));
        let progress_win_close = Rc::clone(&progress_win);
        cx.on_window_closed(move |cx| {
            let maybe_handle = *progress_win_close.borrow();
            if let Some(handle) = maybe_handle
                && handle.update(cx, |_, _, _| {}).is_err()
            {
                let mut slot = progress_win_close.borrow_mut();
                if slot.is_some_and(|s| s.window_id() == handle.window_id()) {
                    *slot = None;
                }
            }
        })
        .detach();
        let mut prog_rx = progress_rx.clone();
        cx.spawn(async move |cx| {
            while prog_rx.changed().await.is_ok() {
                let should_show = prog_rx.borrow().should_show_window;
                let res = cx.update(|cx| {
                    let maybe_existing = *progress_win.borrow();
                    if let Some(existing) = maybe_existing
                        && existing.update(cx, |_, _, _| {}).is_err()
                    {
                        let mut slot = progress_win.borrow_mut();
                        if slot.is_some_and(|s| s.window_id() == existing.window_id()) {
                            *slot = None;
                        }
                    }
                    let currently_empty = progress_win.borrow().is_none();
                    if should_show && currently_empty {
                        let p_bounds = Bounds::centered(None, size(px(460.0), px(280.0)), cx);
                        let p_typo = typography.clone();
                        let p_cmd = cmd_tx.clone();
                        let p_rx = progress_rx.clone();
                        if let Ok(handle) = cx.open_window(
                            WindowOptions {
                                window_bounds: Some(WindowBounds::Windowed(p_bounds)),
                                titlebar: Some(TitlebarOptions {
                                    title: Some("Companion — Operations".into()),
                                    ..Default::default()
                                }),
                                app_id: Some("companion".to_owned()),
                                ..Default::default()
                            },
                            |_, cx| cx.new(|cx| ProgressWindowView::new(p_typo, p_cmd, p_rx, cx)),
                        ) {
                            let mut slot = progress_win.borrow_mut();
                            if slot.is_none() {
                                *slot = Some(handle.into());
                            } else {
                                drop(slot);
                                let _ = handle.update(cx, |_, window, _| {
                                    window.remove_window();
                                });
                            }
                        }
                    } else if !should_show {
                        let maybe_handle = progress_win.borrow_mut().take();
                        if let Some(handle) = maybe_handle {
                            let _ = handle.update(cx, |_, window, _| {
                                window.remove_window();
                            });
                        }
                    }
                });
                if res.is_err() {
                    break;
                }
            }
        })
        .detach();

        cx.activate(true);
    });

    runtime.shutdown();
}
