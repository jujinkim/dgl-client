use super::*;

pub const VERSION: &str = env!("DGL_APP_VERSION");
pub const WEBSITE: &str = "https://ddal.ggak.life";
pub const REPOSITORY: &str = "https://github.com/jujinkim/dgl-client";
pub(super) const ICON_ASSET: &str = "app-icon.png";

pub(super) fn app_icon() -> Img {
    img(ImageSource::Resource(Resource::Embedded(ICON_ASSET.into())))
}

pub fn base_title() -> String {
    format!("DaGaLi v{VERSION}")
}

impl Desktop {
    pub(super) fn app_window_title(&self) -> String {
        let title = if self.showing_vibe() {
            Some(self.vibe_window_title())
        } else {
            match self.active_files() {
                Some(files) => Some(self.files[&files].title()),
                None => self.active_tab().map(Tab::title),
            }
        };
        title.map_or_else(base_title, |title| format!("{} - {title}", base_title()))
    }

    /// The about page: the app identity and its links.
    pub(super) fn about_app(&self, cx: &mut Context<Self>) -> Div {
        let hero = div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_4()
            .child(app_icon().size(px(80.)).rounded_xl())
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("DaGaLi"),
            )
            .child(
                div()
                    .text_size(px(settings_ui::BODY))
                    .child(tr!("settings.about_version", VERSION)),
            )
            .child(self.settings_note("Reconnect less. Resume more."));
        let links = [
            ("about-website", t("settings.about_website"), WEBSITE),
            ("about-repository", t("settings.about_github"), REPOSITORY),
        ]
        .into_iter()
        .map(|(id, label, url)| {
            self.settings_link(id, label, Some(url.into()), cx, move |_, _, cx| {
                cx.open_url(url)
            })
            .into_any_element()
        })
        .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(settings_ui::PAGE_GAP))
            .child(hero)
            .child(self.settings_group("about-links", None, None, links))
    }
}
