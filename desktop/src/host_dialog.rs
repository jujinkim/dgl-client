use super::*;
use crate::key_file::ImportTarget;
use zeroize::Zeroizing;

// Slots of `Dialog::Host::fields`, in the order `edit` creates them.
const ALIAS: usize = 0;
const HOSTNAME: usize = 1;
const PORT: usize = 2;
const USERNAME: usize = 3;
const PASSWORD: usize = 4;
const PASSPHRASE: usize = 5;
const KEY_PATH: usize = 6;
const CONNECTION_FIELDS: [usize; 4] = [ALIAS, HOSTNAME, PORT, USERNAME];
const MISSING_KEY: &str = "host.missing_private_key";
const INVALID_KEY: &str = "host.key_format_or_passphrase_invalid";

enum ErrorArea {
    Connection,
    Authentication,
    Storage,
}

/// Imported or generated key text. Clones of the dialog share one allocation
/// instead of copying it, and the last owner (the closed dialog) zeroizes it.
#[derive(Clone, Default)]
pub struct PrivateKey(Rc<Zeroizing<String>>);
impl PrivateKey {
    fn as_str(&self) -> &str {
        &self.0
    }
}
impl From<String> for PrivateKey {
    fn from(key: String) -> Self {
        Self(Rc::new(Zeroizing::new(key)))
    }
}
impl From<&str> for PrivateKey {
    fn from(key: &str) -> Self {
        key.to_owned().into()
    }
}
impl PartialEq<str> for PrivateKey {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

/// Modal Tab order of the visible inputs; dialog buttons follow in render order.
pub(super) fn focus_inputs(fields: &[Entity<TextInput>], key_auth: bool) -> Vec<Entity<TextInput>> {
    let auth: &[usize] = if key_auth {
        &[KEY_PATH, PASSPHRASE]
    } else {
        &[PASSWORD]
    };
    CONNECTION_FIELDS
        .iter()
        .chain(auth)
        .map(|&i| fields[i].clone())
        .collect()
}

#[derive(Clone, Default)]
pub struct Feedback {
    pub connection_error: Option<&'static str>,
    pub auth_error: Option<&'static str>,
    pub storage_error: Option<&'static str>,
    pub key_status: Option<String>,
    pub selecting: bool,
}

fn validate_connection(host: &HostProfile) -> Result<(), &'static str> {
    if host.alias.is_empty() || host.alias.encode_utf16().count() > 128 {
        return Err(t("host.invalid_alias"));
    }
    if host.hostname.is_empty()
        || host.hostname.len() > 253
        || host.hostname.chars().any(|c| c.is_whitespace() || c < ' ')
    {
        return Err(t("host.invalid_address"));
    }
    if host.port == 0 {
        return Err(t("host.invalid_port"));
    }
    if host.username.is_empty()
        || host.username.encode_utf16().count() > 128
        || host.username.chars().any(|c| c < ' ')
    {
        return Err(t("host.invalid_username"));
    }
    host.validate()
        .map_err(|_| t("host.check_connection_details"))
}

fn credential(
    mut saved: Credential,
    key_auth: bool,
    private_key: &str,
    password: &str,
    passphrase: &str,
) -> Result<Credential, &'static str> {
    if key_auth {
        if !private_key.is_empty() {
            saved.private_key = private_key.into();
            saved.passphrase = passphrase.into();
        } else if !passphrase.is_empty() {
            saved.passphrase = passphrase.into();
        }
        if saved.private_key.is_empty() {
            return Err(t(MISSING_KEY));
        }
        ssh::public_key(&saved).map_err(|_| t(INVALID_KEY))?;
    } else {
        if !password.is_empty() {
            saved.password = password.into();
        }
        if saved.password.is_empty() {
            return Err(t("host.missing_password"));
        }
    }
    Ok(saved)
}

impl Desktop {
    fn host_input(&self, index: usize, field: &Entity<TextInput>, cx: &App) -> Stateful<Div> {
        div()
            .on_children_prepainted(self.modal.reveal_on_focus(field.focus_handle(cx)))
            .id(("host-input", index))
            .debug_selector(move || format!("host-input-{index}"))
            .flex_shrink_0()
            .child(field.clone())
    }
    pub(super) fn edit(&mut self, original: Option<HostProfile>, cx: &mut Context<Self>) {
        let values = original
            .as_ref()
            .map(|h| {
                vec![
                    h.alias.clone(),
                    h.hostname.clone(),
                    h.port.to_string(),
                    h.username.clone(),
                ]
            })
            .unwrap_or_else(|| vec![String::new(), String::new(), "22".into(), String::new()]);
        let ssh_directory = platform::ssh_directory_placeholder();
        let labels = [
            t("host.alias"),
            t("host.host_ip"),
            t("host.port"),
            t("host.username"),
            t("host.password_edit_hint"),
            t("host.passphrase_if_required"),
            &ssh_directory,
        ];
        let fields = labels
            .iter()
            .enumerate()
            .map(|(i, label)| {
                cx.new(|cx| {
                    TextInput::new(
                        values.get(i).map(String::as_str).unwrap_or(""),
                        label,
                        i == PASSWORD || i == PASSPHRASE,
                        cx,
                    )
                })
            })
            .collect();
        let key_auth = original
            .as_ref()
            .is_some_and(|h| h.auth == AuthKind::PrivateKey);
        let favorite = original.as_ref().is_some_and(|h| h.favorite);
        self.dialog = Some(Dialog::Host {
            original,
            fields,
            private_key: PrivateKey::default(),
            key_auth,
            favorite,
            feedback: Feedback::default(),
        });
    }

    pub(super) fn save_host(&mut self, cx: &mut Context<Self>) {
        self.save_host_with(cx, storage::read_optional, storage::write);
    }

    fn save_host_with(
        &mut self,
        cx: &mut Context<Self>,
        read: impl FnOnce(&str) -> dgl_core::Result<Option<Credential>>,
        write: impl FnOnce(&str, &Credential) -> dgl_core::Result<()>,
    ) {
        let Some(Dialog::Host {
            original,
            fields,
            private_key,
            key_auth,
            favorite,
            feedback,
        }) = &mut self.dialog
        else {
            return;
        };
        if feedback.selecting {
            return;
        }
        feedback.connection_error = None;
        feedback.auth_error = None;
        feedback.storage_error = None;
        let (original, fields, private_key, key_auth, favorite) = (
            original.clone(),
            fields.clone(),
            private_key.clone(),
            *key_auth,
            *favorite,
        );
        let values: Vec<_> = fields
            .iter()
            .map(|f| f.read(cx).content.to_string())
            .collect();
        let id = original.as_ref().map(|h| h.id.clone()).unwrap_or_else(|| {
            format!(
                "host-{}",
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            )
        });
        let host = HostProfile {
            id: id.clone(),
            alias: values[ALIAS].trim().into(),
            hostname: values[HOSTNAME].trim().into(),
            port: values[PORT].trim().parse().unwrap_or(0),
            username: values[USERNAME].trim().into(),
            auth: if key_auth {
                AuthKind::PrivateKey
            } else {
                AuthKind::Password
            },
            credential_ref: original
                .as_ref()
                .map(|h| h.credential_ref.clone())
                .unwrap_or(id),
            favorite,
            last_connected: original.as_ref().map(|h| h.last_connected).unwrap_or(0),
            last_session: original.as_ref().and_then(|h| h.last_session.clone()),
            last_pane: original.as_ref().and_then(|h| h.last_pane.clone()),
        };
        let result = (|| {
            validate_connection(&host).map_err(|e| (ErrorArea::Connection, e))?;
            let saved = read(&host.credential_ref)
                .map_err(|_| (ErrorArea::Storage, t("host.credentials_read_failed_detail")))?
                .unwrap_or_default();
            let credential = credential(
                saved,
                key_auth,
                private_key.as_str(),
                &values[PASSWORD],
                &values[PASSPHRASE],
            )
            .map_err(|e| (ErrorArea::Authentication, e))?;
            write(&host.credential_ref, &credential).map_err(|e| {
                let hint = storage::hint(&e);
                (
                    ErrorArea::Storage,
                    hint.unwrap_or(t("host.credentials_save_failed")),
                )
            })?;
            // Edits replace the secret under the same credential reference.
            // Never promote a browser authenticated with the previous secret.
            if self.probes.contains_key(&host.id)
                && (!private_key.as_str().is_empty()
                    || !values[PASSWORD].is_empty()
                    || !values[PASSPHRASE].is_empty()
                    || original.as_ref().is_some_and(|old| {
                        old.auth != host.auth || !super::session_tabs::same_host(old, &host)
                    }))
            {
                self.close_probe(&host.id);
                self.expanded
                    .remove(&super::host_tree::expand_key(&host.id));
            }
            let mut next = self.local.clone();
            if let Some(existing) = next.hosts.iter_mut().find(|h| h.id == host.id) {
                *existing = host;
            } else {
                next.hosts.push(host);
            }
            next.save(&self.path)
                .map_err(|_| (ErrorArea::Storage, t("host.settings_save_failed")))?;
            self.local = next;
            self.reconcile_hosts();
            Ok(())
        })();
        match result {
            Ok(()) => self.dialog = None,
            Err((area, error)) => {
                if let Some(Dialog::Host { feedback, .. }) = &mut self.dialog {
                    match area {
                        ErrorArea::Connection => feedback.connection_error = Some(error),
                        ErrorArea::Authentication => feedback.auth_error = Some(error),
                        ErrorArea::Storage => feedback.storage_error = Some(error),
                    }
                }
            }
        }
    }

    fn import_key(&mut self, choose: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::Host {
            fields, feedback, ..
        }) = &mut self.dialog
        else {
            return;
        };
        if feedback.selecting {
            return;
        }
        let input = fields[KEY_PATH].read(cx).content.to_string();
        let target = key_file::target(&input, platform::user_home());
        let target = if choose {
            ImportTarget::Choose(match target {
                ImportTarget::Choose(directory) => directory,
                ImportTarget::Read(path) => path
                    .parent()
                    .filter(|p| p.is_dir())
                    .map(PathBuf::from)
                    .or_else(|| key_file::default_directory(platform::user_home())),
            })
        } else {
            target
        };
        let id = fields[KEY_PATH].entity_id();
        match target {
            ImportTarget::Read(path) => self.finish_key_selection(id, Ok(Some(path)), cx),
            ImportTarget::Choose(directory) => {
                feedback.selecting = true;
                let picker = file_picker::select(directory, window, cx);
                cx.spawn(async move |view, cx| {
                    let result = picker.await;
                    let _ = view.update(cx, |this, cx| {
                        this.finish_key_selection(id, result, cx);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn finish_key_selection(
        &mut self,
        id: EntityId,
        result: file_picker::Selection,
        cx: &mut Context<Self>,
    ) {
        let Some(Dialog::Host {
            fields,
            private_key,
            feedback,
            ..
        }) = &mut self.dialog
        else {
            return;
        };
        if fields[KEY_PATH].entity_id() != id {
            return;
        }
        feedback.selecting = false;
        let path = match result {
            Ok(Some(path)) => path,
            Ok(None) => return, // Cancellation preserves all input, key, status and errors.
            Err(()) => {
                feedback.auth_error = Some(t("host.file_picker_failed"));
                return;
            }
        };
        match key_file::read(&path) {
            Ok(key) => {
                *private_key = key.into();
                fields[KEY_PATH].update(cx, |input, cx| {
                    input.set_content(&path.to_string_lossy(), cx)
                });
                feedback.key_status = Some(tr!(
                    "host.imported_file",
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                ));
                feedback.auth_error = None;
            }
            Err(error) => feedback.auth_error = Some(error),
        }
    }

    fn copy_public_key(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Host {
            original,
            private_key,
            fields,
            ..
        }) = &self.dialog
        else {
            return;
        };
        let result = (|| {
            let saved = match original {
                Some(host) => storage::read_optional(&host.credential_ref)
                    .map_err(|e| storage::hint(&e).unwrap_or(t("host.credentials_read_failed")))?
                    .unwrap_or_default(),
                None => Credential::default(),
            };
            let credential = credential(
                saved,
                true,
                private_key.as_str(),
                "",
                &fields[PASSPHRASE].read(cx).content,
            )?;
            ssh::public_key(&credential).map_err(|_| t(INVALID_KEY))
        })();
        match result {
            Ok(key) => {
                cx.write_to_clipboard(ClipboardItem::new_string(key));
                if let Some(Dialog::Host { feedback, .. }) = &mut self.dialog {
                    feedback.auth_error = None;
                }
            }
            Err(error) => {
                if let Some(Dialog::Host { feedback, .. }) = &mut self.dialog {
                    feedback.auth_error = Some(error);
                }
            }
        }
    }

    fn host_section(&self, id: &'static str, title: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_2()
            .p_3()
            .border_1()
            .border_color(rgb(self.palette.line))
            .rounded_md()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
    }

    fn secret_toggle(
        &self,
        index: usize,
        field: &Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let input = field.clone();
        self.button(
            format!("show-secret-{index}"),
            (
                if field.read(cx).secret_visible() {
                    UiIcon::CheckboxChecked
                } else {
                    UiIcon::Checkbox
                },
                t("host.show_password"),
            ),
            cx,
            move |_, _, cx| {
                input.update(cx, |input, cx| input.toggle_secret_visibility(cx));
            },
        )
    }

    pub(super) fn render_host_dialog(&self, dialog: Dialog, cx: &mut Context<Self>) -> Div {
        let Dialog::Host {
            original,
            fields,
            key_auth,
            favorite,
            feedback,
            ..
        } = dialog
        else {
            unreachable!()
        };
        let mut connection = self.host_section("host-connection", t("host.connection_details"));
        for (i, label) in CONNECTION_FIELDS.into_iter().zip([
            t("host.alias"),
            t("host.host_ip"),
            t("host.port"),
            t("host.username"),
        ]) {
            connection = connection
                .child(div().text_sm().child(label))
                .child(self.host_input(i, &fields[i], cx));
        }
        connection = connection.child(self.button(
            "favorite",
            (
                if favorite {
                    UiIcon::Star
                } else {
                    UiIcon::StarOff
                },
                t("host.favorite"),
            ),
            cx,
            |s, _, _| {
                if let Some(Dialog::Host { favorite, .. }) = &mut s.dialog {
                    *favorite = !*favorite;
                }
            },
        ));
        if let Some(error) = feedback.connection_error {
            connection = connection.child(self.host_message("host-connection-error", error));
        }
        let mut auth = self.host_section("host-auth", t("host.authentication"));
        let mut choices = div().flex().gap_2();
        for (value, id, label) in [
            (false, "auth-password", t("host.password")),
            (true, "auth-key", t("host.private_key")),
        ] {
            choices = choices.child(
                self.button(
                    id,
                    (
                        if value == key_auth {
                            UiIcon::RadioSelected
                        } else {
                            UiIcon::Radio
                        },
                        label,
                    ),
                    cx,
                    move |s, _, _| {
                        if let Some(Dialog::Host {
                            key_auth, feedback, ..
                        }) = &mut s.dialog
                        {
                            if *key_auth != value {
                                feedback.auth_error = None;
                            }
                            *key_auth = value;
                        }
                    },
                )
                .when(value == key_auth, |b| {
                    b.bg(rgb(self.palette.selection))
                        .border_color(rgb(self.palette.accent))
                        .font_weight(FontWeight::SEMIBOLD)
                }),
            );
        }
        auth = auth.child(choices);
        if key_auth {
            auth = auth
                .child(div().text_sm().child(t("host.private_key_file_path")))
                .child(self.host_input(KEY_PATH, &fields[KEY_PATH], cx))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            self.button("select-key", t("host.choose_file"), cx, |s, w, cx| {
                                s.import_key(true, w, cx)
                            }),
                        )
                        .child(
                            self.button("import", t("host.import_path"), cx, |s, w, cx| {
                                s.import_key(false, w, cx)
                            }),
                        ),
                );
            let status = if feedback.selecting {
                t("host.choosing_file").into()
            } else {
                feedback.key_status.unwrap_or_else(|| {
                    if original
                        .as_ref()
                        .is_some_and(|h| h.auth == AuthKind::PrivateKey)
                    {
                        t("host.saved_key_hint").into()
                    } else {
                        t("host.no_private_key").into()
                    }
                })
            };
            auth = auth
                .child(
                    div()
                        .id("key-import-status")
                        .debug_selector(|| "key-import-status".into())
                        .text_sm()
                        .text_color(rgb(self.palette.muted))
                        .child(status),
                )
                .child(div().text_sm().child(t("host.passphrase")))
                .child(self.host_input(PASSPHRASE, &fields[PASSPHRASE], cx))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(self.palette.muted))
                        .child(t("host.passphrase_hint")),
                )
                .child(self.secret_toggle(PASSPHRASE, &fields[PASSPHRASE], cx))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(self.button(
                            "generate",
                            t("host.generate_ed25519"),
                            cx,
                            |s, _, cx| match ssh::generate_key() {
                                Ok(mut key) => {
                                    if let Some(Dialog::Host {
                                        private_key,
                                        fields,
                                        feedback,
                                        ..
                                    }) = &mut s.dialog
                                    {
                                        *private_key = std::mem::take(&mut key.private_key).into();
                                        fields[KEY_PATH]
                                            .update(cx, |input, cx| input.set_content("", cx));
                                        fields[PASSPHRASE]
                                            .update(cx, |input, cx| input.set_content("", cx));
                                        feedback.key_status =
                                            Some(t("host.ed25519_private_key_generated").into());
                                        feedback.auth_error = None;
                                    }
                                }
                                Err(_) => {
                                    if let Some(Dialog::Host { feedback, .. }) = &mut s.dialog {
                                        feedback.auth_error =
                                            Some(t("host.key_generation_failed_retry"));
                                    }
                                }
                            },
                        ))
                        .child(self.button(
                            "public-key",
                            t("host.copy_public_key"),
                            cx,
                            |s, _, cx| s.copy_public_key(cx),
                        )),
                );
        } else {
            auth = auth
                .child(div().text_sm().child(t("host.password")))
                .child(self.host_input(PASSWORD, &fields[PASSWORD], cx))
                .child(self.secret_toggle(PASSWORD, &fields[PASSWORD], cx));
        }
        if let Some(error) = feedback.auth_error {
            auth = auth.child(self.host_message("host-auth-error", error));
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xl().child(if original.is_some() {
                t("host.edit")
            } else {
                t("host.add")
            }))
            .child(connection)
            .child(auth);
        if let Some(error) = feedback.storage_error {
            body = body.child(self.host_message("host-storage-error", error));
        }
        body
    }

    fn host_message(&self, id: &'static str, text: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .p_2()
            .text_sm()
            .border_1()
            .border_color(rgb(self.palette.accent))
            .bg(rgb(self.palette.selection))
            .child(text)
    }
}

#[cfg(test)]
mod tests;
