//! App-drawn window decorations for Linux.
use crate::{Desktop, native_tooltips::NativeTooltip, platform, theme::Palette};
use dgl_core::i18n::t;
use dgl_core::model::LinuxWindowDecorations;
use gpui::{prelude::*, *};
use std::cell::Cell;

impl Desktop {
    pub(super) fn window_decorations_setting(&self, cx: &mut Context<Self>) -> AnyElement {
        use LinuxWindowDecorations::{Always, Auto, Never};
        let selected = self.local.preferences.linux_window_decorations;
        let choices = [
            (
                Auto,
                "decorations-auto",
                t("settings.window_decorations_auto"),
            ),
            (
                Always,
                "decorations-always",
                t("settings.window_decorations_always"),
            ),
            (
                Never,
                "decorations-never",
                t("settings.window_decorations_never"),
            ),
        ]
        .into_iter()
        .map(|(mode, id, label)| {
            self.settings_choice(id, label, selected == mode, cx, move |s, window, cx| {
                s.set_window_decorations(mode, window, cx);
            })
            .into_any_element()
        })
        .collect();
        self.settings_stack(
            Some(t("settings.window_decorations").into()),
            Some(t("settings.window_decorations_description").into()),
            choices,
        )
        .into_any_element()
    }

    fn set_window_decorations(
        &mut self,
        mode: LinuxWindowDecorations,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.local.preferences.linux_window_decorations;
        if mode == previous {
            return;
        }
        self.local.preferences.linux_window_decorations = mode;
        if !self.save() {
            self.local.preferences.linux_window_decorations = previous;
            return;
        }
        // GPUI's X11 backend borrows its callbacks during input dispatch. A decoration
        // request invokes an appearance callback, so issue it after input dispatch returns.
        cx.spawn_in(window, async move |view, cx| {
            let _ = view.update_in(cx, |s, window, cx| {
                if s.local.preferences.linux_window_decorations == mode {
                    window.request_decorations(requested_decorations(mode, cx.compositor_name()));
                    window.refresh();
                }
            });
        })
        .detach();
    }
}

pub(super) fn requested_decorations(
    mode: LinuxWindowDecorations,
    compositor: &str,
) -> WindowDecorations {
    match mode {
        LinuxWindowDecorations::Always => WindowDecorations::Client,
        // GPUI 0.2.2 otherwise reports Server on Wayland without xdg-decoration.
        LinuxWindowDecorations::Auto if compositor == "Wayland" => WindowDecorations::Client,
        LinuxWindowDecorations::Auto | LinuxWindowDecorations::Never => WindowDecorations::Server,
    }
}

pub(super) fn frame(
    content: Stateful<Div>,
    title: &str,
    palette: Palette,
    mode: LinuxWindowDecorations,
    decorations: Decorations,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    if window.is_fullscreen() {
        return content.into_any_element();
    }
    let tiling = match (mode, decorations) {
        (LinuxWindowDecorations::Never, _)
        | (LinuxWindowDecorations::Auto, Decorations::Server) => {
            return content.into_any_element();
        }
        (_, Decorations::Client { tiling }) => tiling,
        (LinuxWindowDecorations::Always, Decorations::Server) => Tiling::default(),
    };
    let maximized = window.is_maximized();
    let controls = window.window_controls();
    let bar = titlebar(title, palette, controls, maximized, window, cx);
    let bordered_content = div()
        .size_full()
        .flex()
        .flex_col()
        .border_2()
        .border_color(rgb(palette.accent))
        .child(bar)
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(content),
        );
    // Anchor the resize handles to the window edges, including the border itself.
    let mut frame = div().relative().size_full().child(bordered_content);
    if !maximized {
        frame = resize_edges(frame, tiling);
    }
    frame.into_any_element()
}

fn titlebar(
    title: &str,
    palette: Palette,
    controls: WindowControls,
    maximized: bool,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    // Start the compositor move on motion, so a stationary double click can zoom.
    let press = window.use_state(cx, |_, _| Cell::new(None::<Point<Pixels>>));
    let down = press.clone();
    let release = press.clone();
    let outside = press.clone();
    let drag_area = div()
        .id("window-title")
        .flex_1()
        .min_w_0()
        .h_full()
        .px_2()
        .gap_2()
        .flex()
        .items_center()
        .child(crate::app_info::app_icon().size(px(20.)).flex_shrink_0())
        .child(div().truncate().child(title.to_owned()))
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            if event.click_count == 2 && controls.maximize {
                down.read(cx).set(None);
                window.zoom_window();
            } else {
                down.read(cx).set(Some(event.position));
            }
        })
        .on_mouse_move(move |event, window, cx| {
            let press = press.read(cx);
            if event.dragging()
                && let Some(start) = press.get()
                && (event.position - start).magnitude() >= 3.0
            {
                press.set(None);
                window.start_window_move();
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            release.read(cx).set(None)
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            outside.read(cx).set(None)
        })
        .when(controls.window_menu, |d| {
            d.on_mouse_down(MouseButton::Right, |event, window, _| {
                window.show_window_menu(event.position);
            })
        });

    let button = |id: &'static str, label: &str, glyph: &'static str, action: fn(&mut Window)| {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .relative()
            .w(px(36.))
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .text_size(px(16.))
            .hover(move |s| s.bg(rgb(palette.selection)))
            .child(glyph)
            .native_tooltip(label)
            .on_click(move |_, w, cx| {
                action(w);
                cx.stop_propagation();
            })
    };
    div()
        .debug_selector(|| "linux-titlebar".into())
        .w_full()
        .h(px(36.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .pr_1()
        .font_family(platform::UI_FONT)
        .text_size(px(13.))
        .bg(rgb(palette.panel))
        .text_color(rgb(palette.fg))
        .border_b_1()
        .border_color(rgb(palette.line))
        .child(drag_area)
        .when(controls.minimize, |d| {
            d.child(button(
                "window-minimize",
                t("window.minimize"),
                "−",
                |w| w.minimize_window(),
            ))
        })
        .when(controls.maximize, |d| {
            let (label, glyph) = if maximized {
                (t("window.restore"), "❐")
            } else {
                (t("window.maximize"), "□")
            };
            d.child(button("window-maximize", label, glyph, |w| w.zoom_window()))
        })
        .child(button("window-close", t("common.close"), "×", |w| {
            w.remove_window()
        }))
}

fn resize_edges(mut frame: Div, tiling: Tiling) -> Div {
    use CursorStyle::{
        ResizeLeftRight, ResizeUpDown, ResizeUpLeftDownRight, ResizeUpRightDownLeft,
    };
    use ResizeEdge::*;
    let edge = px(3.);
    let corner = px(7.);
    for (visible, side, cursor, area) in [
        (
            !tiling.top,
            Top,
            ResizeUpDown,
            div().top_0().left_0().right_0().h(edge),
        ),
        (
            !tiling.bottom,
            Bottom,
            ResizeUpDown,
            div().bottom_0().left_0().right_0().h(edge),
        ),
        (
            !tiling.left,
            Left,
            ResizeLeftRight,
            div().left_0().top_0().bottom_0().w(edge),
        ),
        (
            !tiling.right,
            Right,
            ResizeLeftRight,
            div().right_0().top_0().bottom_0().w(edge),
        ),
        (
            !tiling.top && !tiling.left,
            TopLeft,
            ResizeUpLeftDownRight,
            div().top_0().left_0().size(corner),
        ),
        (
            !tiling.top && !tiling.right,
            TopRight,
            ResizeUpRightDownLeft,
            div().top_0().right_0().size(corner),
        ),
        (
            !tiling.bottom && !tiling.left,
            BottomLeft,
            ResizeUpRightDownLeft,
            div().bottom_0().left_0().size(corner),
        ),
        (
            !tiling.bottom && !tiling.right,
            BottomRight,
            ResizeUpLeftDownRight,
            div().bottom_0().right_0().size(corner),
        ),
    ] {
        if visible {
            frame = frame.child(
                area.debug_selector(move || format!("resize-{side:?}"))
                    .absolute()
                    .occlude()
                    .cursor(cursor)
                    .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                        w.start_window_resize(side);
                        cx.stop_propagation();
                    }),
            );
        }
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::{Desktop, Palette, frame, requested_decorations};
    use crate::ui_tests::redraw;
    use dgl_core::model::{
        LinuxWindowDecorations::{Always, Auto, Never},
        LocalState,
    };
    use gpui::{
        Bounds, Context, Decorations, Entity, IntoElement, Modifiers, Render, TestAppContext,
        Tiling, VisualTestContext, Window, WindowDecorations, div, prelude::*, px,
    };

    #[test]
    fn requests_match_the_preference_on_wayland_and_x11() {
        for compositor in ["Wayland", "X11"] {
            assert_eq!(
                requested_decorations(Always, compositor),
                WindowDecorations::Client
            );
            assert_eq!(
                requested_decorations(Never, compositor),
                WindowDecorations::Server
            );
        }
        assert_eq!(
            requested_decorations(Auto, "Wayland"),
            WindowDecorations::Client
        );
        assert_eq!(
            requested_decorations(Auto, "X11"),
            WindowDecorations::Server
        );
    }

    struct Preview {
        desktop: Entity<Desktop>,
        reported: Decorations,
    }
    impl Render for Preview {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (mode, settings) = self.desktop.update(cx, |s, cx| {
                (
                    s.local.preferences.linux_window_decorations,
                    s.window_decorations_setting(cx),
                )
            });
            frame(
                div()
                    .id("workspace")
                    .debug_selector(|| "workspace".into())
                    .size_full()
                    .child(settings),
                "DaGaLi",
                Palette::new(false),
                mode,
                self.reported,
                window,
                cx,
            )
        }
    }

    #[gpui::test]
    fn client_frame_reserves_space_and_closes_the_window(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let runtime = std::sync::Arc::new(tokio::runtime::Runtime::new().unwrap());
        let (view, ui) = cx.add_window_view(|_, cx| Preview {
            desktop: cx.new(|cx| {
                let runtime = crate::ui_tests::test_runtime(runtime, cx);
                Desktop::new(runtime, path.clone(), LocalState::read(&path), cx)
            }),
            reported: Decorations::Server,
        });
        redraw(ui);
        let viewport = ui.update(|w, _| Bounds::new(Default::default(), w.viewport_size()));
        assert!(ui.debug_bounds("linux-titlebar").is_none());
        assert_eq!(ui.debug_bounds("workspace").unwrap(), viewport);
        let choose = |ui: &mut VisualTestContext, id: &'static str, mode| {
            let position = ui.debug_bounds(id).unwrap().center();
            ui.simulate_click(position, Modifiers::default());
            redraw(ui);
            assert_eq!(
                LocalState::read(&path)
                    .unwrap()
                    .preferences
                    .linux_window_decorations,
                mode
            );
        };
        view.update(ui, |view, cx| {
            view.reported = Decorations::Client {
                tiling: Tiling {
                    left: true,
                    ..Default::default()
                },
            };
            cx.notify();
        });
        redraw(ui);
        assert!(ui.debug_bounds("linux-titlebar").is_some());
        // Even with a reported client frame, Never releases the whole content area.
        choose(ui, "decorations-never", Never);
        assert_eq!(ui.debug_bounds("workspace").unwrap(), viewport);
        choose(ui, "decorations-always", Always);
        assert!(ui.debug_bounds("resize-Left").is_none());
        assert!(ui.debug_bounds("resize-Right").is_some());
        // Always still draws when the WM reports a system frame.
        view.update(ui, |view, cx| {
            view.reported = Decorations::Server;
            cx.notify();
        });
        redraw(ui);
        assert!(ui.debug_bounds("resize-Left").is_some());
        ui.update(|w, _| w.toggle_fullscreen());
        redraw(ui);
        assert_eq!(ui.debug_bounds("workspace").unwrap(), viewport);
        ui.update(|w, _| w.toggle_fullscreen());
        redraw(ui);
        assert!(ui.debug_bounds("workspace").unwrap().top() > viewport.top());
        choose(ui, "decorations-auto", Auto);
        assert_eq!(ui.debug_bounds("workspace").unwrap(), viewport);
        view.update(ui, |view, cx| {
            view.reported = Decorations::Client {
                tiling: Tiling::default(),
            };
            cx.notify();
        });
        redraw(ui);
        let bar = ui.debug_bounds("linux-titlebar").unwrap();
        let workspace = ui.debug_bounds("workspace").unwrap();
        let interior = viewport.inset(px(2.));
        assert_eq!(bar.origin, interior.origin);
        assert_eq!(bar.right(), interior.right());
        assert_eq!(workspace.left(), interior.left());
        assert_eq!(workspace.bottom_right(), interior.bottom_right());
        assert_eq!(bar.bottom(), workspace.top());
        for id in ["window-minimize", "window-maximize", "window-close"] {
            assert!(bar.contains(&ui.debug_bounds(id).unwrap().center()));
        }
        ui.update(|w, _| w.toggle_fullscreen());
        redraw(ui);
        assert_eq!(ui.debug_bounds("workspace").unwrap(), viewport);
        ui.update(|w, _| w.toggle_fullscreen());
        redraw(ui);
        let close = ui.debug_bounds("window-close").unwrap().center();
        ui.simulate_click(close, Modifiers::default());
        ui.run_until_parked();
        assert!(ui.cx.update(|app| app.windows().is_empty()));
    }
}
