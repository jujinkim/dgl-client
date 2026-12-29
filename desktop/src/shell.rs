//! The frame both modes share: one toolbar with the mode button at its left end, icon rails
//! beside the workspace, and the sizes and plain pieces they are built from.
use super::*;
use rail_order::{RailGroup, RailIcon};

pub(crate) const TOOLBAR_HEIGHT: f32 = 42.;
pub(crate) const CONTROL_HEIGHT: f32 = 30.;
pub(crate) const GUTTER: f32 = 16.;
pub(crate) const RAIL: f32 = 44.;
/// Space between two icons of a rail.
pub(crate) const RAIL_GAP: f32 = 6.;
pub(crate) const STATUS_HEIGHT: f32 = 28.;
/// Space before the first control of a toolbar that starts with an icon. It centres the
/// mode button over the rail below it.
pub(crate) const EDGE: f32 = (RAIL - CONTROL_HEIGHT) / 2.;
/// Space before a borderless button whose label starts at the gutter.
pub(crate) const INSET: f32 = GUTTER - 10.;
/// Toolbars inside a window too short for the usual ones.
pub(crate) const COMPACT_TOOLBAR_HEIGHT: f32 = 34.;
/// The host explorer beside its rail.
pub(crate) const EXPLORER_WIDTH: f32 = 244.;

pub(crate) fn column() -> Div {
    div().flex().flex_col().min_h_0().min_w_0()
}
pub(crate) fn row() -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .flex_shrink_0()
        .gap(px(6.))
}
pub(crate) fn toolbar(p: theme::Palette) -> Div {
    row()
        .w_full()
        .h(px(TOOLBAR_HEIGHT))
        .px(px(GUTTER))
        .bg(rgb(p.panel))
        .border_b_1()
        .border_color(rgb(p.line))
}
/// Keeps a control as wide as its content in a column, which would stretch it.
pub(crate) fn fit(control: impl IntoElement) -> Div {
    row().child(control)
}
pub(crate) fn separator(p: theme::Palette) -> Div {
    div()
        .flex_shrink_0()
        .mx_1()
        .w(px(1.))
        .h(px(18.))
        .bg(rgb(p.line))
}
pub(crate) fn title(label: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .flex_1()
        .truncate()
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
}
pub(crate) fn rail(p: theme::Palette) -> Div {
    column()
        .w(px(RAIL))
        .flex_shrink_0()
        .bg(rgb(p.panel))
        .border_color(rgb(p.line))
        .items_center()
        .py(px(EDGE))
        .gap(px(RAIL_GAP))
}
/// The mode button's icon and description. It names the mode a click leads to.
pub(crate) fn mode_target(vibe: bool) -> (UiIcon, &'static str) {
    if vibe {
        (UiIcon::Vibe, t("vibe.switch_vibe"))
    } else {
        (UiIcon::Terminal, t("vibe.switch_manual"))
    }
}

impl Desktop {
    /// An icon button of the shared control size, for toolbars and rails.
    pub(crate) fn tool_icon(
        &self,
        id: impl Into<SharedString>,
        icon: UiIcon,
        description: impl Into<String>,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        self.icon_button(id, icon, description, cx, action)
            .size(px(CONTROL_HEIGHT))
            .p_0()
            .rounded_sm()
    }

    /// The group whose tabs sit in the app's toolbar, while there is only one.
    pub(crate) fn toolbar_group(&self) -> Option<GroupId> {
        match self.workspace.layout {
            Layout::Group { id } => Some(id),
            Layout::Split { .. } => None,
        }
    }

    /// The manual workspace's toolbar, laid out like the one of the Vibe workspace.
    pub(crate) fn manual_toolbar(&mut self, width: f32, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let tabs = match self.toolbar_group() {
            // The wrapper keeps the size in frames that render the part afresh.
            Some(id) => div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(self.chrome(
                    chrome::Part::GroupHeader(id),
                    StyleRefinement::default().size_full(),
                    false,
                    cx,
                ))
                .into_any_element(),
            None => div().flex_1().into_any_element(),
        };
        let (icon, description) = mode_target(true);
        toolbar(p)
            .debug_selector(|| "app-toolbar".into())
            .px(px(EDGE))
            .child(
                self.tool_icon("vibe-toggle", icon, description, cx, |s, w, cx| {
                    s.set_vibe(true, w, cx)
                }),
            )
            .when(width >= 560., |d| {
                d.child(div().font_weight(FontWeight::BOLD).child("DGL"))
            })
            .child(separator(p))
            .child(tabs)
            .child(separator(p))
            .child(
                div()
                    .flex_shrink_0()
                    // Preserve the prior focus until the settings record it.
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .child(self.tool_icon(
                        "settings",
                        UiIcon::Settings,
                        UiIcon::Settings.description(),
                        cx,
                        |s, _, _| s.open_settings(settings::SettingsCategory::General),
                    )),
            )
    }

    pub(crate) fn sidebar_width(&self) -> f32 {
        if self.chrome.explorer_hidden {
            RAIL
        } else {
            RAIL + EXPLORER_WIDTH
        }
    }

    /// The tools beside the host explorer.
    pub(crate) fn manual_rail(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let shown = !self.chrome.explorer_hidden;
        // This computer's files need no SFTP.
        let remote = self
            .active_source()
            .is_some_and(|(host, _)| host.id != local_host::ID);
        self.rail_group(RailGroup::Manual, cx, |icon, glyph, cx| match icon {
            RailIcon::Explorer => self
                .tool_icon(
                    "nav-explorer",
                    glyph,
                    t(if shown {
                        "workspace.hide_explorer"
                    } else {
                        "workspace.explorer_title"
                    }),
                    cx,
                    |s, _, _| s.chrome.explorer_hidden = !s.chrome.explorer_hidden,
                )
                .when(shown, |d| d.bg(rgb(p.selection))),
            RailIcon::Sftp => self
                .tool_icon(
                    "nav-sftp",
                    glyph,
                    t("workspace.open_sftp"),
                    cx,
                    |s, _, cx| {
                        if let Some(tab) =
                            s.active_tab().filter(|tab| tab.host.id != local_host::ID)
                        {
                            s.open_tab_files(tab.id, cx);
                        }
                    },
                )
                .when(self.active_files().is_some(), |d| d.bg(rgb(p.selection)))
                .when(!remote, |d| d.opacity(0.35).cursor_default()),
            _ => unreachable!("not a manual rail icon"),
        })
        .debug_selector(|| "manual-rail".into())
        .border_r_1()
    }
}
