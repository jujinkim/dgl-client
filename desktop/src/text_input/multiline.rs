use super::*;
use gpui::{ContentMask, ScrollWheelEvent, TextAlign, WrappedLine};

const LINE_HEIGHT: f32 = 24.;

#[derive(Default)]
pub(super) struct Multiline {
    lines: Vec<EditorLine>,
    view: Viewport,
    reveal: bool,
    group: Option<GroupId>,
    // Only geometry survives a frame for the other views of this editor.
    others: std::collections::HashMap<GroupId, Viewport>,
}

#[derive(Clone, Copy, Default)]
struct Viewport {
    bounds: Bounds<Pixels>,
    scroll: Pixels,
    left: Pixels,
    width: Pixels,
    height: Pixels,
}

struct EditorLine {
    start: usize,
    y: Pixels,
    shaped: WrappedLine,
}

impl Multiline {
    fn other_group(&self, drawn: Drawn) -> Option<GroupId> {
        match drawn {
            Drawn::Copy(id) if self.group != Some(id) => Some(id),
            _ => None,
        }
    }

    fn position(&self, index: usize) -> Point<Pixels> {
        let Some(line) = self.lines.iter().rev().find(|line| index >= line.start) else {
            return point(px(0.), px(0.));
        };
        let mut p = line
            .shaped
            .position_for_index((index - line.start).min(line.shaped.len()), px(LINE_HEIGHT))
            .unwrap_or_default();
        p.y += line.y;
        p
    }

    fn local_index(&self, position: Point<Pixels>, len: usize) -> usize {
        let Some(line) = self.lines.iter().rev().find(|line| position.y >= line.y) else {
            return 0;
        };
        let index = line
            .shaped
            .closest_index_for_position(position - point(px(0.), line.y), px(LINE_HEIGHT))
            .unwrap_or_else(|index| index);
        (line.start + index).min(len)
    }

    pub(super) fn index_at(&self, position: Point<Pixels>, len: usize) -> usize {
        self.local_index(
            position - self.view.bounds.origin + point(self.view.left, self.view.scroll),
            len,
        )
    }

    pub(super) fn bounds_for_range(&self, range: Range<usize>) -> Option<Bounds<Pixels>> {
        if self.lines.is_empty() {
            return None;
        }
        let start = self.position(range.start);
        let end = self.position(range.end);
        let origin = self.view.bounds.origin - point(self.view.left, self.view.scroll);
        Some(Bounds::new(
            origin + start,
            size(
                if start.y == end.y {
                    (end.x - start.x).max(px(1.))
                } else {
                    px(1.)
                },
                px(LINE_HEIGHT),
            ),
        ))
    }
}

impl TextInput {
    pub fn editor_group(&mut self, group: GroupId, exists: impl Fn(GroupId) -> bool) {
        let editor = self.multiline.as_mut().unwrap();
        editor.others.retain(|id, _| exists(*id));
        if editor.group == Some(group) {
            return;
        }
        if let Some(old) = editor.group.replace(group).filter(|id| exists(*id)) {
            editor.others.insert(old, editor.view);
        }
        if let Some(view) = editor.others.remove(&group) {
            editor.view = view;
        }
    }

    #[cfg(test)]
    pub fn scroll_position(&self) -> Pixels {
        self.multiline.as_ref().unwrap().view.scroll
    }
    #[cfg(test)]
    pub fn text_bounds(&self) -> Bounds<Pixels> {
        self.multiline.as_ref().unwrap().view.bounds
    }

    pub(super) fn reveal_cursor(&mut self) {
        if let Some(multiline) = &mut self.multiline {
            multiline.reveal = true;
        }
    }

    pub(super) fn newline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline.is_some() && !self.is_composing() {
            let mut newline = String::from("\n");
            if self.code.is_some() {
                let prefix = &self.content[..self.selected_range.start];
                let line = prefix.rsplit('\n').next().unwrap();
                newline.extend(line.chars().take_while(|c| matches!(c, ' ' | '\t')));
            }
            self.replace_text_in_range(None, &newline, window, cx);
        }
    }

    fn vertical(&mut self, direction: f32, select: bool, cx: &mut Context<Self>) {
        let Some(multiline) = &self.multiline else {
            return;
        };
        let mut p = multiline.position(self.cursor_offset());
        p.y += px(direction * LINE_HEIGHT + LINE_HEIGHT / 2.);
        let offset = multiline.local_index(p, self.content.len());
        if select {
            self.select_to(offset, cx);
        } else {
            self.move_to(offset, cx);
        }
    }
    pub(super) fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1., false, cx);
    }
    pub(super) fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1., false, cx);
    }
    pub(super) fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1., true, cx);
    }
    pub(super) fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1., true, cx);
    }

    pub(super) fn scroll_multiline(
        &mut self,
        drawn: Drawn,
        event: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(multiline) = &mut self.multiline {
            let view = if let Some(id) = multiline.other_group(drawn) {
                let Some(view) = multiline.others.get_mut(&id) else {
                    return;
                };
                view
            } else {
                multiline.reveal = false;
                &mut multiline.view
            };
            let delta = event.delta.pixel_delta(px(LINE_HEIGHT));
            view.left = (view.left - delta.x)
                .clamp(px(0.), (view.width - view.bounds.size.width).max(px(0.)));
            view.scroll = (view.scroll - delta.y)
                .clamp(px(0.), (view.height - view.bounds.size.height).max(px(0.)));
            cx.stop_propagation();
            cx.notify();
        }
    }
}

pub(super) struct MultilineElement {
    pub input: Entity<TextInput>,
    pub drawn: Drawn,
}
impl IntoElement for MultilineElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for MultilineElement {
    type RequestLayoutState = ();
    /// The layout of a copy. Every other one is kept by the field itself.
    type PrepaintState = Option<Multiline>;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Multiline> {
        let style = window.text_style();
        self.input.update(cx, |input, _| {
            let mut bounds = bounds;
            if input.code.is_some() {
                let gutter = px(54.).min(bounds.size.width);
                bounds.origin.x += gutter;
                bounds.size.width -= gutter;
            }
            let text = if input.content.is_empty() {
                t(&input.placeholder).to_string().into()
            } else {
                input.content.clone()
            };
            let run = TextRun {
                len: text.len(),
                font: style.font(),
                color: rgb(if input.content.is_empty() {
                    input.palette.muted
                } else {
                    input.palette.fg
                })
                .into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let runs = if let Some(marked) = &input.marked_range {
                vec![
                    TextRun {
                        len: marked.start,
                        ..run.clone()
                    },
                    TextRun {
                        len: marked.len(),
                        underline: Some(UnderlineStyle {
                            color: Some(run.color),
                            thickness: px(1.),
                            wavy: false,
                        }),
                        ..run.clone()
                    },
                    TextRun {
                        len: text.len() - marked.end,
                        ..run
                    },
                ]
            } else if input.code.is_some() {
                code::highlight(&text, run, input.palette)
            } else {
                vec![run]
            };
            let wrap = input.code.as_ref().is_none_or(|code| !code.no_wrap);
            let shaped = window
                .text_system()
                .shape_text(
                    text,
                    style.font_size.to_pixels(window.rem_size()),
                    &runs,
                    wrap.then_some(bounds.size.width.max(px(1.))),
                    None,
                )
                .unwrap();
            let cursor = input.cursor_offset();
            let editor = input.multiline.as_mut().unwrap();
            let other = editor.other_group(self.drawn);
            let mut copy = other.map(|id| Multiline {
                view: editor.others.get(&id).copied().unwrap_or(editor.view),
                ..Default::default()
            });
            let multiline = copy.as_mut().unwrap_or(editor);
            // A still page can own the primary viewport. Resizing it must only
            // clamp the reading position, even when this editor has no copies.
            if self.drawn == Drawn::Live && multiline.view.bounds.size != bounds.size {
                multiline.reveal = true;
            }
            multiline.view.bounds = bounds;
            let mut start = 0;
            let mut y = px(0.);
            multiline.lines = shaped
                .into_iter()
                .map(|shaped| {
                    let line = EditorLine { start, y, shaped };
                    start += line.shaped.len() + 1;
                    y += line.shaped.size(px(LINE_HEIGHT)).height;
                    line
                })
                .collect();
            multiline.view.height = y;
            multiline.view.width = if wrap {
                px(0.)
            } else {
                multiline
                    .lines
                    .iter()
                    .map(|line| line.shaped.size(px(LINE_HEIGHT)).width)
                    .fold(px(0.), Pixels::max)
                    + px(2.)
            };
            if multiline.reveal {
                let p = multiline.position(cursor);
                let view = &mut multiline.view;
                if p.x < view.left {
                    view.left = p.x;
                } else if p.x + px(2.) > view.left + bounds.size.width {
                    view.left = p.x + px(2.) - bounds.size.width;
                }
                if p.y < view.scroll {
                    view.scroll = p.y;
                }
                if p.y + px(LINE_HEIGHT) > view.scroll + bounds.size.height {
                    view.scroll = p.y + px(LINE_HEIGHT) - bounds.size.height;
                }
                multiline.reveal = false;
            }
            let view = &mut multiline.view;
            view.left = view
                .left
                .clamp(px(0.), (view.width - bounds.size.width).max(px(0.)));
            view.scroll = view
                .scroll
                .clamp(px(0.), (y - bounds.size.height).max(px(0.)));
            if let (Some(id), Some(copy)) = (other, &copy) {
                editor.others.insert(id, copy.view);
            }
            copy
        })
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        copy: &mut Option<Multiline>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let live = self.drawn == Drawn::Live;
        if live {
            let focus = self.input.read(cx).focus_handle.clone();
            window.handle_input(
                &focus,
                ElementInputHandler::new(bounds, self.input.clone()),
                cx,
            );
        }
        self.input.update(cx, |input, cx| {
            let multiline = copy.as_ref().or(input.multiline.as_ref()).unwrap();
            let view = &multiline.view;
            if input.code.is_some() {
                let style = window.text_style();
                let gutter = Bounds::new(bounds.origin, size(px(50.), bounds.size.height));
                window.with_content_mask(Some(ContentMask { bounds: gutter }), |window| {
                    for (index, line) in multiline.lines.iter().enumerate() {
                        let y = bounds.top() + line.y - view.scroll;
                        if y > bounds.bottom() {
                            break;
                        }
                        if y + px(LINE_HEIGHT) < bounds.top() {
                            continue;
                        }
                        let number: SharedString = (index + 1).to_string().into();
                        let run = TextRun {
                            len: number.len(),
                            font: style.font(),
                            color: rgb(input.palette.muted).into(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let label = window
                            .text_system()
                            .shape_line(number, px(12.), &[run], None);
                        let _ = label.paint(
                            point(gutter.right() - label.width, y),
                            px(LINE_HEIGHT),
                            window,
                            cx,
                        );
                    }
                });
            }
            let bounds = view.bounds;
            let origin = bounds.origin - point(view.left, view.scroll);
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                if !input.selected_range.is_empty() {
                    let start = multiline.position(input.selected_range.start);
                    let end = multiline.position(input.selected_range.end);
                    let mut y = start.y;
                    while y <= end.y {
                        let left = if y == start.y { start.x } else { px(0.) };
                        let right = if y == end.y {
                            end.x
                        } else {
                            bounds.size.width + view.left
                        };
                        window.paint_quad(fill(
                            Bounds::new(
                                origin + point(left, y),
                                size((right - left).max(px(0.)), px(LINE_HEIGHT)),
                            ),
                            rgba(input.palette.selection << 8 | 0xff),
                        ));
                        y += px(LINE_HEIGHT);
                    }
                }
                for line in &multiline.lines {
                    let p = origin + point(px(0.), line.y);
                    if p.y + line.shaped.size(px(LINE_HEIGHT)).height >= bounds.top()
                        && p.y <= bounds.bottom()
                    {
                        line.shaped
                            .paint(p, px(LINE_HEIGHT), TextAlign::Left, None, window, cx)
                            .unwrap();
                    }
                }
                if live && input.focus_handle.is_focused(window) {
                    let p = origin + multiline.position(input.cursor_offset());
                    window.paint_quad(fill(
                        Bounds::new(p, size(px(1.), px(LINE_HEIGHT))),
                        rgb(input.palette.fg),
                    ));
                }
                if view.height > bounds.size.height {
                    let height = (bounds.size.height
                        * (f32::from(bounds.size.height) / f32::from(view.height)))
                    .max(px(8.));
                    let y = (bounds.size.height - height)
                        * (f32::from(view.scroll) / f32::from(view.height - bounds.size.height));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.right() - px(3.), bounds.top() + y),
                            size(px(3.), height),
                        ),
                        rgb(input.palette.muted),
                    ));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, EntityInputHandler, Modifiers, TestAppContext};

    struct Editor(Entity<TextInput>);
    impl Render for Editor {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(220.)).child(self.0.clone())
        }
    }

    #[gpui::test]
    fn code_editor_indents_searches_wraps_and_undoes_unicode_edits(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let (view, ui) =
            cx.add_window_view(|_, cx| Editor(cx.new(|cx| TextInput::code("  key = true", cx))));
        let input = view.read_with(ui, |view, _| view.0.clone());
        ui.run_until_parked();
        ui.update(|w, cx| w.focus(&input.focus_handle(cx)));
        ui.simulate_keystrokes("end enter");
        ui.simulate_input("한글 🌐");
        ui.update(|w, cx| {
            input.update(cx, |i, cx| {
                assert_eq!(i.content.as_ref(), "  key = true\n  한글 🌐");
                i.find_replace("한글", None, false, w, cx).unwrap();
                assert_eq!(&i.content[i.selected_range.clone()], "한글");
                i.find_replace("한글", Some("abc"), false, w, cx).unwrap();
                assert!(i.content.ends_with("abc 🌐"));
                i.history(false, cx);
                assert!(i.content.ends_with("한글 🌐"));
                i.history(true, cx);
                i.find_replace("  ", Some("-"), true, w, cx).unwrap();
                assert_eq!(i.content.as_ref(), "-key = true\n-abc 🌐");
                i.toggle_wrap(cx);
                assert!(!i.wraps());
                i.replace_text_in_range(
                    None,
                    &"x".repeat(dgl_core::sftp::TEXT_LIMIT as usize),
                    w,
                    cx,
                );
                assert!(i.rejected_size());
                assert_eq!(i.content.as_ref(), "-key = true\n-abc 🌐");
            })
        });
        ui.run_until_parked();
    }

    #[gpui::test]
    fn multiline_wrap_navigation_selection_clipboard_ime_and_scroll(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let (view, cx) = cx.add_window_view(|_, cx| Editor(cx.new(TextInput::multiline)));
        let input = view.read_with(cx, |view, _| view.0.clone());
        cx.run_until_parked();
        cx.update(|w, cx| w.focus(&input.focus_handle(cx)));
        cx.simulate_input("한글 😀");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("둘째 줄");
        cx.simulate_keystrokes("home shift-right shift-right");
        cx.simulate_keystrokes(&format!("{}-c", crate::platform::EDIT_MODIFIER));
        cx.update(|_, cx| assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "둘째"));
        cx.simulate_keystrokes("end enter");
        cx.simulate_keystrokes(&format!("{}-v", crate::platform::EDIT_MODIFIER));
        assert_eq!(
            input.read_with(cx, |i, _| i.content.to_string()),
            "한글 😀\n둘째 줄\n둘째"
        );
        cx.run_until_parked();
        cx.simulate_keystrokes("up home");
        assert_eq!(
            input.read_with(cx, |i, _| i.cursor_offset()),
            "한글 😀\n".len()
        );
        cx.update(|w, cx| {
            input.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(None, "ㅎ", Some(1..1), w, cx);
                i.replace_and_mark_text_in_range(None, "한", Some(1..1), w, cx);
            })
        });
        cx.run_until_parked();
        let (caret, index) = cx.update(|w, cx| {
            input.update(cx, |i, cx| {
                let range = i.selected_text_range(false, w, cx).unwrap().range;
                let bounds = i.text_bounds();
                let caret = i.bounds_for_range(range, bounds, w, cx).unwrap();
                (
                    caret,
                    i.character_index_for_point(caret.center(), w, cx).unwrap(),
                )
            })
        });
        assert!(caret.size.height > px(0.));
        assert_eq!(index, "한글 😀\n한".encode_utf16().count());
        cx.simulate_keystrokes("enter");
        assert!(input.read_with(cx, |i, _| i.is_composing()));
        cx.update(|w, cx| input.update(cx, |i, cx| i.replace_text_in_range(None, "한", w, cx)));
        assert!(!input.read_with(cx, |i, _| i.is_composing()));
        cx.update(|_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("붙여넣기\r\n다음\r끝".into()));
        });
        cx.simulate_keystrokes(&format!("{}-v", crate::platform::EDIT_MODIFIER));
        assert!(input.read_with(cx, |i, _| i.content.contains("붙여넣기\n다음\n끝")));
        input.update(cx, |i, cx| {
            i.set_content(
                &format!(
                    "{}\n{}",
                    "자동 줄바꿈 한글 😀 ".repeat(20),
                    "줄\n".repeat(30)
                ),
                cx,
            )
        });
        cx.update(|w, _| w.refresh());
        cx.run_until_parked();
        input.read_with(cx, |i, _| {
            let m = i.multiline.as_ref().unwrap();
            assert!(!m.lines[0].shaped.wrap_boundaries().is_empty());
            assert!(m.view.height > m.view.bounds.size.height);
            assert!(m.view.scroll > px(0.));
        });
        let bounds = input.read_with(cx, |i, _| i.text_bounds());
        cx.simulate_event(ScrollWheelEvent {
            position: bounds.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(2000.))),
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
        });
        cx.run_until_parked();
        assert_eq!(input.read_with(cx, |i, _| i.scroll_position()), px(0.));
        let point = bounds.origin + point(px(3.), px(4.));
        cx.simulate_click(point, Modifiers::default());
        assert!(input.read_with(cx, |i, _| i.cursor_offset()) < 10);
    }

    #[gpui::test]
    fn empty_editor_shows_the_translated_placeholder(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| Editor(cx.new(TextInput::multiline)));
        let input = view.read_with(cx, |view, _| view.0.clone());
        cx.update(|w, _| w.refresh());
        cx.run_until_parked();
        input.read_with(cx, |i, _| {
            let shown = i.multiline.as_ref().unwrap().lines[0]
                .shaped
                .text
                .to_string();
            assert_eq!(shown, t("input.text_send"));
            assert_ne!(shown, "input.text_send", "a key is not a placeholder");
        });
    }

    #[gpui::test]
    fn pending_editor_rejects_every_mutation_and_single_line_behavior_is_preserved(
        cx: &mut TestAppContext,
    ) {
        cx.update(bind_keys);
        let (view, cx) = cx.add_window_view(|_, cx| Editor(cx.new(TextInput::multiline)));
        let input = view.read_with(cx, |view, _| view.0.clone());
        input.update(cx, |i, cx| {
            i.set_content("초안\n😀", cx);
            i.read_only = true;
        });
        cx.update(|w, cx| {
            w.focus(&input.focus_handle(cx));
            cx.write_to_clipboard(ClipboardItem::new_string("붙여넣기".into()));
        });
        cx.simulate_keystrokes(&format!(
            "{}-a backspace delete enter {}-x {}-v",
            crate::platform::EDIT_MODIFIER,
            crate::platform::EDIT_MODIFIER,
            crate::platform::EDIT_MODIFIER
        ));
        cx.simulate_input("입력");
        cx.update(|w, cx| {
            input.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(None, "ㅎ", None, w, cx)
            })
        });
        assert_eq!(
            input.read_with(cx, |i, _| i.content.to_string()),
            "초안\n😀"
        );
        input.update(cx, |i, cx| {
            *i = TextInput::new("single", "", false, cx);
        });
        cx.update(|w, cx| {
            w.focus(&input.focus_handle(cx));
            input.update(cx, |i, cx| i.replace_text_in_range(None, "\n", w, cx));
            cx.write_to_clipboard(ClipboardItem::new_string("a\nb".into()));
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(&format!("{}-v", crate::platform::EDIT_MODIFIER));
        assert_eq!(
            input.read_with(cx, |i, _| i.content.to_string()),
            "singlea b"
        );
    }
}
