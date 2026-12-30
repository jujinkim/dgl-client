//! Project registration is the only browser that starts outside a project.
use super::*;

impl Desktop {
    pub(super) fn pick_project_folder(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.vibe.prompt else { return };
        if f.command["op"] != "register"
            || f.sending()
            || !f.current(&self.vibe)
            || f.input.read(cx).is_composing()
        {
            return;
        }
        if f.host != local_host::ID {
            self.read_folders("", 0, cx);
            return;
        }
        let input = f.input.clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t("vibe.use_folder").into()),
        });
        cx.spawn(async move |view, cx| {
            let result = picker.await;
            let path = match &result {
                Ok(Ok(None)) => return,
                Ok(Ok(Some(paths))) if paths.len() == 1 => paths[0].to_str(),
                _ => None,
            };
            let _ = view.update(cx, |s, cx| s.apply_local_folder(&input, path, cx));
        })
        .detach();
    }

    pub(super) fn apply_local_folder(
        &mut self,
        input: &Entity<TextInput>,
        path: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        // A delayed native reply must not fill a reopened form.
        let Some(f) = &self.vibe.prompt else { return };
        if f.host != local_host::ID || &f.input != input || f.command["op"] != "register" {
            return;
        }
        if let Some(path) = path.filter(|p| !p.contains(char::is_control) && p.trim_end() == *p) {
            input.update(cx, |i, cx| i.set_content(path, cx));
        } else {
            self.snackbar.show_snackbar(t("vibe.path_error"));
        }
        cx.notify();
    }

    fn read_folders(&mut self, path: &str, page: u32, cx: &mut Context<Self>) {
        let Some(f) = &self.vibe.prompt else { return };
        if f.command["op"] != "register" || f.host != self.vibe.target_host() {
            return;
        }
        let request = json!({"op":"folders","path":path,"page":page});
        if let Some(id) = self.dispatch(f.version, request, cx)
            && let Some(f) = &mut self.vibe.prompt
        {
            f.folder_request = Some(id);
            self.vibe.navigation.reset_scroll("v-folder-list");
        }
    }

    pub(super) fn close_folder_dialog(&mut self) {
        if let Some(f) = &mut self.vibe.prompt {
            f.folder_request = None;
        }
    }

    pub(super) fn folder_dialog(
        &self,
        mut dialog: Div,
        id: &str,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let listing = self
            .vibe
            .target_state()
            .folders
            .as_ref()
            .filter(|r| r.id == id && !r.loading);
        let mut buttons = row().justify_end();
        let mut items = self.vibe.list("v-folder-list").bg(rgb(self.palette.bg));
        if let Some(result) = listing {
            let mut nav = row().child(self.vbtn(
                "v-folder-home",
                t("vibe.folder_home"),
                cx,
                |s, _, cx| s.read_folders("", 0, cx),
            ));
            if !result.parent.is_empty() {
                let parent = result.parent.clone();
                nav = nav.child(
                    self.vbtn("v-folder-up", t("files.up"), cx, move |s, _, cx| {
                        s.read_folders(&parent, 0, cx)
                    }),
                );
            }
            let page = result.page;
            let path = &result.path;
            if result.failed {
                let retry = path.clone();
                nav = nav.child(self.vbtn(
                    "v-folder-retry",
                    t("vibe.refresh"),
                    cx,
                    move |s, _, cx| s.read_folders(&retry, page, cx),
                ));
                items = items.child(
                    div()
                        .p_2()
                        .text_color(rgb(self.palette.danger))
                        .child(t("vibe.path_error")),
                );
            } else {
                nav = nav.child(div().flex_1());
                if page > 0 {
                    let prev = path.clone();
                    nav = nav.child(self.vbtn(
                        "v-folder-prev",
                        t("vibe.folder_prev"),
                        cx,
                        move |s, _, cx| s.read_folders(&prev, page - 1, cx),
                    ));
                }
                if result.more {
                    let next = path.clone();
                    nav = nav.child(self.vbtn(
                        "v-folder-next",
                        t("vibe.folder_next"),
                        cx,
                        move |s, _, cx| s.read_folders(&next, page.saturating_add(1), cx),
                    ));
                }
                if result.entries.is_empty() {
                    items = items.child(
                        div()
                            .p_2()
                            .text_color(rgb(self.palette.muted))
                            .child(t("vibe.folder_empty")),
                    );
                }
                for (i, entry) in result.entries.iter().enumerate() {
                    let child = entry.path.clone();
                    items = items.child(
                        self.vrow(
                            format!("v-folder-entry-{i}"),
                            format!("▸  {}", entry.name),
                            cx,
                            move |s, _, cx| s.read_folders(&child, 0, cx),
                        )
                        .w_full()
                        .flex_shrink_0(),
                    );
                }
            }
            dialog = dialog.child(nav).child(
                div()
                    .id("v-folder-path")
                    .whitespace_nowrap()
                    .overflow_x_scroll()
                    .child(path.clone()),
            );
        } else {
            items = items.child(div().p_2().child(t("files.loading")));
        }
        buttons = buttons.child(
            self.vbtn("v-folder-cancel", t("vibe.cancel"), cx, |s, _, _| {
                s.close_folder_dialog()
            }),
        );
        if let Some(result) = listing.filter(|r| !r.failed) {
            let receipt = result.id.clone();
            buttons = buttons.child(
                self.vbtn("v-folder-use", t("vibe.use_folder"), cx, move |s, _, cx| {
                    if let Some(f) = &s.vibe.prompt
                        && f.folder_request.as_ref() == Some(&receipt)
                        && let Some(page) = &s.vibe.target_state().folders
                        && page.id == receipt
                        && !page.failed
                        && !page.loading
                    {
                        f.input.update(cx, |i, cx| i.set_content(&page.path, cx));
                        s.close_folder_dialog();
                    }
                })
                .bg(rgb(self.palette.selection)),
            );
        }
        dialog
            .child(
                column()
                    .h(px((height - 188.).clamp(56., 320.)))
                    .child(items),
            )
            .child(buttons)
    }
}
