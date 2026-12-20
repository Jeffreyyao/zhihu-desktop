#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod auth;
mod data;
mod feed;
mod icons;
mod login_webview;
mod media;
mod theme;
mod ui;
mod window_state;

use gpui::{
    App, Application, KeyBinding, Menu, MenuItem, TitlebarOptions, WindowDecorations, WindowKind,
    WindowOptions, prelude::*,
};
#[cfg(target_os = "macos")]
use gpui::{point, px};

use crate::ui::{
    CloseWindow, DismissModal, OpenLogin, QuitApp, ToggleSidebar, ToggleTheme, ZhihuDesktopView,
};
#[cfg(target_os = "macos")]
use crate::ui::TOOLBAR_HEIGHT;
use crate::window_state::{
    min_window_size, resolve_initial_window_bounds, save_window_bounds_preserving_sidebar,
};

#[cfg(target_os = "macos")]
fn build_titlebar_options() -> TitlebarOptions {
    TitlebarOptions {
        title: Some("Zhihu Desktop".into()),
        appears_transparent: true,
        traffic_light_position: Some(point(px(14.0), px((TOOLBAR_HEIGHT - 14.0) / 2.0))),
    }
}

#[cfg(not(target_os = "macos"))]
fn build_titlebar_options() -> TitlebarOptions {
    TitlebarOptions {
        title: Some("Zhihu Desktop".into()),
        appears_transparent: false,
        traffic_light_position: None,
    }
}

fn configure_menus_and_keybindings(cx: &mut App) {
    #[cfg(target_os = "macos")]
    {
        cx.bind_keys([
            KeyBinding::new("cmd-w", CloseWindow, None),
            KeyBinding::new("cmd-q", QuitApp, None),
            KeyBinding::new("cmd-shift-t", ToggleTheme, None),
            KeyBinding::new("cmd-b", ToggleSidebar, None),
            KeyBinding::new("cmd-l", OpenLogin, None),
            KeyBinding::new("escape", DismissModal, None),
        ]);
    }

    #[cfg(not(target_os = "macos"))]
    {
        cx.bind_keys([
            KeyBinding::new("ctrl-w", CloseWindow, None),
            KeyBinding::new("ctrl-q", QuitApp, None),
            KeyBinding::new("ctrl-shift-t", ToggleTheme, None),
            KeyBinding::new("ctrl-b", ToggleSidebar, None),
            KeyBinding::new("ctrl-l", OpenLogin, None),
            KeyBinding::new("escape", DismissModal, None),
        ]);
    }

    cx.on_action(|_: &QuitApp, cx| {
        cx.quit();
    });

    cx.set_menus(vec![
        Menu {
            name: "Zhihu Desktop".into(),
            items: vec![
                MenuItem::action("Sign in with QR Code...", OpenLogin),
                MenuItem::action("Cycle Theme", ToggleTheme),
                MenuItem::separator(),
                MenuItem::action("Quit Zhihu Desktop", QuitApp),
            ],
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Toggle Sidebar", ToggleSidebar),
                MenuItem::separator(),
                MenuItem::action("Close Window", CloseWindow),
            ],
        },
    ]);
}

fn main() {
    if let Some(result_path) = login_webview::parse_login_webview_arg() {
        if let Err(err) = login_webview::run_login_webview(result_path) {
            eprintln!("zhihu-desktop login webview error: {err}");
            std::process::exit(1);
        }
        return;
    }

    if let Some(media_config_path) = media::parse_media_player_arg() {
        if let Err(err) = media::run_media_player(media_config_path) {
            eprintln!("zhihu-desktop media player error: {err}");
            std::process::exit(1);
        }
        return;
    }

    Application::new()
        .with_assets(icons::IconAssets)
        .run(|cx: &mut App| {
        configure_menus_and_keybindings(cx);

        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let initial_bounds = resolve_initial_window_bounds(cx);

        let window_options = WindowOptions {
            window_bounds: Some(initial_bounds),
            titlebar: Some(build_titlebar_options()),
            focus: true,
            show: true,
            kind: WindowKind::Normal,
            is_movable: true,
            is_resizable: true,
            is_minimizable: true,
            app_id: Some("zhihu-desktop".to_string()),
            window_min_size: Some(min_window_size()),
            window_decorations: Some(WindowDecorations::Server),
            ..Default::default()
        };

        let window_handle = cx.open_window(window_options, |window, cx| {
            // Persist geometry right before the window closes via native window buttons.
            window.on_window_should_close(cx, |window, _cx| {
                save_window_bounds_preserving_sidebar(window.window_bounds());
                true
            });

            cx.new(|cx| ZhihuDesktopView::new(window, cx))
        });

        if let Ok(handle) = window_handle {
            cx.on_app_quit(move |cx| {
                let _ = handle.update(cx, |_, window, _| {
                    save_window_bounds_preserving_sidebar(window.window_bounds());
                });
                async {}
            })
            .detach();
        }

        cx.activate(true);
    });
}
