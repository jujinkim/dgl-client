use crate::GroupId;
use dgl_core::i18n::t;
// Adapted from GPUI 0.2.2 examples/input.rs (Apache-2.0). See desktop/NOTICE.
use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ShapedLine,
    SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill,
    point, prelude::*, px, relative, rgb, rgba, size,
};
use unicode_segmentation::*;
mod code;
mod multiline;
use multiline::{Multiline, MultilineElement};

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Newline,
        ShiftNewline,
        Up,
        Down,
        SelectUp,
        SelectDown,
    ]
);

pub struct TextInput {
    multiline: Option<Multiline>,
    code: Option<code::Code>,
    strict_single_line: bool,
    pub read_only: bool,
    pub compact_height: Option<f32>,
    fill_height: bool,
    secret: bool,
    secret_visible: bool,
    pub palette: crate::theme::Palette,
    focus_handle: FocusHandle,
    pub content: SharedString,
    // An edit followed by undo or identical input still supersedes a pending send.
    edit_revision: u64,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
}

impl TextInput {
    pub fn new(value: &str, placeholder: &str, secret: bool, cx: &mut Context<Self>) -> Self {
        Self {
            multiline: None,
            code: None,
            strict_single_line: false,
            read_only: false,
            compact_height: None,
            fill_height: false,
            secret,
            secret_visible: false,
            palette: crate::theme::Palette::new(true),
            focus_handle: cx.focus_handle(),
            content: value.to_string().into(),
            edit_revision: 0,
            placeholder: placeholder.to_string().into(),
            selected_range: value.len()..value.len(),
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
        }
    }

    pub fn strict_single_line(value: &str, cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(value, "", false, cx);
        input.strict_single_line = true;
        input
    }

    /// Starts with all of `value` selected, so typing replaces it and an arrow key edits it.
    pub fn selected(value: &str, placeholder: &str, cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(value, placeholder, false, cx);
        input.selected_range = 0..value.len();
        input
    }

    pub fn vibe(cx: &mut Context<Self>) -> Self {
        let mut i = Self::multiline(cx);
        i.fill_height = true;
        i.placeholder = "vibe.message".into();
        i.with_tab_stop()
    }
    /// A translation key, as for `new`.
    pub fn set_placeholder(&mut self, key: &'static str) {
        self.placeholder = key.into();
    }
    pub fn with_tab_stop(mut self) -> Self {
        self.focus_handle = self.focus_handle.tab_index(0).tab_stop(true);
        self
    }
    pub fn multiline(cx: &mut Context<Self>) -> Self {
        let mut input = Self::new("", "input.text_send", false, cx);
        input.multiline = Some(Multiline::default());
        input
    }

    pub(crate) fn edit_revision(&self) -> u64 {
        self.edit_revision
    }

    pub fn set_content(&mut self, value: &str, cx: &mut Context<Self>) {
        self.edit_revision += 1;
        self.content = value.to_string().into();
        self.selected_range = value.len()..value.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.reveal_cursor();
        cx.notify();
    }

    pub fn is_composing(&self) -> bool {
        self.marked_range.is_some()
    }

    pub fn selection_range(&self) -> Range<usize> {
        self.selected_range.clone()
    }

    pub fn replace_range(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if self.read_only || !self.prepare_change(&range, text, cx) {
            return;
        }
        self.content =
            (self.content[..range.start].to_owned() + text + &self.content[range.end..]).into();
        self.marked_range = None;
        self.move_to(range.start + text.len(), cx);
    }

    pub fn restore_selection(
        &mut self,
        range: Range<usize>,
        reversed: bool,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = range;
        self.selection_reversed = reversed;
        self.reveal_cursor();
        cx.notify();
    }

    pub fn end_composition(&mut self, cx: &mut Context<Self>) {
        self.marked_range = None;
        cx.notify();
    }

    /// The IME may select the entire marked syllable and never send an unmark
    /// when the editor leaves the window. Keep it before the next insertion.
    pub(crate) fn commit_composition(&mut self, cx: &mut Context<Self>) {
        if let Some(marked) = self.marked_range.take() {
            self.move_to(marked.end, cx);
        }
    }

    pub fn secret_visible(&self) -> bool {
        self.secret_visible
    }

    pub fn toggle_secret_visibility(&mut self, cx: &mut Context<Self>) {
        self.secret_visible = !self.secret_visible;
        cx.notify();
    }

    fn masked(&self) -> bool {
        self.secret && !self.secret_visible
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx)
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx)
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let start = if self.multiline.is_some() {
            self.content[..self.cursor_offset()]
                .rfind('\n')
                .map_or(0, |i| i + 1)
        } else {
            0
        };
        self.move_to(start, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.cursor_offset();
        let end = if self.multiline.is_some() {
            self.content[cursor..]
                .find('\n')
                .map_or(self.content.len(), |i| cursor + i)
        } else {
            self.content.len()
        };
        self.move_to(end, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.is_selecting = true;

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            if self.strict_single_line && !dgl_core::launcher::single_line(&text) {
                return;
            }
            let text = if self.multiline.is_some() {
                text.replace("\r\n", "\n").replace('\r', "\n")
            } else {
                text.replace("\n", " ")
            };
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.secret && !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if !self.secret && !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.reveal_cursor();
        cx.notify()
    }

    pub fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if let Some(multiline) = &self.multiline {
            return multiline.index_at(position, self.content.len());
        }
        if self.content.is_empty() {
            return 0;
        }

        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        self.content_index(line.closest_index_for_x(position.x - bounds.left()))
    }

    // Masked text uses one ASCII glyph per character; its offsets are not UTF-8
    // byte offsets into the password. Keep hit testing and painting in agreement.
    fn display_index(&self, index: usize) -> usize {
        if self.masked() {
            self.content[..index].chars().count()
        } else {
            index
        }
    }

    fn content_index(&self, index: usize) -> usize {
        if self.masked() {
            self.content
                .char_indices()
                .nth(index)
                .map(|(offset, _)| offset)
                .unwrap_or(self.content.len())
        } else {
            index.min(self.content.len())
        }
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.reveal_cursor();
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        Self::utf8_offset(&self.content, offset)
    }

    fn utf8_offset(text: &str, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in text.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.end_composition(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.strict_single_line && !dgl_core::launcher::single_line(new_text) {
            return;
        }
        // Single-line editors must not insert the Enter used to commit an IME.
        if self.read_only || (self.multiline.is_none() && (new_text == "\n" || new_text == "\r")) {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.replace_range(range, new_text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || (self.strict_single_line && !dgl_core::launcher::single_line(new_text))
        {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        if !self.prepare_change(&range, new_text, cx) {
            return;
        }
        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|selection| {
                range.start + Self::utf8_offset(new_text, selection.start)
                    ..range.start + Self::utf8_offset(new_text, selection.end)
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        self.reveal_cursor();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if let Some(multiline) = &self.multiline {
            let range = self.range_from_utf16(&range_utf16);
            return multiline.bounds_for_range(range);
        }
        let last_layout = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(self.display_index(range.start)),
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(self.display_index(range.end)),
                bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if let Some(multiline) = &self.multiline {
            return Some(self.offset_to_utf16(multiline.index_at(point, self.content.len())));
        }
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;

        let utf8_index = self.content_index(last_layout.index_for_x(line_point.x)?);
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct TextElement {
    input: Entity<TextInput>,
    drawn: Drawn,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.display_index(input.selected_range.start)
            ..input.display_index(input.selected_range.end);
        let cursor = input.display_index(input.cursor_offset());
        let style = window.text_style();

        let (display_text, text_color) = if content.is_empty() {
            (
                t(&input.placeholder).to_string().into(),
                rgb(input.palette.muted).into(),
            )
        } else {
            (
                if input.masked() {
                    "*".repeat(content.chars().count()).into()
                } else {
                    content
                },
                style.color,
            )
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = input.marked_range.as_ref() {
            let marked_range =
                input.display_index(marked_range.start)..input.display_index(marked_range.end);
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        let cursor_pos = line.x_for_index(cursor);
        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    rgb(input.palette.accent),
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    rgba(input.palette.selection << 8 | 0xff),
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            cursor,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        let live = self.drawn == Drawn::Live;
        if live {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.input.clone()),
                cx,
            );
        }
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection)
        }
        let line = prepaint.line.take().unwrap();
        line.paint(bounds.origin, window.line_height(), window, cx)
            .unwrap();

        if live
            && focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        if live {
            self.input.update(cx, |input, _cx| {
                input.last_layout = Some(line);
                input.last_bounds = Some(bounds);
            });
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.face(cx.entity(), Drawn::Live, window)
            .key_context(if self.multiline.is_some() {
                "MultilineInput"
            } else {
                "TextInput"
            })
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(|s, _: &Newline, w, cx| s.newline(w, cx)))
            .on_action(cx.listener(|s, _: &ShiftNewline, w, cx| s.newline(w, cx)))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .focus(|s| s.border_color(rgb(self.palette.accent)))
    }
}

/// What one drawing of a field may do with it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Drawn {
    /// Takes the keyboard, the mouse and text from an input method.
    Live,
    /// Shows the same text at the same scroll position and only scrolls.
    Still,
    /// A second viewport of the same editor, with its own wheel and layout.
    Copy(GroupId),
}

impl TextInput {
    fn face(&self, input: Entity<Self>, drawn: Drawn, window: &Window) -> gpui::Div {
        let multiline = self.multiline.is_some();
        let scrolled = input.clone();
        div()
            .flex()
            .min_w_0()
            .when(self.fill_height, |d| d.size_full())
            .when(self.code.is_some(), |d| {
                d.font_family(crate::platform::TERMINAL_FONT)
            })
            .on_scroll_wheel(move |event, w, cx| {
                scrolled.update(cx, |input, cx| input.scroll_multiline(drawn, event, w, cx))
            })
            .bg(rgb(self.palette.input))
            .border_1()
            .border_color(rgb(self.palette.line))
            .text_color(rgb(self.palette.fg))
            .line_height(px(30.))
            .text_size(px(14.))
            .child(
                div()
                    .h(px(if multiline {
                        (f32::from(window.viewport_size().height) - 300.).clamp(72., 192.)
                    } else {
                        30. + 4. * 2.
                    }))
                    .when_some(self.compact_height, |d, height| d.h(px(height)).py_0())
                    .when(self.fill_height, |d| d.h_full())
                    .w_full()
                    .p(px(4.))
                    .bg(rgb(self.palette.input))
                    .overflow_hidden()
                    .child(if multiline {
                        MultilineElement { input, drawn }.into_any_element()
                    } else {
                        TextElement { input, drawn }.into_any_element()
                    }),
            )
    }
}

/// A field on a page without focus: it looks the same but is no tab stop and takes no input.
#[derive(IntoElement)]
pub struct StillInput {
    input: Entity<TextInput>,
    drawn: Drawn,
}

impl StillInput {
    pub fn new(input: Entity<TextInput>, group: Option<GroupId>) -> Self {
        let drawn = group.map_or(Drawn::Still, Drawn::Copy);
        Self { input, drawn }
    }
}

impl RenderOnce for StillInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let input = self.input.clone();
        self.input.read(cx).face(input, self.drawn, window)
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

pub fn bind_keys(cx: &mut App) {
    for context in ["TextInput", "MultilineInput"] {
        cx.bind_keys([
            KeyBinding::new("backspace", Backspace, Some(context)),
            KeyBinding::new("delete", Delete, Some(context)),
            KeyBinding::new("left", Left, Some(context)),
            KeyBinding::new("right", Right, Some(context)),
            KeyBinding::new("shift-left", SelectLeft, Some(context)),
            KeyBinding::new("shift-right", SelectRight, Some(context)),
            KeyBinding::new(
                &format!("{}-a", crate::platform::EDIT_MODIFIER),
                SelectAll,
                Some(context),
            ),
            KeyBinding::new(
                &format!("{}-v", crate::platform::EDIT_MODIFIER),
                Paste,
                Some(context),
            ),
            KeyBinding::new(
                &format!("{}-c", crate::platform::EDIT_MODIFIER),
                Copy,
                Some(context),
            ),
            KeyBinding::new(
                &format!("{}-x", crate::platform::EDIT_MODIFIER),
                Cut,
                Some(context),
            ),
            KeyBinding::new("home", Home, Some(context)),
            KeyBinding::new("end", End, Some(context)),
        ]);
    }
    cx.bind_keys([
        KeyBinding::new("enter", Newline, Some("MultilineInput")),
        KeyBinding::new(
            "shift-enter",
            ShiftNewline,
            Some("VibeComposer > MultilineInput"),
        ),
        KeyBinding::new("up", Up, Some("MultilineInput")),
        KeyBinding::new("down", Down, Some("MultilineInput")),
        KeyBinding::new("shift-up", SelectUp, Some("MultilineInput")),
        KeyBinding::new("shift-down", SelectDown, Some("MultilineInput")),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn masked_unicode_click_and_input_method_hit_testing(cx: &mut gpui::TestAppContext) {
        struct Editor(Entity<TextInput>);
        impl Render for Editor {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(300.)).child(self.0.clone())
            }
        }
        let (view, cx) = cx.add_window_view(|_, cx| {
            Editor(cx.new(|cx| TextInput::new("한😀a", "password", true, cx)))
        });
        let input = view.read_with(cx, |view, _| view.0.clone());
        cx.run_until_parked();
        let position = input.read_with(cx, |input, _| {
            let line = input.last_layout.as_ref().unwrap();
            let bounds = input.last_bounds.unwrap();
            assert_eq!(line.text.as_ref(), "***");
            point(bounds.left() + line.x_for_index(1), bounds.center().y)
        });
        cx.update(|w, cx| {
            input.update(cx, |input, cx| {
                assert_eq!(input.character_index_for_point(position, w, cx), Some(1));
            });
        });
        cx.simulate_click(position, gpui::Modifiers::default());
        cx.simulate_input("b");
        assert_eq!(
            input
                .read_with(cx, |input, _| input.content.clone())
                .as_ref(),
            "한b😀a"
        );
        cx.update(|w, cx| {
            input.update(cx, |input, cx| {
                input.replace_text_in_range(Some(0..5), "", w, cx)
            });
            w.refresh();
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            input.update(cx, |input, cx| {
                // Placeholder text is also different from the content and must not panic.
                assert_eq!(input.character_index_for_point(position, w, cx), Some(0));
            });
        });
    }
}
