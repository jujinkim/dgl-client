use crate::size_claim::{Claims, expected_report_error};
use crate::snackbar::{Severity, SnackbarDuration, SnackbarRequest};
use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point as CellPoint, Side},
    selection::{Selection, SelectionType},
    term::{ClipboardType, Config, Osc52, TermMode, cell::Flags},
    vte::ansi::{Color, CursorShape, Processor},
};
use dgl_core::connection::{Action, Connection, State};
use dgl_core::flow::{OutputEvent, OutputKind};
use dgl_core::input::{Modifiers as KeyModifiers, TerminalShortcut};
use dgl_core::scroll::{PageScroll, ScrollAssist};
use gpui::{prelude::*, *};
use std::{
    collections::HashSet,
    ops::Range,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
mod font_size;
pub mod fonts;
mod input;
mod links;
pub(crate) use links::{Link, LinkClick, SelectionRequest};
#[cfg(test)]
mod input_tests;
mod paint;
mod window;
use input::{
    Admission, InputBacklog, ScrollAccumulator, button_code, key_sequence, mouse_modifiers,
    mouse_sequence,
};
use paint::{CellLayer, Run, Runs, paint_grid};
pub use window::WindowTerminal;
/// Replies that the renderer forwards bypass `Terminal::send` so an idle screen
/// answering a query never claims the tmux window's size.
///
/// OSC 52 clipboard writes wait in `clipboard` until the output that carried them is
/// applied: only live output may set the system clipboard (`Terminal::apply_output`).
#[derive(Clone)]
struct Listener(Arc<Connection>, Option<String>, ClipboardSlot);
impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(text) => {
                if let Some(t) = self
                    .0
                    .target()
                    .filter(|t| self.1.as_ref().is_none_or(|id| id == &t.pane_id))
                    && forward_pty_reply(&t.pane_id, &text)
                {
                    let _ = self.0.input(t, text.into_bytes());
                }
            }
            // Writes only: `Osc52::OnlyCopy` never lets the remote read the clipboard back.
            Event::ClipboardStore(kind, text) if text.len() <= MAX_CLIPBOARD_STORE => {
                if let Ok(mut slot) = self.2.lock() {
                    *slot = Some((kind, text));
                }
            }
            _ => {}
        }
    }
}
fn forward_pty_reply(pane: &str, reply: &str) -> bool {
    // tmux answers DA1, DA2 and standard status/cursor queries itself. Control
    // clients also see the queries, but a second reply can reach the next prompt.
    pane == "shell"
        || !matches!(
            reply.as_bytes(),
            [0x1b, b'[', b'?' | b'>', .., b'c'] | b"\x1b[0n" | [0x1b, b'[', b'0'..=b'9', .., b'R']
        )
}
/// Largest OSC 52 text (decoded UTF-8 bytes) a remote program may put on the clipboard.
const MAX_CLIPBOARD_STORE: usize = dgl_core::connection::MAX_CLIPBOARD_TEXT;
/// The latest OSC 52 write parsed from the output being applied.
type ClipboardSlot = Arc<Mutex<Option<(ClipboardType, String)>>>;
/// How a completed request relates to this terminal's input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputCompletion {
    /// Not an input or claim of this terminal.
    Other,
    /// User input; a failure is reported once as an input rejection.
    Input,
    /// A size claim, or a pointer report queued behind one that failed only because
    /// the claim changed the grid: never reported.
    Quiet,
    /// A focus claim that failed for want of a transport: silent, and sent again
    /// once the connection is `Ready` (`size_claim::FocusClaims::defer`).
    DeferFocus,
}
struct GridSize(usize, usize);
impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.1
    }
    fn screen_lines(&self) -> usize {
        self.1
    }
    fn columns(&self) -> usize {
        self.0
    }
}
pub struct Terminal {
    pub connection: Arc<Connection>,
    pane_id: Option<String>,
    term: Term<Listener>,
    parser: Processor,
    clipboard: ClipboardSlot,
    focus: FocusHandle,
    font_size: f32,
    /// Shared with the window so pane painting and the size requested from tmux agree.
    face: fonts::TerminalFace,
    glyphs: paint::GlyphCache,
    owner: Option<WeakEntity<WindowTerminal>>,
    bounds: Bounds<Pixels>,
    marked: String,
    marked_target: Option<Option<(u64, u64, String, u64)>>,
    selection: Range<usize>,
    dragging: bool,
    /// Text of the local selection when its drag ended. Programs redraw over a selection
    /// (erase line/screen), which drops it; copy then still gets what the user selected.
    selected_text: Option<String>,
    mouse_button: Option<MouseButton>,
    last_mouse: Option<(CellPoint, u8)>,
    scroll: ScrollAccumulator,
    /// `terminalScrollAssist`, copied from the window terminal every tick.
    pub scroll_assist: ScrollAssist,
    page_scroll: PageScroll,
    /// Last assisted page key (true is PageUp), its press count and time, shown as a fading hint.
    page_hint: Option<(bool, u64, Instant)>,
    displayed_pane: Option<String>,
    snapshot_modes: Option<TermMode>,
    pub enabled: bool,
    pointer_enabled: bool,
    #[cfg(test)]
    pub sent: Vec<Vec<u8>>,
    pub notice: Option<SnackbarRequest>,
    input_requests: HashSet<u64>,
    /// Keys held while `INPUT_IN_FLIGHT` requests are unanswered.
    backlog: InputBacklog,
    /// Hover reports and pointer events behind a size claim can refer to the
    /// previous grid. Only their expected geometry races are silent.
    claimed_reports: HashSet<u64>,
    claims: Claims,
    pub modifiers: KeyModifiers,
    modifier_target: Option<(u64, u64, String, u64)>,
    modifier_phase: Option<dgl_core::connection::Phase>,
}
impl Terminal {
    #[cfg(test)]
    pub fn new(
        connection: Arc<Connection>,
        font_size: i32,
        scrollback: i32,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(
            connection,
            None,
            Claims::default(),
            font_size,
            scrollback,
            cx,
        )
    }
    fn build(
        connection: Arc<Connection>,
        pane_id: Option<String>,
        claims: Claims,
        font_size: i32,
        scrollback: i32,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = Config {
            scrolling_history: scrollback.clamp(100, 10000) as usize,
            osc52: Osc52::OnlyCopy,
            ..Default::default()
        };
        let clipboard = ClipboardSlot::default();
        let term = Term::new(
            config,
            &GridSize(80, 24),
            Listener(connection.clone(), pane_id.clone(), clipboard.clone()),
        );
        Self {
            connection,
            pane_id,
            term,
            parser: Processor::new(),
            clipboard,
            focus: cx.focus_handle(),
            font_size: font_size.clamp(10, 28) as f32,
            face: fonts::TerminalFace::default(),
            glyphs: paint::GlyphCache::default(),
            owner: None,
            bounds: Bounds::default(),
            marked: String::new(),
            marked_target: None,
            selection: 0..0,
            dragging: false,
            selected_text: None,
            mouse_button: None,
            last_mouse: None,
            scroll: ScrollAccumulator::default(),
            scroll_assist: ScrollAssist::default(),
            page_scroll: PageScroll::default(),
            page_hint: None,
            displayed_pane: None,
            snapshot_modes: None,
            enabled: true,
            pointer_enabled: true,
            #[cfg(test)]
            sent: Vec::new(),
            notice: None,
            input_requests: HashSet::new(),
            backlog: InputBacklog::default(),
            claimed_reports: HashSet::new(),
            claims,
            modifiers: KeyModifiers::default(),
            modifier_target: None,
            modifier_phase: None,
        }
    }
    fn input_modes(&self) -> TermMode {
        self.snapshot_modes.unwrap_or(*self.term.mode())
    }
    fn begin_snapshot(&mut self, pane: &str, reset: &[u8]) {
        if self.displayed_pane.as_deref() != Some(pane) {
            self.snapshot_modes = None;
            self.selected_text = None;
        } else if self.snapshot_modes.is_none() {
            self.snapshot_modes = Some(*self.term.mode());
        }
        self.dragging = false;
        self.mouse_button = None;
        self.last_mouse = None;
        self.scroll = ScrollAccumulator::default();
        // A resize or moving a tab must not discard local history/scroll position.
        // Reset terminal modes, then restore the primary grid's history and clear only its viewport.
        let same_pane = self.displayed_pane.as_deref() == Some(pane);
        let saved = if same_pane {
            if self.term.mode().contains(TermMode::ALT_SCREEN) {
                self.term.swap_alt();
            }
            let empty = alacritty_terminal::grid::Grid::new(
                self.term.screen_lines(),
                self.term.columns(),
                0,
            );
            Some(std::mem::replace(self.term.grid_mut(), empty))
        } else {
            None
        };
        self.parser = Processor::new();
        self.parser.advance(&mut self.term, reset);
        if let Some(mut grid) = saved {
            grid.cursor = Default::default();
            grid.reset_region(Line(0)..);
            grid.saved_cursor = Default::default();
            *self.term.grid_mut() = grid;
        }
        self.displayed_pane = Some(pane.into());
    }
    /// Applies one pane output event. A program's OSC 52 copy reaches the system clipboard
    /// only from live output: snapshots replay earlier screens, so their writes are stale.
    fn apply_output(&mut self, e: &OutputEvent, cx: &App) {
        match e.kind {
            OutputKind::Resize => self
                .term
                .resize(GridSize(e.size.columns as usize, e.size.rows as usize)),
            OutputKind::ResetBegin => self.begin_snapshot(&e.target.pane_id, &e.bytes),
            OutputKind::ResetEnd => {
                self.parser.advance(&mut self.term, &e.bytes);
                self.snapshot_modes = None;
            }
            OutputKind::ResetChunk | OutputKind::Live => {
                self.parser.advance(&mut self.term, &e.bytes)
            }
        }
        let store = self.clipboard.lock().ok().and_then(|mut slot| slot.take());
        if e.kind == OutputKind::Live
            && let Some((kind, text)) = store
        {
            match kind {
                ClipboardType::Clipboard => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                ClipboardType::Selection => cx.write_to_primary(ClipboardItem::new_string(text)),
                // Windows and macOS have no primary selection.
                #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
                ClipboardType::Selection => {}
            }
        }
    }
    /// User input: keys, IME commits, pastes, shortcuts and pointer buttons/wheel.
    pub fn send(&mut self, bytes: Vec<u8>) {
        self.send_input(bytes, true);
    }
    /// `claim` is false for pointer motion: hovering is not operating the screen.
    fn send_input(&mut self, bytes: Vec<u8>, claim: bool) {
        if self.enabled {
            self.queue_input(bytes, claim, &self.connection.state());
        }
    }
    /// Preserve key/paste ordering and use only the destination in the checked snapshot.
    fn queue_input(&mut self, bytes: Vec<u8>, claim: bool, state: &State) {
        #[cfg(test)]
        self.sent.push(bytes.clone());
        // Nothing typed during a check may enter the desktop backlog, even if
        // the same pane is still current once the check completes.
        let Some(target) = state.input_target().filter(|_| state.accepts_input()) else {
            if claim {
                self.notice = Some(SnackbarRequest::input_error(dgl_core::Error::NotReady));
            }
            return;
        };
        if self
            .pane_id
            .as_ref()
            .is_some_and(|id| id != &target.pane_id)
        {
            if claim {
                self.notice = Some(SnackbarRequest::input_error(
                    dgl_core::Error::StaleGeneration,
                ));
            }
            return;
        }
        match self
            .backlog
            .admit(&target, bytes, claim, self.input_requests.len())
        {
            Admission::Send(bytes) => self.dispatch(target, bytes, claim),
            Admission::Held | Admission::Skipped => {}
            Admission::Overflow => {
                self.notice = Some(SnackbarRequest::input_error(dgl_core::Error::QueueFull));
            }
        }
    }
    fn dispatch(&mut self, t: dgl_core::flow::PaneTarget, bytes: Vec<u8>, claim: bool) {
        // Queued before the input, so the core resizes the window first.
        if claim {
            self.claims.before_input(&self.connection);
        }
        let report = (!claim || self.claims.pending()) && input::pointer_report(&bytes);
        crate::cadence::wake();
        match self.connection.input(t, bytes) {
            Ok(id) => {
                self.input_requests.insert(id);
                if report {
                    self.claimed_reports.insert(id);
                }
            }
            // QueueFull, Closed and failed user input are still reported.
            Err(e) if report && expected_report_error(Some(&e)) => {}
            Err(e) => self.notice = Some(SnackbarRequest::input_error(e)),
        }
    }
    fn input_identity(&self) -> Option<(u64, u64, String, u64)> {
        self.connection.target().map(|t| {
            (
                t.connection,
                t.generation.connection,
                t.pane_id,
                t.generation.pane,
            )
        })
    }
    pub fn sync_modifiers(&mut self) {
        let next = self.input_identity();
        let state = self.connection.state();
        let size_change = state.phase == dgl_core::connection::Phase::Restoring && state.resizing;
        let phase = if size_change {
            self.modifier_phase.clone()
        } else {
            Some(state.phase.clone())
        };
        if self.modifier_target != next || self.modifier_phase != phase || !self.enabled {
            self.modifiers = KeyModifiers::default();
        }
        self.modifier_target = next;
        self.modifier_phase = phase;
    }
    pub fn shortcut(&mut self, shortcut: TerminalShortcut) {
        self.sync_modifiers();
        if !self.enabled {
            return;
        }
        match shortcut {
            TerminalShortcut::Modifier(m) => self.modifiers.toggle(m),
            TerminalShortcut::Key(k) => {
                if let Some(bytes) = k.encode(
                    self.modifiers,
                    self.input_modes().contains(TermMode::APP_CURSOR),
                ) {
                    self.modifiers = KeyModifiers::default();
                    self.send(bytes);
                }
            }
        }
    }
    fn commit_keyboard(&mut self, key: &str, text: Option<&str>, physical: KeyModifiers) {
        self.sync_modifiers();
        if !self.enabled {
            return;
        }
        if let Some(bytes) = dgl_core::input::encode_key(
            key,
            text,
            self.modifiers.union(physical),
            self.input_modes().contains(TermMode::APP_CURSOR),
        ) {
            self.modifiers = KeyModifiers::default();
            self.send(bytes);
        } else {
            self.notice = Some(
                SnackbarRequest::new(
                    dgl_core::i18n::t("terminal.unencodable_shortcut"),
                    SnackbarDuration::Short,
                )
                .with_severity(Severity::Caution),
            );
        }
    }
    pub fn complete(&mut self, id: u64, error: Option<&dgl_core::Error>) -> InputCompletion {
        let report = self.claimed_reports.remove(&id);
        let completion = match self.input_requests.remove(&id) {
            true if report && expected_report_error(error) => InputCompletion::Quiet,
            true => InputCompletion::Input,
            false => return InputCompletion::Other,
        };
        if completion == InputCompletion::Input && error.is_some() {
            self.backlog.discard();
            return completion;
        }
        let state = self.connection.state();
        let target = state.input_target().filter(|t| {
            state.accepts_input() && self.pane_id.as_ref().is_none_or(|id| id == &t.pane_id)
        });
        match self
            .backlog
            .release(target.as_ref(), self.input_requests.len())
        {
            Ok(Some((bytes, claim))) => self.dispatch(target.unwrap(), bytes, claim),
            Ok(None) => {}
            Err(()) => {
                self.notice = Some(SnackbarRequest::input_error(if state.accepts_input() {
                    dgl_core::Error::StaleGeneration
                } else {
                    dgl_core::Error::NotReady
                }));
            }
        }
        completion
    }
    pub fn set_font(&mut self, n: i32) {
        self.font_size = n.clamp(10, 28) as f32;
    }
    pub fn set_face(&mut self, face: fonts::TerminalFace) {
        self.face = face;
    }
    /// Sets the size and face to paint with; true when either changed. Neither change
    /// notifies, so the caller must not reuse this terminal's previous paint.
    fn restyle(&mut self, font_size: i32, face: &fonts::TerminalFace) -> bool {
        let before = self.font_size;
        self.set_font(font_size);
        let changed = before != self.font_size || self.face != *face;
        if changed {
            self.set_face(face.clone());
        }
        changed
    }
    fn cell_size(&self) -> (f32, f32) {
        self.face.cell_size(self.font_size)
    }
    fn point(&self, p: Point<Pixels>) -> CellPoint {
        let (w, h) = self.cell_size();
        let col = ((f32::from(p.x - self.bounds.left()) / w).floor() as i32)
            .clamp(0, self.term.columns() as i32 - 1);
        let row = ((f32::from(p.y - self.bounds.top()) / h).floor() as i32)
            .clamp(0, self.term.screen_lines() as i32 - 1);
        CellPoint::new(
            Line(row - self.term.grid().display_offset() as i32),
            Column(col as usize),
        )
    }
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            cx.stop_propagation();
            return;
        }
        let k = &e.keystroke;
        if !self.marked.is_empty() {
            return;
        }
        if crate::platform::app_shortcut_for(k) == Some(crate::platform::AppShortcut::Copy) {
            // The visible selection wins; a redraw may have erased it since the drag ended.
            if let Some(text) = self
                .term
                .selection_to_string()
                .filter(|t| !t.is_empty())
                .or_else(|| self.selected_text.clone())
            {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            cx.stop_propagation();
            return;
        }
        if crate::platform::app_shortcut_for(k) == Some(crate::platform::AppShortcut::Paste) {
            if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                let bytes = input::paste_bytes(
                    &text,
                    self.input_modes().contains(TermMode::BRACKETED_PASTE),
                );
                self.send(bytes);
            }
            cx.stop_propagation();
            return;
        }
        if crate::platform::terminal_app_shortcut(k) {
            // Let the containing app handle its shortcuts without sending a
            // control byte to the remote shell first.
            return;
        }
        self.sync_modifiers();
        if let Some(bytes) = key_sequence(k, self.input_modes()) {
            if self.modifiers == KeyModifiers::default() {
                self.send(bytes);
            } else {
                self.commit_keyboard(
                    &k.key,
                    k.key_char.as_deref(),
                    KeyModifiers {
                        control: k.modifiers.control,
                        shift: k.modifiers.shift,
                        alt: k.modifiers.alt,
                    },
                );
            }
            cx.stop_propagation();
            cx.notify();
        }
    }
    fn mouse_active(&self, modifiers: Modifiers) -> bool {
        self.enabled && !modifiers.shift && self.term.mode().intersects(TermMode::MOUSE_MODE)
    }
    fn mouse_report(&mut self, p: Point<Pixels>, code: u8, release: bool, modifiers: Modifiers) {
        if !self.enabled
            || !self.pointer_enabled
            || self.connection.state().resizing
            || self.connection.state().checking
        {
            return;
        }
        let mut cell = self.point(p);
        cell.line.0 += self.term.grid().display_offset() as i32;
        let state = (cell, (code & !32) + mouse_modifiers(modifiers));
        if code & 32 != 0 && self.last_mouse == Some(state) {
            return;
        }
        if let Some(bytes) = mouse_sequence(
            *self.term.mode(),
            cell.column.0,
            cell.line.0 as usize,
            code,
            release,
            modifiers,
        ) {
            self.send_input(bytes, code & 32 == 0);
            self.last_mouse = if release { None } else { Some(state) };
        }
    }
    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled
            || !self.pointer_enabled
            || self.connection.state().resizing
            || self.connection.state().checking
        {
            return;
        }
        let Some(code) = button_code(e.button) else {
            return;
        };
        window.focus(&self.focus);
        // A right press on an existing local selection belongs to the menu, even
        // if Shift was released after selecting in a mouse-tracking application.
        if e.button == MouseButton::Right && self.request_selection_menu(e.position, cx) {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if self.click_link(e, cx) {
            cx.stop_propagation();
            return;
        }
        if let Some(id) = self.pane_id.as_ref()
            && self.connection.state().pane.as_ref() != Some(id)
        {
            // Clicking a pane operates this screen like input does.
            self.claims.before_input(&self.connection);
            let _ = self
                .connection
                .action(Action::SelectPane { id: id.clone() });
            cx.notify();
            return;
        }
        // Any press here starts over: a new selection, or a click that clears it.
        self.selected_text = None;
        if self.mouse_active(e.modifiers) {
            self.dragging = false;
            self.term.selection = None;
            self.mouse_button = Some(e.button);
            self.mouse_report(e.position, code, false, e.modifiers);
        } else if e.button == MouseButton::Left {
            self.dragging = true;
            self.term.selection = Some(Selection::new(
                SelectionType::Simple,
                self.point(e.position),
                Side::Left,
            ));
        }
        cx.notify();
    }
    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled
            || !self.pointer_enabled
            || self.connection.state().resizing
            || self.connection.state().checking
        {
            return;
        }
        if self.dragging && e.pressed_button == Some(MouseButton::Left) {
            let p = self.point(e.position);
            if let Some(s) = self.term.selection.as_mut() {
                s.update(p, Side::Right);
            }
            cx.notify();
            return;
        }
        if !self.bounds.contains(&e.position) {
            self.last_mouse = None;
            return;
        }
        if !self.mouse_active(e.modifiers) {
            self.last_mouse = None;
            return;
        }
        let mode = self.term.mode();
        let button = e.pressed_button.filter(|b| self.mouse_button == Some(*b));
        if e.pressed_button.is_some() && button.is_none() {
            return;
        }
        if mode.contains(TermMode::MOUSE_MOTION)
            || (mode.contains(TermMode::MOUSE_DRAG) && button.is_some())
        {
            self.mouse_report(
                e.position,
                32 + button.and_then(button_code).unwrap_or(3),
                false,
                e.modifiers,
            );
        }
    }
    fn mouse_up(&mut self, e: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if e.button == MouseButton::Left && self.dragging {
            self.dragging = false;
            self.selected_text = self.term.selection_to_string().filter(|t| !t.is_empty());
        }
        if self.mouse_button == Some(e.button) {
            self.mouse_button = None;
            // Finish a remote press even if Shift was pressed or the pointer left the grid.
            if let Some(code) = button_code(e.button) {
                self.mouse_report(e.position, code, true, e.modifiers);
            }
        }
    }
    /// The scroll assist applies to this pane: always, or while a supported CLI runs in it.
    fn assists_scroll(&self) -> bool {
        match self.scroll_assist {
            ScrollAssist::Auto => {
                let state = self.connection.state();
                let pane = self.pane_id.as_deref().or(state.pane.as_deref());
                pane.is_some_and(|pane| {
                    dgl_core::scroll::cli_in_pane(
                        &state.agents,
                        &state.remote.panes,
                        pane,
                        dgl_core::agent::now_ms(),
                    )
                })
            }
            mode => mode.applies(false),
        }
    }
    fn scroll_wheel(&mut self, e: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(delta) = font_wheel_delta(e) {
            self.scroll = ScrollAccumulator::default();
            if let Some(owner) = &self.owner {
                let _ = owner.update(cx, |t, cx| {
                    t.font.adjust(delta);
                    cx.notify();
                });
            }
            cx.stop_propagation();
            return;
        }
        if !self.enabled
            || !self.pointer_enabled
            || self.connection.state().resizing
            || self.connection.state().checking
        {
            return;
        }
        let mode = *self.term.mode();
        let [horizontal, vertical] =
            self.scroll
                .steps(e.delta, e.touch_phase, self.cell_size(), mode, e.modifiers);
        if matches!(e.touch_phase, TouchPhase::Started) {
            self.page_scroll.reset();
        }
        if self.mouse_active(e.modifiers) {
            for (steps, positive, negative) in [(vertical, 64, 65), (horizontal, 66, 67)] {
                // One write per wheel event avoids flooding the connection request queue.
                let mut cell = self.point(e.position);
                cell.line.0 += self.term.grid().display_offset() as i32;
                if steps != 0
                    && let Some(bytes) = mouse_sequence(
                        mode,
                        cell.column.0,
                        cell.line.0 as usize,
                        if steps > 0 { positive } else { negative },
                        false,
                        e.modifiers,
                    )
                {
                    self.send(
                        bytes.repeat(
                            (steps.unsigned_abs() as usize)
                                .min(dgl_core::input::MAX_INPUT / bytes.len()),
                        ),
                    );
                }
            }
        } else if !e.modifiers.shift && mode.contains(TermMode::ALT_SCREEN) && self.assists_scroll()
        {
            // Agent CLIs read Up/Down as prompt history; PageUp/PageDown scrolls them.
            let pages = self.page_scroll.pages(
                vertical,
                self.term.screen_lines(),
                dgl_core::agent::now_ms(),
            );
            if pages != 0 {
                self.send(PageScroll::bytes(pages));
                let count = self.page_hint.map_or(0, |(_, count, _)| count + 1);
                self.page_hint = Some((pages > 0, count, Instant::now()));
            }
        } else if !e.modifiers.shift
            && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
        {
            if vertical != 0 {
                let key = Keystroke {
                    key: if vertical > 0 { "up" } else { "down" }.into(),
                    modifiers: Modifiers::default(),
                    key_char: None,
                };
                let bytes = key_sequence(&key, mode).unwrap();
                self.send(
                    bytes.repeat(
                        (vertical.unsigned_abs() as usize)
                            .min(dgl_core::input::MAX_INPUT / bytes.len()),
                    ),
                );
            }
        } else {
            self.term.scroll_display(Scroll::Delta(vertical));
        }
        cx.stop_propagation();
        cx.notify();
    }
}
impl Focusable for Terminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl EntityInputHandler for Terminal {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let chars: Vec<u16> = self.marked.encode_utf16().collect();
        let start = r.start.min(chars.len());
        let end = r.end.min(chars.len()).max(start);
        *actual = Some(start..end);
        Some(String::from_utf16_lossy(&chars[start..end]))
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.selection.clone(),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        if self.marked.is_empty() {
            None
        } else {
            Some(0..self.marked.encode_utf16().count())
        }
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_target = None;
        self.marked.clear();
        self.selection = 0..0;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let origin = self.marked_target.take();
        self.marked.clear();
        self.selection = 0..0;
        if origin.is_some_and(|origin| origin != self.input_identity()) {
            self.sync_modifiers();
            self.notice = Some(
                SnackbarRequest::new(
                    dgl_core::i18n::t("input.cancelled_target_changed"),
                    SnackbarDuration::Short,
                )
                .with_severity(Severity::Caution),
            );
            cx.notify();
            return;
        }
        if !text.is_empty() {
            self.commit_keyboard("text", Some(text), KeyModifiers::default());
        }
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.marked_target.is_none() {
            self.marked_target = Some(self.input_identity());
        }
        self.marked = text.into();
        self.selection = selected.unwrap_or_else(|| {
            let n = text.encode_utf16().count();
            n..n
        });
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (w, h) = self.cell_size();
        let p = self.term.renderable_content().cursor.point;
        Some(Bounds::new(
            point(
                self.bounds.left() + px(p.column.0 as f32 * w),
                self.bounds.top() + px(p.line.0.max(0) as f32 * h),
            ),
            size(px(w.max(self.marked.chars().count() as f32 * w)), px(h)),
        ))
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(0)
    }
}
fn font_wheel_delta(e: &ScrollWheelEvent) -> Option<i32> {
    let vertical = match e.delta {
        ScrollDelta::Pixels(p) => f32::from(p.y),
        ScrollDelta::Lines(p) => p.y,
    };
    (e.modifiers.control && vertical.is_finite() && vertical != 0.)
        .then(|| if vertical > 0. { 1 } else { -1 })
}
pub const DEFAULT_BACKGROUND: u32 = 0x11151b;
/// The 0xRRGGBB value of a cell colour.
fn color(c: Color) -> u32 {
    const PALETTE: [u32; 16] = [
        0x11151b, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x8acdd0, 0xd8dee9, 0x596273,
        0xff7a85, 0xb2e28d, 0xffd68a, 0x82c7ff, 0xe29bff, 0xa8e5e7, 0xffffff,
    ];
    match c {
        Color::Spec(c) => (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32,
        Color::Named(n) => {
            let i = n as usize;
            if i < 16 {
                PALETTE[i]
            } else if i == 257 {
                DEFAULT_BACKGROUND
            } else {
                0xd8dee9
            }
        }
        Color::Indexed(i) => {
            let i = i as usize;
            if i < 16 {
                PALETTE[i]
            } else if i >= 232 {
                ((8 + (i - 232) * 10) * 0x010101) as u32
            } else {
                let i = i - 16;
                let n = |x: usize| if x == 0 { 0 } else { 55 + x * 40 };
                ((n(i / 36) << 16) | (n(i / 6 % 6) << 8) | n(i % 6)) as u32
            }
        }
    }
}
/// How long the scroll assist page hint takes to fade out after a page key.
const PAGE_HINT_FADE: Duration = Duration::from_millis(500);

/// Centered `PgUp ↑`/`PgDn ↓` badge that starts opaque and fades out; each press restarts it.
fn page_hint(up: bool, count: u64) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .debug_selector(|| "page-hint".into())
                .px_3()
                .py_1()
                .rounded_md()
                .bg(rgba(0x11151be0))
                .border_1()
                .border_color(rgb(0x8acdd0))
                .text_color(rgb(0xdce1e8))
                .text_lg()
                .child(if up { "PgUp ↑" } else { "PgDn ↓" }),
        )
        .with_animation(
            ElementId::NamedInteger("page-hint".into(), count),
            Animation::new(PAGE_HINT_FADE),
            |el, delta| el.opacity(1. - delta),
        )
}

impl Render for Terminal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let paint_entity = entity.clone();
        div()
            .debug_selector(|| "terminal".into())
            .size_full()
            .min_h_0()
            .track_focus(&self.focus)
            .key_context("Terminal")
            .bg(rgb(DEFAULT_BACKGROUND))
            .overflow_hidden()
            .on_key_down(cx.listener(Self::key))
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_scroll_wheel(cx.listener(Self::scroll_wheel))
            .relative()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        entity.update(cx, |this, _| {
                            this.bounds = bounds;
                        });
                    },
                    move |bounds, _, window, cx| {
                        paint_entity.update(cx, |this, cx| {
                            window.handle_input(
                                &this.focus,
                                ElementInputHandler::new(bounds, paint_entity.clone()),
                                cx,
                            );
                            let (w, h) = this.cell_size();
                            let content = this.term.renderable_content();
                            let cursor = content.cursor.point;
                            let offset = content.display_offset as i32;
                            let font_size = this.font_size;
                            let face = &this.face;
                            let glyphs = &mut this.glyphs;
                            // Same-coloured neighbours share one quad; the default colour
                            // is the container's own background.
                            let mut runs = Runs::new();
                            let paint_run = |run: Option<Run<u32>>, window: &mut Window| {
                                if let Some(r) = run {
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(
                                                bounds.left() + px(r.start as f32 * w),
                                                bounds.top() + px(r.row as f32 * h),
                                            ),
                                            size(px((r.end - r.start) as f32 * w), px(h)),
                                        ),
                                        rgb(r.key),
                                    ));
                                }
                            };
                            // Neighbouring glyphs mostly share a colour: convert it once.
                            let mut ink = (0xd8dee9, Hsla::from(rgb(0xd8dee9)));
                            paint_grid(&this.term, |layer, indexed| {
                                let cell = indexed.cell;
                                let row = indexed.point.line.0 + offset;
                                if row < 0 {
                                    return;
                                }
                                let background = layer == CellLayer::Background;
                                let inverse = cell.flags.contains(Flags::INVERSE);
                                let cursor_cell = indexed.point == cursor
                                    && content.cursor.shape != CursorShape::Hidden;
                                if background {
                                    let bg = if cursor_cell {
                                        0x8acdd0
                                    } else if content
                                        .selection
                                        .is_some_and(|s| s.contains(indexed.point))
                                    {
                                        0x36575e
                                    } else {
                                        color(if inverse { cell.fg } else { cell.bg })
                                    };
                                    let run = runs.push(
                                        row,
                                        indexed.point.column.0,
                                        (bg != DEFAULT_BACKGROUND).then_some(bg),
                                    );
                                    paint_run(run, window);
                                    return;
                                }
                                paint_run(runs.finish(), window);
                                let fg = if cursor_cell {
                                    0x11151b
                                } else {
                                    color(if inverse { cell.bg } else { cell.fg })
                                };
                                if ink.0 != fg {
                                    ink = (fg, rgb(fg).into());
                                }
                                let origin = point(
                                    bounds.left() + px(indexed.point.column.0 as f32 * w),
                                    bounds.top() + px(row as f32 * h),
                                );
                                let mut foreground = ink.1;
                                if cell.flags.contains(Flags::DIM) {
                                    foreground.a *= 0.65;
                                }
                                let width = px(if cell.flags.contains(Flags::WIDE_CHAR) {
                                    w * 2.
                                } else {
                                    w
                                });
                                // Include spaces and both columns of wide characters in a linked label.
                                if cell.flags.intersects(Flags::ALL_UNDERLINES)
                                    || cell.hyperlink().is_some()
                                {
                                    let line_color = cell
                                        .underline_color()
                                        .map_or(foreground, |c| rgb(color(c)).into());
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(origin.x, origin.y + px(h - 1.)),
                                            size(width, px(1.)),
                                        ),
                                        line_color,
                                    ));
                                    if cell.flags.contains(Flags::DOUBLE_UNDERLINE) {
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(origin.x, origin.y + px(h - 3.)),
                                                size(width, px(1.)),
                                            ),
                                            line_color,
                                        ));
                                    }
                                }
                                if cell.flags.contains(Flags::STRIKEOUT) {
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(origin.x, origin.y + px(h * 0.5)),
                                            size(width, px(1.)),
                                        ),
                                        foreground,
                                    ));
                                }
                                if cell.c == ' ' {
                                    return;
                                }
                                let layout = glyphs.layout(
                                    window,
                                    face,
                                    font_size,
                                    cell.c,
                                    cell.zerowidth(),
                                    cell.flags,
                                );
                                paint::paint_glyphs(&layout, origin, px(h), foreground, window);
                            });
                            paint_run(runs.finish(), window);
                            if !this.marked.is_empty() {
                                let origin = point(
                                    bounds.left() + px(cursor.column.0 as f32 * w),
                                    bounds.top() + px(cursor.line.0.max(0) as f32 * h),
                                );
                                window.paint_quad(fill(
                                    Bounds::new(
                                        origin,
                                        size(px(this.marked.chars().count() as f32 * w), px(h)),
                                    ),
                                    rgb(0x36575e),
                                ));
                                let line = window.text_system().shape_line(
                                    this.marked.clone().into(),
                                    px(this.font_size),
                                    &[TextRun {
                                        len: this.marked.len(),
                                        font: this.face.font(),
                                        color: rgb(0xffffff).into(),
                                        background_color: None,
                                        underline: Some(UnderlineStyle {
                                            thickness: px(1.),
                                            color: None,
                                            wavy: false,
                                        }),
                                        strikethrough: None,
                                    }],
                                    None,
                                );
                                let _ = line.paint(origin, px(h), window, cx);
                            }
                        });
                    },
                )
                .size_full(),
            )
            // After the grid so the hint paints over it.
            .when_some(
                self.page_hint
                    .filter(|(_, _, at)| at.elapsed() < PAGE_HINT_FADE),
                |el, (up, count, _)| el.child(page_hint(up, count)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{GridSize, Terminal};
    use alacritty_terminal::{
        grid::{Dimensions, Scroll},
        index::{Column, Line},
        term::TermMode,
    };
    use dgl_core::{
        connection::Connection,
        flow::{Generation, OutputEvent, OutputKind, PaneTarget},
        model::{AuthKind, Credential, HostProfile, Size},
    };
    use gpui::{AppContext, TestAppContext};
    fn fixture_host() -> HostProfile {
        HostProfile {
            id: "fixture".into(),
            alias: "fixture".into(),
            hostname: "127.0.0.1".into(),
            port: 1,
            username: "test".into(),
            auth: AuthKind::Password,
            credential_ref: "fixture".into(),
            favorite: false,
            last_connected: 0,
            last_session: None,
            last_pane: None,
        }
    }
    #[test]
    fn device_attributes_and_status_replies_only_reach_the_plain_ssh_shell() {
        use alacritty_terminal::event::{Event, EventListener};
        use std::cell::RefCell;

        struct Writes(RefCell<Vec<String>>);
        impl EventListener for &Writes {
            fn send_event(&self, event: Event) {
                if let Event::PtyWrite(text) = event {
                    self.0.borrow_mut().push(text);
                }
            }
        }
        let writes = Writes(RefCell::default());
        let mut term = super::Term::new(Default::default(), &GridSize(80, 24), &writes);
        let mut parser: super::Processor = super::Processor::new();
        parser.advance(&mut term, b"\x1b[?1049h\x1b[0");
        parser.advance(&mut term, b"c\x1b[>c\x1b[?1049l\x1b[5n\x1b[6n\x1b[?2004$p");
        let replies = writes.0.into_inner();
        assert_eq!(replies.len(), 5);
        assert!(replies.iter().all(|r| super::forward_pty_reply("shell", r)));
        let pane: Vec<_> = replies
            .iter()
            .filter(|r| super::forward_pty_reply("%0", r))
            .collect();
        assert_eq!(pane, ["\x1b[?2004;2$y"]);
    }
    #[gpui::test]
    fn only_live_osc52_writes_reach_the_clipboard(cx: &mut TestAppContext) {
        // This runtime deliberately stays unpolled: an in-flight request cannot complete.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _enter = runtime.enter();
        let connection = Connection::start(fixture_host(), Credential::default(), None);
        let terminal = cx.new(|cx| Terminal::new(connection.clone(), 14, 5000, cx));
        let event = |kind, bytes: &[u8]| OutputEvent {
            subscription: 1,
            sequence: 1,
            target: PaneTarget {
                connection: 1,
                pane_id: "%1".into(),
                generation: Generation {
                    connection: 1,
                    pane: 1,
                    size: 1,
                },
            },
            kind,
            size: Size::default(),
            bytes: bytes.to_vec(),
        };
        let apply = |cx: &mut TestAppContext, kind, bytes: &[u8]| {
            let e = event(kind, bytes);
            terminal.update(cx, |t, cx| t.apply_output(&e, cx));
        };
        let clipboard =
            |cx: &mut TestAppContext| cx.read_from_clipboard().and_then(|item| item.text());
        // "hello" with a BEL end, then "world" with an ST end split across two chunks.
        apply(cx, OutputKind::Live, b"\x1b]52;c;aGVsbG8=\x07");
        assert_eq!(clipboard(cx).as_deref(), Some("hello"));
        apply(cx, OutputKind::Live, b"\x1b]52;c;d29y");
        assert_eq!(clipboard(cx).as_deref(), Some("hello"));
        apply(cx, OutputKind::Live, b"bGQ=\x1b\\");
        assert_eq!(clipboard(cx).as_deref(), Some("world"));
        // tmux DCS passthrough, as programs inside tmux wrap it; an empty target means 'c'.
        apply(
            cx,
            OutputKind::Live,
            b"\x1bPtmux;\x1b\x1b]52;c;dG11eA==\x07\x1b\\",
        );
        assert_eq!(clipboard(cx).as_deref(), Some("tmux"));
        apply(cx, OutputKind::Live, b"\x1b]52;;ZW1wdHk=\x07");
        assert_eq!(clipboard(cx).as_deref(), Some("empty"));
        // Snapshot replays never write, and their stores are not delivered later.
        for kind in [
            OutputKind::ResetBegin,
            OutputKind::ResetChunk,
            OutputKind::ResetEnd,
        ] {
            apply(cx, kind.clone(), b"\x1b]52;c;c3RhbGU=\x07");
            apply(cx, OutputKind::Live, b"plain output");
            assert_eq!(clipboard(cx).as_deref(), Some("empty"), "{kind:?}");
        }
        // Reading the clipboard is refused, and oversized writes are dropped.
        apply(cx, OutputKind::Live, b"\x1b]52;c;?\x07");
        assert_eq!(clipboard(cx).as_deref(), Some("empty"));
        // "YWFh" decodes to "aaa": the payload is over the limit.
        let big = "YWFh".repeat((super::MAX_CLIPBOARD_STORE + 1).div_ceil(3));
        apply(
            cx,
            OutputKind::Live,
            format!("\x1b]52;c;{big}\x07").as_bytes(),
        );
        assert_eq!(clipboard(cx).as_deref(), Some("empty"));
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        {
            apply(cx, OutputKind::Live, b"\x1b]52;p;cHJpbWFyeQ==\x07");
            assert_eq!(clipboard(cx).as_deref(), Some("empty"));
        }
        terminal.update(cx, |t, _| {
            assert!(t.clipboard.lock().unwrap().is_none());
        });
        connection.close();
        runtime.block_on(connection.join());
    }
    #[gpui::test]
    fn restyle_reports_only_a_changed_size_or_face(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _enter = runtime.enter();
        let connection = Connection::start(fixture_host(), Credential::default(), None);
        let terminal = cx.new(|cx| Terminal::new(connection.clone(), 14, 5000, cx));
        terminal.update(cx, |t, _| {
            let face = super::fonts::TerminalFace::default();
            assert!(!t.restyle(14, &face));
            assert!(t.restyle(16, &face));
            assert!(!t.restyle(16, &face));
            // Sizes clamp to the same value: nothing to repaint.
            assert!(t.restyle(28, &face));
            assert!(!t.restyle(40, &face));
            let other = super::fonts::TerminalFace {
                family: "Other".into(),
                ..face
            };
            assert!(t.restyle(28, &other));
            assert!(!t.restyle(28, &other));
            assert_eq!(t.face, other);
        });
        connection.close();
        runtime.block_on(connection.join());
    }
    #[gpui::test]
    fn same_pane_snapshot_preserves_history(cx: &mut TestAppContext) {
        // This runtime deliberately stays unpolled: an in-flight request cannot complete.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _enter = runtime.enter();
        let connection = Connection::start(fixture_host(), Credential::default(), None);
        let terminal = cx.new(|cx| Terminal::new(connection.clone(), 14, 5000, cx));
        terminal.update(cx, |t, _| {
            t.term.resize(GridSize(80, 10));
            t.begin_snapshot("%1", b"\x1bc");
            for _ in 0..80 {
                t.parser.advance(&mut t.term, b"retained history\r\n");
            }
            t.term.scroll_display(Scroll::Delta(20));
            let history = t.term.history_size();
            let offset = t.term.grid().display_offset();
            assert!(history > 20);
            t.snapshot_modes = None;
            t.parser.advance(&mut t.term, b"\x1b[?1h\x1b[?2004h");
            t.marked = "한".into();
            t.begin_snapshot("%1", b"\x1bc");
            assert!(
                t.input_modes()
                    .contains(TermMode::APP_CURSOR | TermMode::BRACKETED_PASTE)
            );
            assert_eq!(
                t.marked, "한",
                "size snapshots preserve the live IME composition"
            );
            assert_eq!(t.term.history_size(), history);
            assert_eq!(t.term.grid().display_offset(), offset);
            assert_eq!(t.term.grid()[Line(-1)][Column(0)].c, 'r');
            t.parser.advance(&mut t.term, b"\x1b[?1049hALT");
            assert!(t.term.mode().contains(TermMode::ALT_SCREEN));
            t.begin_snapshot("%1", b"\x1bc");
            assert!(!t.term.mode().contains(TermMode::ALT_SCREEN));
            assert_eq!(t.term.history_size(), history);
            t.begin_snapshot("%2", b"\x1bc");
            assert_eq!(t.term.history_size(), 0);
        });
        connection.close();
        runtime.block_on(connection.join());
    }
}
