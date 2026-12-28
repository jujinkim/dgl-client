//! Debug-only SFTP tab. The listings come from memory, so nothing connects.
use super::*;
use dgl_core::sftp::Entry;

impl Desktop {
    pub(crate) fn preview_files(&mut self, beside: TabId, cx: &mut Context<Self>) -> TabId {
        let tab = self.tabs.iter().find(|t| t.id == beside).unwrap();
        let (host, session) = (tab.host.clone(), tab.session.clone());
        let id = self.create_file_browser(
            Some(beside),
            host,
            session,
            None,
            Some("api".into()),
            (Credential::default(), None),
            cx,
        );
        let listing = |path: &str, folders: &[&str], files: &[(&str, u64)]| Listing {
            path: path.into(),
            entries: folders
                .iter()
                .map(|name| (*name, None))
                .chain(files.iter().map(|(name, size)| (*name, Some(*size))))
                .map(|(name, size)| Entry {
                    name: name.into(),
                    directory: size.is_none(),
                    regular: size.is_some(),
                    size,
                    modified: None,
                })
                .collect(),
            fallback: None,
        };
        let browser = self.files.get_mut(&id).unwrap();
        let folders = &mut browser.folders;
        folders.listing = listing(
            "/home/dev/api",
            &["docs", "src", "tests"],
            &[
                ("Cargo.lock", 48_213),
                ("Cargo.toml", 1_204),
                ("README.md", 6_530),
                ("deploy.sh", 890),
            ],
        );
        for (path, names) in [
            ("/", &["etc", "home", "var"][..]),
            ("/home", &["dev"]),
            ("/home/dev", &["api", "backup", "web"]),
        ] {
            folders
                .parents
                .insert(path.into(), ParentColumn::Ready(listing(path, names, &[])));
        }
        browser.tab
    }
}
