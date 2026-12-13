use super::*;
use crate::scrollbar::SCROLLBAR_WIDTH;
use crate::theme::Palette;
use dgl_core::sftp::Entry;
use std::collections::BTreeSet;

/// The open folder and up to three of its parents.
const MAX_COLUMNS: usize = 4;
/// Parent folders keep a narrow name column; the open folder takes the rest as a grid.
const COLUMN_WIDTH: f32 = 170.;
const MODIFIED_WIDTH: f32 = 116.;
const SIZE_WIDTH: f32 = 68.;
/// The open folder keeps at least this width; columns that do not fit scroll sideways.
const GRID_WIDTH: f32 = 340.;

const ROW_HEIGHT: f32 = 27.;
/// Rows kept above a parent's marked folder when its column is first laid out.
const REVEAL_CONTEXT: usize = 3;

pub(super) struct BrowseAttempt {
    pub(super) serial: u64,
    pub(super) path: Option<String>,
    pub(super) error: Option<String>,
    task: tokio::task::AbortHandle,
}
impl BrowseAttempt {
    pub(super) fn loading(
        serial: u64,
        path: Option<String>,
        task: tokio::task::AbortHandle,
    ) -> Self {
        Self {
            serial,
            path,
            error: None,
            task,
        }
    }
}
impl Drop for BrowseAttempt {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) enum ParentColumn {
    Ready(Listing),
    Pending(BrowseAttempt),
}

#[derive(Default)]
pub(super) struct Folders {
    pub(super) listing: Listing,
    pub(super) attempt: Option<BrowseAttempt>,
    pub(super) parents: HashMap<String, ParentColumn>,
    serial: u64,
    selected: BTreeSet<String>,
    selection_path: String,
    anchor: Option<String>,
    pub(super) cursor_path: String,
    cursor_name: Option<String>,
    scroll: HashMap<String, ScrollHandle>,
    breadcrumb_scroll: ScrollHandle,
    columns_scroll: ScrollHandle,
}

pub(super) fn parent(path: &str) -> Option<&str> {
    let (prefix, leaf) = path.rsplit_once('/')?;
    (!leaf.is_empty()).then_some(if prefix.is_empty() { "/" } else { prefix })
}

fn breadcrumbs(path: &str) -> impl Iterator<Item = &str> {
    std::iter::once("/")
        .chain(path.match_indices('/').skip(1).map(|(idx, _)| &path[..idx]))
        .chain((path.len() > 1).then_some(path))
}

/// Regular files can be transferred and deleted; folders can only be deleted for now.
fn selectable(entry: &Entry) -> bool {
    entry.regular || entry.directory
}

fn leaf(path: &str) -> &str {
    if path == "/" {
        path
    } else {
        path.rsplit('/').next().unwrap_or(path)
    }
}

impl Folders {
    pub(super) fn next_request(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }

    pub(super) fn refresh_path(&self) -> Option<String> {
        if let Some(attempt) = &self.attempt {
            return attempt.path.clone();
        }
        (!self.listing.path.is_empty()).then(|| self.listing.path.clone())
    }

    pub(super) fn host_key_unknown(&self) -> bool {
        self.attempt.as_ref().and_then(|a| a.error.as_deref()) == Some("HostKeyUnknown")
    }

    pub(super) fn finish(&mut self, serial: u64, result: Result<Listing, String>) -> bool {
        let Some(attempt) = self.attempt.as_mut().filter(|a| a.serial == serial) else {
            return false;
        };
        let listing = match result {
            Ok(listing) => listing,
            Err(error) => {
                attempt.error = Some(error);
                return false;
            }
        };
        self.attempt = None;
        let moved = self.listing.path != listing.path;
        if moved {
            self.clear_selection();
            self.cursor_path.clone_from(&listing.path);
            self.cursor_name = None;
            if !self.listing.path.is_empty() {
                let old = std::mem::take(&mut self.listing);
                self.parents
                    .insert(old.path.clone(), ParentColumn::Ready(old));
            }
        } else if self.selection_path == listing.path {
            self.selected.retain(|name| {
                listing
                    .entries
                    .iter()
                    .any(|e| selectable(e) && e.name == *name)
            });
        }
        self.parents.remove(&listing.path);
        self.listing = listing;
        self.breadcrumb_scroll
            .scroll_to_item((breadcrumbs(&self.listing.path).count() - 1) * 2);
        let paths: Vec<_> = self
            .recent_paths(MAX_COLUMNS)
            .into_iter()
            .map(str::to_owned)
            .collect();
        self.scroll.retain(|path, _| paths.contains(path));
        for path in paths {
            self.scroll.entry(path).or_default();
        }
        if moved {
            self.scroll_to_open();
            for path in self.recent_paths(MAX_COLUMNS) {
                self.reveal_branch(path);
            }
        }
        true
    }

    /// Scrolls a parent column to the folder that leads to the open folder.
    fn reveal_branch(&self, path: &str) {
        let child = std::iter::successors(Some(self.listing.path.as_str()), |p| parent(p))
            .find(|child| parent(child) == Some(path));
        if let Some(child) = child
            && let Some(scroll) = self.scroll.get(path)
            && let Some(index) = self
                .listing_at(path)
                .and_then(|l| l.entries.iter().position(|e| e.name == leaf(child)))
        {
            if scroll.bounds().size.height > px(0.) {
                scroll.scroll_to_item(index);
            } else {
                // GPUI drops a request made before the first layout, so the offset is
                // set directly; the layout clamps it to the end of the list.
                let top = index.saturating_sub(REVEAL_CONTEXT) as f32 * ROW_HEIGHT;
                scroll.set_offset(point(px(0.), px(-top)));
            }
        }
    }

    /// Brings the open folder, or the folder being opened beside it, into view.
    pub(super) fn scroll_to_open(&self) {
        self.columns_scroll.scroll_to_item(self.columns().len() - 1);
    }

    pub(super) fn missing_parents(&mut self) -> Vec<(String, u64)> {
        let parents: Vec<_> = std::iter::successors(parent(&self.listing.path), |p| parent(p))
            .take(MAX_COLUMNS - 1)
            .map(str::to_owned)
            .collect();
        self.parents.retain(|path, _| parents.contains(path));
        let mut requests = Vec::new();
        for path in parents {
            if !self.parents.contains_key(&path) {
                requests.push((path, self.next_request()));
            }
        }
        requests
    }

    pub(super) fn finish_parent(
        &mut self,
        path: String,
        serial: u64,
        result: Result<Listing, String>,
    ) {
        let Some(ParentColumn::Pending(attempt)) = self.parents.get_mut(&path) else {
            return;
        };
        if attempt.serial != serial {
            return;
        }
        match result {
            Ok(listing) => {
                self.parents
                    .insert(path.clone(), ParentColumn::Ready(listing));
                // The keyboard cursor keeps its place in a column that reloads under it.
                if self.cursor_path != path {
                    self.reveal_branch(&path);
                }
            }
            Err(error) => attempt.error = Some(error),
        }
    }

    fn recent_paths(&self, count: usize) -> Vec<&str> {
        let mut paths: Vec<_> =
            std::iter::successors(Some(self.listing.path.as_str()), |p| parent(p))
                .take(count)
                .collect();
        paths.reverse();
        paths
    }

    fn pending_child(&self) -> Option<&str> {
        self.attempt
            .as_ref()
            .and_then(|a| a.path.as_deref())
            .filter(|path| parent(path) == Some(self.listing.path.as_str()))
    }

    /// Paths shown as columns from left to right; a child still loading takes the
    /// place of the oldest parent.
    pub(super) fn columns(&self) -> Vec<&str> {
        let child = self.pending_child();
        let mut paths = self.recent_paths(MAX_COLUMNS - usize::from(child.is_some()));
        paths.extend(child);
        paths
    }

    pub(super) fn listing_at(&self, path: &str) -> Option<&Listing> {
        if path == self.listing.path {
            Some(&self.listing)
        } else if let Some(ParentColumn::Ready(listing)) = self.parents.get(path) {
            Some(listing)
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(super) fn scroll_offset(&self, path: &str) -> Point<Pixels> {
        self.scroll[path].offset()
    }

    fn clear_selection(&mut self) {
        self.selected.clear();
        self.selection_path.clear();
        self.anchor = None;
    }

    pub(super) fn selection(&self) -> Vec<String> {
        self.selected
            .iter()
            .filter_map(|name| sftp::child_path(&self.selection_path, name).ok())
            .collect()
    }

    /// Entries of the current selection, in listing order.
    pub(super) fn selected_entries(&self) -> Vec<&Entry> {
        self.listing_at(&self.selection_path)
            .map(|l| {
                l.entries
                    .iter()
                    .filter(|e| self.selected.contains(&e.name))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Only a selection of regular files can be downloaded.
    pub(super) fn downloadable(&self) -> bool {
        let entries = self.selected_entries();
        !entries.is_empty() && entries.iter().all(|e| e.regular)
    }

    /// After entries of one folder were removed, clears that folder's selection and
    /// returns the folder to open when the open folder was removed with them.
    /// Otherwise the folder's cached column is dropped so the next refresh reloads it.
    pub(super) fn after_remove(&mut self, removed: &[String]) -> Option<String> {
        let base = parent(removed.first()?)?.to_owned();
        if self.selection_path == base {
            self.clear_selection();
        }
        let open = &self.listing.path;
        if removed
            .iter()
            .any(|p| open == p || open.starts_with(&format!("{p}/")))
        {
            return Some(base);
        }
        if *open != base {
            self.parents.remove(&base);
        }
        None
    }

    /// Selects a created or renamed entry. Its folder's cached column is dropped so
    /// the caller's refresh reloads it, and the selection survives that reload.
    pub(super) fn reveal(&mut self, path: &str) {
        let (Some(base), name) = (parent(path), leaf(path)) else {
            return;
        };
        let base = base.to_owned();
        self.select(&base, name, Modifiers::default());
        self.set_cursor(&base, Some(name.to_owned()));
        if self.listing.path != base {
            self.parents.remove(&base);
        }
    }

    /// After `from` was renamed to `to`, returns the folder to open when the open
    /// folder moved with it; otherwise selects the renamed entry.
    pub(super) fn after_rename(&mut self, from: &str, to: &str) -> Option<String> {
        let open = &self.listing.path;
        if open == from || open.starts_with(&format!("{from}/")) {
            return Some(format!("{to}{}", &open[from.len()..]));
        }
        self.reveal(to);
        None
    }

    pub(super) fn select_for_drag(&mut self, path: &str, name: &str) -> bool {
        if !self
            .listing_at(path)
            .is_some_and(|l| l.entries.iter().any(|e| e.name == name && e.regular))
        {
            return false;
        }
        // A drag downloads, so a selection that includes folders is replaced.
        if self.selection_path != path || !self.selected.contains(name) || !self.downloadable() {
            self.select(path, name, Modifiers::default());
        }
        true
    }

    fn select(&mut self, path: &str, name: &str, modifiers: Modifiers) {
        if self.selection_path != path {
            self.clear_selection();
            self.selection_path = path.to_owned();
        }
        let extend = modifiers.platform || modifiers.control;
        if modifiers.shift
            && let Some(listing) = self.listing_at(path)
            && let Some(a) = listing
                .entries
                .iter()
                .position(|e| Some(&e.name) == self.anchor.as_ref())
            && let Some(b) = listing.entries.iter().position(|e| e.name == name)
        {
            let range: Vec<_> = listing.entries[a.min(b)..=a.max(b)]
                .iter()
                .filter(|e| selectable(e))
                .map(|e| e.name.clone())
                .collect();
            if !extend {
                self.selected.clear();
            }
            self.selected.extend(range);
            return;
        }
        if extend {
            if !self.selected.remove(name) {
                self.selected.insert(name.to_owned());
            }
        } else {
            self.selected.clear();
            self.selected.insert(name.to_owned());
        }
        self.anchor = Some(name.to_owned());
    }

    fn set_cursor(&mut self, path: &str, name: Option<String>) {
        self.cursor_path = path.to_owned();
        self.cursor_name = name;
    }

    fn move_cursor(&mut self, path: &str, branch: Option<&str>) {
        let index = self.listing_at(path).and_then(|l| {
            branch
                .and_then(|name| l.entries.iter().position(|e| e.name == name))
                .or_else(|| (!l.entries.is_empty()).then_some(0))
        });
        self.set_cursor_index(path, index);
    }

    fn set_cursor_index(&mut self, path: &str, index: Option<usize>) {
        let name = index
            .and_then(|i| self.listing_at(path)?.entries.get(i))
            .map(|e| e.name.clone());
        self.set_cursor(path, name);
        if let Some(index) = index
            && let Some(scroll) = self.scroll.get(path)
        {
            scroll.scroll_to_item(index);
        }
    }
}

impl Desktop {
    pub(super) fn file_panel_folders(
        &self,
        id: FileId,
        width: f32,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let folders = &self.files[&id].folders;
        let paths = folders.columns();
        let error_column = folders
            .attempt
            .as_ref()
            .and_then(|a| a.path.as_deref())
            .filter(|p| paths.contains(p))
            .unwrap_or(&folders.listing.path);
        let p = self.palette;
        let mut columns = div()
            .id(("file-columns", id))
            .debug_selector(|| "file-columns".into())
            .flex_1()
            .min_h_0()
            .flex()
            .overflow_x_scroll()
            .track_scroll(&folders.columns_scroll);
        // Vertical wheel movement scrolls the folder under the pointer, never the columns.
        columns.style().restrict_scroll_to_axis = Some(true);
        let open_width = GRID_WIDTH.min(width - 18.).max(COLUMN_WIDTH);
        for (index, path) in paths.iter().copied().enumerate() {
            let open = path == folders.listing.path || paths.len() == 1;
            let details = open;
            let branch = paths
                .get(index + 1)
                .copied()
                .filter(|p| parent(p) == Some(path))
                .map(leaf);
            let listing = folders.listing_at(path);
            let attempt = if path == error_column && folders.attempt.is_some() {
                folders.attempt.as_ref()
            } else if let Some(ParentColumn::Pending(attempt)) = folders.parents.get(path) {
                Some(attempt)
            } else {
                None
            };
            // The open folder stands out with an accent frame and header; parents stay
            // on the panel surface.
            let mut column = div()
                .debug_selector(move || format!("file-column-{index}"))
                .map(|d| {
                    if open {
                        d.flex_1()
                            .min_w(px(open_width))
                            .bg(rgb(p.bg))
                            .border_1()
                            .border_color(rgb(p.accent))
                    } else {
                        d.w(px(COLUMN_WIDTH))
                            .flex_none()
                            .bg(rgb(p.panel))
                            .text_color(rgb(p.muted))
                            .when(index > 0, |d| d.border_l_1().border_color(rgb(p.line)))
                    }
                })
                .min_h_0()
                .flex()
                .flex_col();
            if !path.is_empty() {
                let header = grid_row(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(leaf(path).to_owned()),
                    details.then(|| (t("files.modified").into(), t("files.size").into())),
                    p,
                )
                .id(SharedString::from(format!(
                    "file-column-header-{id}-{index}"
                )))
                .debug_selector(move || format!("file-column-header-{index}"))
                .h(px(24.))
                // The rows below leave this room for their scrollbar.
                .when(details, |d| d.pr(px(SCROLLBAR_WIDTH)))
                .flex_none()
                .border_b_1()
                .border_color(rgb(p.line))
                .text_xs()
                .map(|d| {
                    if open {
                        d.bg(rgb(p.accent_fill))
                            .text_color(rgb(p.on_accent))
                            .font_weight(FontWeight::SEMIBOLD)
                    } else {
                        d.bg(rgb(p.session_header))
                    }
                })
                // A parent's header opens it; a child still loading is already on its way.
                .when(!open && folders.pending_child() != Some(path), |d| {
                    let target = path.to_owned();
                    d.cursor_pointer()
                        .hover(move |d| d.bg(rgb(p.selection)).text_color(rgb(p.fg)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.browse_files(id, Some(target.clone()), cx)
                        }))
                });
                column = column.child(header);
            }
            if let Some(attempt) = attempt {
                let label = match (&attempt.path, &attempt.error) {
                    (Some(target), Some(error)) => tr!("files.path_error", target, error),
                    (None, Some(error)) => error.clone(),
                    (Some(target), None) if target != path => tr!("files.loading_path", target),
                    _ => t("files.loading").to_owned(),
                };
                column = column.child(
                    status(label).debug_selector(move || format!("file-column-status-{index}")),
                );
            }
            if let Some(listing) = listing {
                if let Some(reason) = &listing.fallback {
                    column = column.child(status(tr!("files.fallback", reason)));
                }
                if !path.is_empty() && listing.entries.is_empty() && attempt.is_none() {
                    column = column.child(status(t("files.empty")));
                }
                let mut rows = div()
                    .id(SharedString::from(format!("file-rows-{id}-{path}")))
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .when_some(folders.scroll.get(path), |d, scroll| d.track_scroll(scroll));
                for entry in &listing.entries {
                    rows = rows.child(self.file_row(id, path, entry, branch, focused, details, cx));
                }
                column = column.child(div().flex_1().min_h_0().flex().child(rows).when_some(
                    folders.scroll.get(path),
                    |d, scroll| {
                        d.child(self.scrollbar(
                            format!("file-scrollbar-{index}"),
                            scroll,
                            Axis::Vertical,
                            cx,
                        ))
                    },
                ));
            }
            columns = columns.child(column);
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .border_1()
            .border_color(rgb(p.line))
            .child(columns)
            .child(self.scrollbar(
                "file-columns-scrollbar".into(),
                &folders.columns_scroll,
                Axis::Horizontal,
                cx,
            ))
    }

    /// One address bar; its folders are plain text that lights up under the pointer.
    pub(super) fn file_breadcrumbs(&self, id: FileId, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let folders = &self.files[&id].folders;
        let path = &folders.listing.path;
        let mut bar = div()
            .id(("file-path", id))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_x_scroll()
            .track_scroll(&folders.breadcrumb_scroll);
        if !path.is_empty() {
            for (index, target) in breadcrumbs(path).enumerate() {
                let target_path = target.to_owned();
                bar = bar.child(
                    self.button_base(format!("file-crumb-{index}"), cx, move |s, _, cx| {
                        s.browse_files(id, Some(target_path.clone()), cx)
                    })
                    .flex_none()
                    .px_1()
                    .py_0()
                    .rounded_sm()
                    .when(target == path, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(leaf(target).to_owned()),
                );
                if target != path {
                    bar = bar.child(
                        div()
                            .flex_none()
                            .child(UiIcon::ChevronRight.render(p.muted)),
                    );
                }
            }
        }
        div()
            .debug_selector(|| "file-path".into())
            .w_full()
            .h(px(30.))
            .flex_none()
            .flex()
            .items_center()
            .px_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.input))
            .text_sm()
            .child(bar)
    }

    fn file_row(
        &self,
        id: FileId,
        path: &str,
        entry: &Entry,
        branch: Option<&str>,
        focused: bool,
        details: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tab = &self.files[&id];
        let folders = &tab.folders;
        let selected = folders.selection_path == path && folders.selected.contains(&entry.name);
        // The folder that leads to the next column marks the path to the open folder.
        let branch = branch == Some(entry.name.as_str());
        let cursor = focused
            && folders.cursor_path == path
            && folders.cursor_name.as_ref() == Some(&entry.name);
        let name = entry.name.clone();
        let path = path.to_owned();
        let directory = entry.directory;
        let regular = entry.regular;
        let p = self.palette;
        let selector = format!("file-row-{path}/{name}");
        let label = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .child(entry_label(entry));
        let mut row = grid_row(
            label,
            details.then(|| (modified_label(entry.modified), size_label(entry))),
            p,
        )
        .id(SharedString::from(name.clone()))
        .debug_selector(move || selector.clone())
        .w_full()
        .h(px(ROW_HEIGHT))
        .border_b_1()
        .border_color(rgb(if cursor { p.accent } else { p.line }))
        .when(selected, |d| d.bg(rgb(p.selection)))
        .when(branch, |d| {
            d.bg(rgb(p.accent_fill))
                .text_color(rgb(p.on_accent))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(directory || regular, |d| {
            d.cursor_pointer().hover(move |d| {
                d.bg(rgb(if branch {
                    p.accent_fill
                } else if selected {
                    p.selection
                } else {
                    p.hover
                }))
            })
        })
        // Narrow parent columns keep the arrow that points to the next column.
        .when(directory && !details, |d| {
            let color = if branch { p.on_accent } else { p.fg };
            d.child(div().pr_2().child(UiIcon::ChevronRight.render(color)))
        });
        if regular {
            let (folder, file) = (path.clone(), name.clone());
            row = row.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, _, _, cx| {
                    s.request_file_open(id, &folder, &file);
                    cx.notify();
                }),
            );
            let (path, name) = (path.clone(), name.clone());
            row = row.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, _| {
                    if s.dialog.is_none()
                        && let Some(tab) = s.files.get_mut(&id)
                    {
                        tab.pressed = Some((path.clone(), name.clone(), e.position));
                    }
                }),
            );
        }
        row.on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
            let Some(tab) = s.files.get_mut(&id) else {
                return;
            };
            if s.dialog.is_some() || tab.dragged {
                return;
            }
            let folders = &mut tab.folders;
            folders.set_cursor(&path, Some(name.clone()));
            let m = e.modifiers();
            // A modified click selects a folder for deletion instead of opening it.
            if directory && !(m.shift || m.control || m.platform) {
                s.browse_files(
                    id,
                    Some(sftp::child_path(&path, &name).expect("validated folder")),
                    cx,
                );
            } else if directory || regular {
                folders.select(&path, &name, m);
                if regular && e.click_count() == 2 && m == Modifiers::default() {
                    s.request_file_open(id, &path, &name);
                }
            }
            cx.notify();
        }))
    }

    pub(super) fn file_arrows(
        &mut self,
        id: FileId,
        key: &Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let folders = &mut self.files.get_mut(&id).unwrap().folders;
        let paths = folders.columns();
        let index = paths
            .iter()
            .position(|p| *p == folders.cursor_path)
            .unwrap_or(paths.len() - 1);
        let path = paths[index].to_owned();
        let cursor = (folders.cursor_path == path)
            .then_some(folders.cursor_name.as_deref())
            .flatten();
        match key.key.as_str() {
            "up" | "down" => {
                if let Some(listing) = folders.listing_at(&path)
                    && !listing.entries.is_empty()
                {
                    let entries = &listing.entries;
                    let last = entries.len() - 1;
                    let at = cursor.and_then(|name| entries.iter().position(|e| e.name == name));
                    let next = if key.key == "up" {
                        at.map_or(last, |i| i.saturating_sub(1))
                    } else {
                        at.map_or(0, |i| (i + 1).min(last))
                    };
                    let entry = &entries[next];
                    let name = entry.name.clone();
                    let (regular, directory) = (entry.regular, entry.directory);
                    folders.set_cursor_index(&path, Some(next));
                    // Plain arrows select files; shift also extends over folders.
                    if (regular && !(key.modifiers.control || key.modifiers.platform))
                        || ((regular || directory) && key.modifiers.shift)
                    {
                        folders.select(&path, &name, key.modifiers);
                    }
                }
            }
            "left" => {
                if let Some(previous) = index.checked_sub(1).map(|i| paths[i].to_owned()) {
                    folders.move_cursor(&previous, Some(leaf(&path)));
                } else if let Some(parent) = parent(&path) {
                    self.browse_files(id, Some(parent.to_owned()), cx);
                }
            }
            "right" => {
                let next = paths.get(index + 1).copied();
                let folder = cursor
                    .filter(|name| {
                        folders.listing_at(&path).is_some_and(|l| {
                            l.entries.iter().any(|e| e.directory && e.name == *name)
                        })
                    })
                    .and_then(|name| sftp::child_path(&path, name).ok());
                if let Some(child) = folder.as_deref()
                    && Some(child) != next
                {
                    self.browse_files(id, Some(child.to_owned()), cx);
                } else if let Some(next) = next {
                    let next = next.to_owned();
                    let branch = paths.get(index + 2).map(|p| leaf(p).to_owned());
                    folders.move_cursor(&next, branch.as_deref());
                }
            }
            _ => return false,
        }
        true
    }
}

/// One grid line: the name cell, then modification time and size cells on the right.
fn grid_row(name: Div, details: Option<(SharedString, SharedString)>, p: Palette) -> Div {
    let row = div().min_w_0().flex().items_center().child(
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .px_2()
            .child(name),
    );
    let Some((modified, size)) = details else {
        return row;
    };
    let cell = |width: f32| {
        div()
            .w(px(width))
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .px_2()
            .border_l_1()
            .border_color(rgb(p.line))
            .text_xs()
            .text_color(rgb(p.muted))
    };
    row.child(cell(MODIFIED_WIDTH).child(div().truncate().child(modified)))
        .child(
            cell(SIZE_WIDTH)
                .justify_end()
                .child(div().truncate().child(size)),
        )
}

/// Folders are marked before their name so they stand apart from files.
fn entry_label(entry: &Entry) -> String {
    if entry.directory {
        format!("📁 {}", entry.name)
    } else {
        entry.name.clone()
    }
}

fn modified_label(modified: Option<u64>) -> SharedString {
    modified
        .and_then(|secs| chrono::DateTime::from_timestamp(i64::try_from(secs).ok()?, 0))
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
        .into()
}

/// Folder sizes from servers are block counts, so only files show a size.
fn size_label(entry: &Entry) -> SharedString {
    match (entry.directory, entry.size) {
        (true, _) => "—".into(),
        (false, Some(size)) => byte_size(size).into(),
        (false, None) => SharedString::default(),
    }
}

pub(super) fn byte_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit < UNITS.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value < 10. {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

fn status(label: impl Into<SharedString>) -> Div {
    div()
        .px_2()
        .py_1()
        .flex_none()
        .text_xs()
        .child(label.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(path: &str, names: &[&str]) -> Listing {
        Listing {
            path: path.into(),
            entries: names
                .iter()
                .map(|name| Entry {
                    name: (*name).into(),
                    directory: true,
                    regular: false,
                    size: None,
                    modified: None,
                })
                .collect(),
            fallback: None,
        }
    }

    #[::core::prelude::v1::test]
    fn removal_reloads_the_folder_that_held_the_removed_entries() {
        let mut folders = Folders {
            listing: folder("/work/inner/deep", &[]),
            ..Default::default()
        };
        folders.parents.insert(
            "/work".into(),
            ParentColumn::Ready(folder("/work", &["inner", "other"])),
        );
        folders.select("/work", "other", Modifiers::default());
        assert_eq!(folders.after_remove(&["/work/other".into()]), None);
        assert!(folders.selection().is_empty());
        assert!(!folders.parents.contains_key("/work"));

        folders.select("/work/inner/deep", "x", Modifiers::default());
        assert_eq!(
            folders.after_remove(&["/work/inner".into()]),
            Some("/work".into())
        );
        assert_eq!(folders.selection(), ["/work/inner/deep/x"]);
        assert_eq!(folders.after_remove(&["/work/inner/deep/x".into()]), None);
        assert!(folders.selection().is_empty());
        assert_eq!(folders.after_remove(&[]), None);
    }

    #[::core::prelude::v1::test]
    fn created_and_renamed_entries_are_selected_and_moved_folders_reopen() {
        let mut folders = Folders {
            listing: folder("/work/inner", &["deep"]),
            ..Default::default()
        };
        folders.parents.insert(
            "/work".into(),
            ParentColumn::Ready(folder("/work", &["inner", "other"])),
        );
        folders.reveal("/work/inner/new");
        assert_eq!(folders.selection(), ["/work/inner/new"]);
        assert_eq!(folders.cursor_path, "/work/inner");
        assert!(folders.parents.contains_key("/work"));

        assert_eq!(folders.after_rename("/work/other", "/work/else"), None);
        assert_eq!(folders.selection(), ["/work/else"]);
        assert!(!folders.parents.contains_key("/work"));

        assert_eq!(
            folders.after_rename("/work/inner", "/work/outer"),
            Some("/work/outer".into())
        );
        folders.listing = folder("/work/inner/deep/x", &[]);
        assert_eq!(
            folders.after_rename("/work/inner", "/work/outer"),
            Some("/work/outer/deep/x".into())
        );
        // A sibling that only shares the prefix is not the open folder's ancestor.
        assert_eq!(folders.after_rename("/work/in", "/work/on"), None);
        assert_eq!(folders.selection(), ["/work/on"]);
    }

    #[::core::prelude::v1::test]
    fn grid_cells_mark_folders_and_size_only_files() {
        let mut entry = folder("/", &["src"]).entries.remove(0);
        entry.size = Some(4096);
        assert_eq!(entry_label(&entry), "📁 src");
        assert_eq!(size_label(&entry), "—");
        entry.directory = false;
        entry.regular = true;
        assert_eq!(entry_label(&entry), "src");
        assert_eq!(size_label(&entry), "4.0 KB");
        entry.size = None;
        assert_eq!(size_label(&entry), "");
        assert_eq!(
            [0, 1023, 1536, 10 * 1024 * 1024, 5 << 40, u64::MAX].map(byte_size),
            ["0 B", "1023 B", "1.5 KB", "10 MB", "5.0 TB", "16777216 TB"]
        );
        assert_eq!(modified_label(None), "");
        assert_eq!(
            modified_label(Some(1_700_000_000)).len(),
            "2023-11-14 22:13".len()
        );
    }
}
