use super::input::{paste_bytes, pointer_report};
use super::{Connection, TermMode, Terminal, key_sequence, mouse_sequence};
use dgl_core::scroll::{PAGE_DOWN, PAGE_UP, ScrollAssist};
use gpui::{
    Entity, EntityInputHandler, Keystroke, Modifiers, MouseButton, MouseMoveEvent, Pixels, Point,
    ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, VisualTestContext, point, px,
};

#[test]
fn modified_keys_keep_xterm_modifiers_and_application_cursor_mode() {
    for (key, expected) in [
        ("shift-up", "\x1b[1;2A"),
        ("shift-left", "\x1b[1;2D"),
        ("ctrl-left", "\x1b[1;5D"),
        ("alt-right", "\x1b[1;3C"),
        ("ctrl-shift-down", "\x1b[1;6B"),
        ("ctrl-alt-shift-home", "\x1b[1;8H"),
        ("alt-shift-end", "\x1b[1;4F"),
        ("shift-f1", "\x1b[1;2P"),
        ("ctrl-alt-f4", "\x1b[1;7S"),
        ("shift-f5", "\x1b[15;2~"),
        ("ctrl-f12", "\x1b[24;5~"),
        ("ctrl-shift-insert", "\x1b[2;6~"),
        ("alt-delete", "\x1b[3;3~"),
        ("shift-pageup", "\x1b[5;2~"),
        ("ctrl-pagedown", "\x1b[6;5~"),
        ("ctrl-space", "\0"),
        ("ctrl-2", "\0"),
        ("ctrl-/", "\x1f"),
        ("ctrl-6", "\x1e"),
        ("ctrl-8", "\x7f"),
        ("ctrl-c", "\x03"),
        ("ctrl-alt-c", "\x1b\x03"),
        ("ctrl-backspace", "\x08"),
        ("alt-backspace", "\x1b\x7f"),
        ("alt-enter", "\x1b\r"),
        ("alt-space", "\x1b "),
        ("alt-shift-a", "\x1bA"),
        ("shift-tab", "\x1b[Z"),
    ] {
        let key = Keystroke::parse(key).unwrap();
        for mode in [TermMode::NONE, TermMode::APP_CURSOR] {
            assert_eq!(
                key_sequence(&key, mode).unwrap(),
                expected.as_bytes(),
                "{key:?} {mode:?}"
            );
        }
    }
    for (key, normal, application) in [
        ("up", "\x1b[A", "\x1bOA"),
        ("home", "\x1b[H", "\x1bOH"),
        ("end", "\x1b[F", "\x1bOF"),
        ("f1", "\x1bOP", "\x1bOP"),
        ("insert", "\x1b[2~", "\x1b[2~"),
    ] {
        let key = Keystroke::parse(key).unwrap();
        assert_eq!(
            key_sequence(&key, TermMode::NONE).unwrap(),
            normal.as_bytes()
        );
        assert_eq!(
            key_sequence(&key, TermMode::APP_CURSOR).unwrap(),
            application.as_bytes()
        );
    }
    for key in ["a", "shift-a", "space", "cmd-a", "한"] {
        assert_eq!(
            key_sequence(&Keystroke::parse(key).unwrap(), TermMode::NONE),
            None
        );
    }
}

#[test]
fn mouse_encodings_preserve_raw_coordinates_and_modifiers() {
    let plain = Modifiers::default();
    let mods = Modifiers {
        control: true,
        alt: true,
        ..plain
    };
    let normal = TermMode::MOUSE_REPORT_CLICK;
    let sgr = normal | TermMode::SGR_MOUSE;
    assert_eq!(
        mouse_sequence(sgr, 100, 20, 2, false, mods).unwrap(),
        b"\x1b[<26;101;21M"
    );
    assert_eq!(
        mouse_sequence(sgr, 100, 20, 2, true, mods).unwrap(),
        b"\x1b[<26;101;21m"
    );
    assert_eq!(
        mouse_sequence(normal, 100, 20, 2, false, mods).unwrap(),
        [27, 91, 77, 58, 133, 53]
    );
    assert_eq!(
        mouse_sequence(normal, 100, 20, 2, true, mods).unwrap(),
        [27, 91, 77, 59, 133, 53]
    );
    assert_eq!(
        mouse_sequence(normal | TermMode::UTF8_MOUSE, 100, 20, 2, false, mods).unwrap(),
        "\x1b[M:\u{85}5".as_bytes()
    );
    assert!(mouse_sequence(normal, 222, 222, 0, false, plain).is_some());
    assert!(mouse_sequence(normal, 223, 0, 0, false, plain).is_none());
    assert!(mouse_sequence(normal | TermMode::UTF8_MOUSE, 2015, 0, 0, false, plain).is_none());
    assert!(mouse_sequence(sgr, 499, 249, 0, false, plain).is_some());
    assert!(mouse_sequence(TermMode::SGR_MOUSE, 0, 0, 0, false, plain).is_none());
}

#[test]
fn pointer_reports_are_told_apart_from_keys_and_pastes() {
    let plain = Modifiers::default();
    let normal = TermMode::MOUSE_REPORT_CLICK;
    for mode in [
        normal,
        normal | TermMode::SGR_MOUSE,
        normal | TermMode::UTF8_MOUSE,
    ] {
        // Button presses, releases and wheel steps carry coordinates.
        for (code, release) in [(0, false), (2, true), (64, false), (67, false)] {
            let report = mouse_sequence(mode, 5, 3, code, release, plain).unwrap();
            assert!(pointer_report(&report), "{mode:?} {code}");
        }
    }
    let up = Keystroke::parse("up").unwrap();
    assert!(!pointer_report(&key_sequence(&up, TermMode::NONE).unwrap()));
    assert!(!pointer_report(
        &key_sequence(&up, TermMode::APP_CURSOR).unwrap()
    ));
    assert!(!pointer_report(&paste_bytes("hello", true)));
    assert!(!pointer_report(b"a"));
}

fn setup(
    cx: &mut TestAppContext,
) -> (
    tokio::runtime::Runtime,
    Entity<Terminal>,
    &mut VisualTestContext,
) {
    use dgl_core::model::{AuthKind, Credential, HostProfile};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _enter = runtime.enter();
    let host = HostProfile {
        id: "input-fixture".into(),
        alias: "input".into(),
        hostname: "127.0.0.1".into(),
        port: 1,
        username: "test".into(),
        auth: AuthKind::Password,
        credential_ref: "input".into(),
        favorite: false,
        last_connected: 0,
        last_session: None,
        last_pane: None,
    };
    let connection = Connection::start(host, Credential::default(), None);
    let (terminal, cx) = cx.add_window_view(|window, cx| {
        let terminal = Terminal::new(connection, 14, 5000, cx);
        window.focus(&terminal.focus);
        terminal
    });
    cx.run_until_parked();
    drop(_enter);
    (runtime, terminal, cx)
}

fn output(terminal: &Entity<Terminal>, cx: &mut VisualTestContext, bytes: &[u8]) {
    terminal.update(cx, |t, cx| {
        t.parser.advance(&mut t.term, bytes);
        cx.notify();
    });
    cx.run_until_parked();
}

fn take_sent(terminal: &Entity<Terminal>, cx: &mut VisualTestContext) -> Vec<u8> {
    terminal.update(cx, |t, _| std::mem::take(&mut t.sent).concat())
}

fn position(
    terminal: &Entity<Terminal>,
    cx: &VisualTestContext,
    column: usize,
    row: usize,
) -> Point<Pixels> {
    terminal.read_with(cx, |t, _| {
        let (w, h) = t.cell_size();
        t.bounds.origin + point(px((column as f32 + 0.5) * w), px((row as f32 + 0.5) * h))
    })
}

#[gpui::test]
fn link_cells_survive_fragmented_osc_and_forget_overwritten_labels(cx: &mut TestAppContext) {
    use super::{CellPoint, Column, Line, Link};
    let (_runtime, terminal, ui) = setup(cx);
    output(&terminal, ui, b"\x1b]8;;file:///tmp/a%20");
    output(
        &terminal,
        ui,
        "b.png\x1b\\한글 label\x1b]8;;\x1b\\\r\nsrc/main.rs:21".as_bytes(),
    );
    terminal.read_with(ui, |t, _| {
        for column in [0,1,4,6] {
            let link = t.link_at(CellPoint::new(Line(0),Column(column)));
            assert!(matches!(link,Some(Link::File(ref file)) if file.path()=="/tmp/a b.png"), "{link:?}");
        }
        assert!(matches!(t.link_at(CellPoint::new(Line(1),Column(4))), Some(Link::File(file)) if file.line==Some(21)));
    });
    output(&terminal, ui, b"\x1b[H\x1b[2Kplain");
    terminal.read_with(ui, |t, _| {
        assert_eq!(t.link_at(CellPoint::new(Line(0), Column(0))), None)
    });
    assert!(take_sent(&terminal, ui).is_empty());
}

#[gpui::test]
fn restored_link_across_tmux_rows(cx: &mut TestAppContext) {
    use super::{CellPoint, Column, GridSize, Line, Link};
    let (_runtime, terminal, ui) = setup(cx);
    terminal.update(ui,|t,_|{
        t.term.resize(GridSize(28,4));
        t.parser.advance(&mut t.term,b"  /tmp/agent/012345678901\x1b[2;1H  2345.png");
        for (y,x) in [(0,3),(1,5)] {
            let link=t.link_at(CellPoint::new(Line(y),Column(x)));
            assert!(matches!(link,Some(Link::File(ref f)) if f.path()=="/tmp/agent/0123456789012345.png"),"{link:?}");
        }
    });
}

#[gpui::test]
fn key_events_and_ime_commit_do_not_duplicate_input(cx: &mut TestAppContext) {
    let (_runtime, terminal, cx) = setup(cx);
    cx.simulate_keystrokes("ctrl-shift-left alt-enter ctrl-space ctrl-alt-c shift-f5");
    assert_eq!(
        take_sent(&terminal, cx),
        b"\x1b[1;6D\x1b\r\0\x1b\x03\x1b[15;2~"
    );
    cx.simulate_input("A+한글");
    assert_eq!(take_sent(&terminal, cx), "A+한글".as_bytes());
    cx.update(|w, cx| {
        terminal.update(cx, |t, cx| {
            t.replace_and_mark_text_in_range(None, "한", None, w, cx)
        })
    });
    // The IME supplies its commit separately; simulate_keystrokes would inject
    // an extra newline through the test platform's plain-text fallback.
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
        is_held: false,
    });
    assert!(take_sent(&terminal, cx).is_empty());
    cx.update(|w, cx| terminal.update(cx, |t, cx| t.replace_text_in_range(None, "한", w, cx)));
    assert_eq!(take_sent(&terminal, cx), "한".as_bytes());
}

#[gpui::test]
fn restored_mouse_modes_leave_the_one_tmux_reported(cx: &mut TestAppContext) {
    // The core's snapshot restore: every tracking mode reset, then the active one.
    let (_runtime, terminal, cx) = setup(cx);
    let reset = b"\x1b[?1000l\x1b[?1002l\x1b[?1003l";
    for (set, expected) in [
        (&b"\x1b[?1003h"[..], TermMode::MOUSE_MOTION),
        (b"\x1b[?1002h", TermMode::MOUSE_DRAG),
        (b"\x1b[?1000h", TermMode::MOUSE_REPORT_CLICK),
        (b"", TermMode::empty()),
    ] {
        output(&terminal, cx, &[&reset[..], set, b"\x1b[?1006h"].concat());
        let mode = terminal.read_with(cx, |t, _| *t.term.mode());
        assert_eq!(mode & TermMode::MOUSE_MODE, expected);
        assert!(mode.contains(TermMode::SGR_MOUSE));
    }
}

#[gpui::test]
fn mouse_tracking_distinguishes_click_drag_and_hover(cx: &mut TestAppContext) {
    let (_runtime, terminal, cx) = setup(cx);
    let p = position(&terminal, cx, 0, 0);
    let q = position(&terminal, cx, 1, 0);
    let plain = Modifiers::default();
    output(&terminal, cx, b"\x1b[?1000h\x1b[?1006h");
    cx.simulate_event(MouseMoveEvent {
        position: p,
        ..Default::default()
    });
    assert!(take_sent(&terminal, cx).is_empty());
    cx.simulate_mouse_down(p, MouseButton::Right, plain);
    cx.simulate_mouse_move(q, MouseButton::Right, plain);
    cx.simulate_mouse_up(q, MouseButton::Right, plain);
    assert_eq!(take_sent(&terminal, cx), b"\x1b[<2;1;1M\x1b[<2;2;1m");
    output(&terminal, cx, b"\x1b[?1002h");
    cx.simulate_mouse_down(p, MouseButton::Middle, plain);
    cx.simulate_mouse_move(p, MouseButton::Middle, plain);
    cx.simulate_mouse_move(q, MouseButton::Middle, plain);
    cx.simulate_mouse_up(q, MouseButton::Middle, plain);
    assert_eq!(
        take_sent(&terminal, cx),
        b"\x1b[<1;1;1M\x1b[<33;2;1M\x1b[<1;2;1m"
    );
    output(&terminal, cx, b"\x1b[?1003h");
    let mods = Modifiers {
        control: true,
        alt: true,
        ..plain
    };
    for _ in 0..2 {
        cx.simulate_event(MouseMoveEvent {
            position: p,
            modifiers: mods,
            ..Default::default()
        });
    }
    assert_eq!(take_sent(&terminal, cx), b"\x1b[<59;1;1M");
    let shifted = Modifiers {
        shift: true,
        ..plain
    };
    cx.simulate_mouse_down(p, MouseButton::Left, shifted);
    cx.simulate_mouse_move(q, MouseButton::Left, shifted);
    cx.simulate_mouse_up(q, MouseButton::Left, shifted);
    assert!(take_sent(&terminal, cx).is_empty());
    assert!(terminal.read_with(cx, |t, _| t.term.selection.is_some()));
    cx.simulate_mouse_down(p, MouseButton::Left, plain);
    assert!(terminal.read_with(cx, |t, _| t.term.selection.is_none()));
    // Releasing outside the terminal still completes the remote press.
    cx.simulate_mouse_up(point(px(-5.), px(-5.)), MouseButton::Left, shifted);
    assert_eq!(take_sent(&terminal, cx), b"\x1b[<0;1;1M\x1b[<4;1;1m");
    terminal.update(cx, |t, _| t.enabled = false);
    cx.simulate_event(MouseMoveEvent {
        position: q,
        ..Default::default()
    });
    assert!(take_sent(&terminal, cx).is_empty());
}

#[gpui::test]
fn wheel_keeps_magnitude_fraction_direction_and_local_override(cx: &mut TestAppContext) {
    let (_runtime, terminal, cx) = setup(cx);
    let p = position(&terminal, cx, 0, 0);
    let plain = Modifiers::default();
    output(&terminal, cx, b"\x1b[?1000h\x1b[?1006h");
    let wheel = |cx: &mut VisualTestContext, delta, modifiers| {
        cx.simulate_event(ScrollWheelEvent {
            position: p,
            delta,
            modifiers,
            touch_phase: TouchPhase::Moved,
        });
    };
    wheel(cx, ScrollDelta::Lines(point(0., 3.)), plain);
    assert_eq!(take_sent(&terminal, cx), b"\x1b[<64;1;1M".repeat(3));
    wheel(cx, ScrollDelta::Lines(point(-2., 0.)), plain);
    assert_eq!(take_sent(&terminal, cx), b"\x1b[<67;1;1M".repeat(2));
    wheel(cx, ScrollDelta::Pixels(point(px(0.), px(0.))), plain);
    assert!(take_sent(&terminal, cx).is_empty());
    let height = terminal.read_with(cx, |t, _| t.cell_size().1);
    for _ in 0..3 {
        wheel(
            cx,
            ScrollDelta::Pixels(point(px(0.), px(height / 4.))),
            plain,
        );
    }
    assert!(take_sent(&terminal, cx).is_empty());
    wheel(
        cx,
        ScrollDelta::Pixels(point(px(0.), px(height / 4.))),
        plain,
    );
    assert_eq!(take_sent(&terminal, cx), b"\x1b[<64;1;1M");
    wheel(
        cx,
        ScrollDelta::Lines(point(0., -2.)),
        Modifiers {
            control: true,
            ..plain
        },
    );
    assert!(
        take_sent(&terminal, cx).is_empty(),
        "Ctrl+vertical wheel never reaches the remote mouse"
    );
    output(&terminal, cx, "history\r\n".repeat(100).as_bytes());
    wheel(
        cx,
        ScrollDelta::Lines(point(0., 4.)),
        Modifiers {
            shift: true,
            ..plain
        },
    );
    assert!(take_sent(&terminal, cx).is_empty());
    assert_eq!(
        terminal.read_with(cx, |t, _| t.term.grid().display_offset()),
        4
    );
    output(&terminal, cx, b"\x1b[?1000l\x1b[?1049h\x1b[?1007h\x1b[?1h");
    wheel(cx, ScrollDelta::Lines(point(0., -2.)), plain);
    assert_eq!(take_sent(&terminal, cx), b"\x1bOB\x1bOB");
}

#[gpui::test]
fn scroll_assist_pages_mouseless_alternate_screens_only(cx: &mut TestAppContext) {
    let (_runtime, terminal, cx) = setup(cx);
    let p = position(&terminal, cx, 0, 0);
    let plain = Modifiers::default();
    let wheel = |cx: &mut VisualTestContext, lines: f32, modifiers| {
        cx.simulate_event(ScrollWheelEvent {
            position: p,
            delta: ScrollDelta::Lines(point(0., lines)),
            modifiers,
            touch_phase: TouchPhase::Moved,
        });
    };
    let assist =
        |cx: &mut VisualTestContext, mode| terminal.update(cx, |t, _| t.scroll_assist = mode);
    let hint = |cx: &mut VisualTestContext| {
        terminal.update(cx, |t, _| t.page_hint.map(|(up, count, _)| (up, count)))
    };
    output(&terminal, cx, b"\x1b[?1049h\x1b[?1007h");
    wheel(cx, 1., plain);
    assert_eq!(
        take_sent(&terminal, cx),
        b"\x1b[A",
        "auto without a CLI in the pane keeps Up/Down"
    );
    assert_eq!(hint(cx), None, "arrow keys show no page hint");
    assist(cx, ScrollAssist::On);
    wheel(cx, 1., plain);
    assert_eq!(
        take_sent(&terminal, cx),
        PAGE_UP,
        "a gesture pages on its first row"
    );
    assert_eq!(hint(cx), Some((true, 0)), "the sent page key flashes");
    wheel(cx, -1., plain);
    assert_eq!(
        take_sent(&terminal, cx),
        PAGE_DOWN,
        "reversing starts a new gesture"
    );
    assert_eq!(
        hint(cx),
        Some((false, 1)),
        "each page key restarts the hint"
    );
    wheel(
        cx,
        1.,
        Modifiers {
            shift: true,
            ..plain
        },
    );
    assert!(take_sent(&terminal, cx).is_empty(), "Shift stays local");
    output(&terminal, cx, b"\x1b[?1000h\x1b[?1006h");
    wheel(cx, 1., plain);
    assert_eq!(
        take_sent(&terminal, cx),
        b"\x1b[<64;1;1M",
        "mouse-tracking programs keep wheel reports"
    );
    output(&terminal, cx, b"\x1b[?1000l\x1b[?1049l");
    wheel(cx, 1., plain);
    assert!(
        take_sent(&terminal, cx).is_empty(),
        "the normal screen scrolls locally"
    );
    output(&terminal, cx, b"\x1b[?1049h");
    assist(cx, ScrollAssist::Off);
    wheel(cx, -1., plain);
    assert_eq!(take_sent(&terminal, cx), b"\x1b[B");
}

#[gpui::test]
fn one_shot_modifiers_combine_consume_once_and_ignore_paste_mouse(cx: &mut TestAppContext) {
    use dgl_core::input::{Modifier, Modifiers as M, TerminalKey, TerminalShortcut as S};
    let (_runtime, terminal, cx) = setup(cx);
    terminal.update(cx, |t, _| {
        t.shortcut(S::Modifier(Modifier::Ctrl));
        t.shortcut(S::Modifier(Modifier::Alt));
    });
    cx.simulate_input("c");
    assert_eq!(take_sent(&terminal, cx), b"\x1b\x03");
    cx.simulate_input("c");
    assert_eq!(take_sent(&terminal, cx), b"c");
    terminal.update(cx, |t, _| {
        t.shortcut(S::Modifier(Modifier::Shift));
        t.shortcut(S::Modifier(Modifier::Shift));
        assert_eq!(t.modifiers, M::default());
        t.shortcut(S::Modifier(Modifier::Ctrl));
        t.send(b"paste".to_vec());
        assert!(t.modifiers.control);
        t.shortcut(S::Modifier(Modifier::Alt));
        t.shortcut(S::Key(TerminalKey::ShiftLeft));
        assert_eq!(t.modifiers, M::default());
    });
    assert_eq!(take_sent(&terminal, cx), b"paste\x1b[1;8D");
    terminal.update(cx, |t, _| t.shortcut(S::Modifier(Modifier::Ctrl)));
    cx.simulate_input("한");
    assert!(take_sent(&terminal, cx).is_empty());
    terminal.read_with(cx, |t, _| {
        assert!(t.modifiers.control);
        assert_eq!(
            t.notice.as_ref().unwrap().duration,
            crate::snackbar::SnackbarDuration::Short
        );
    });
    terminal.update(cx, |t, _| {
        t.enabled = false;
        t.sync_modifiers();
        assert_eq!(t.modifiers, M::default());
    });
}

#[gpui::test]
fn selection_menu_only_intercepts_a_right_press_on_selected_cells(cx: &mut TestAppContext) {
    use super::{Link, SelectionRequest, WindowTerminal};
    use gpui::AppContext;
    use std::{cell::RefCell, rc::Rc};

    let (_runtime, terminal, ui) = setup(cx);
    let requests = Rc::new(RefCell::new(Vec::new()));
    let (_owner, _subscription) = ui.update(|_, cx| {
        let connection = terminal.read(cx).connection.clone();
        let owner = cx.new(|cx| WindowTerminal::new(connection, 14, 5000, cx));
        terminal.update(cx, |t, _| t.owner = Some(owner.downgrade()));
        let sink = requests.clone();
        let subscription = cx.subscribe(&owner, move |_, request: &SelectionRequest, _| {
            sink.borrow_mut().push(request.clone());
        });
        (owner, subscription)
    });
    let plain = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..plain
    };
    let drag = |ui: &mut VisualTestContext, from, to, mods| {
        ui.simulate_mouse_down(from, MouseButton::Left, mods);
        ui.simulate_mouse_move(to, MouseButton::Left, mods);
        ui.simulate_mouse_up(to, MouseButton::Left, mods);
    };
    let right = |ui: &mut VisualTestContext, p| {
        ui.simulate_mouse_down(p, MouseButton::Right, plain);
        ui.simulate_mouse_up(p, MouseButton::Right, plain);
    };
    output(
        &terminal,
        ui,
        "x \x1b]8;;https://example.org/doc\x07한글\x1b]8;;\x07 end\r\nnext".as_bytes(),
    );
    let at = |x, y| position(&terminal, ui, x, y);
    let (outside, start, inside, end, next) = (at(0, 0), at(2, 0), at(3, 0), at(5, 0), at(2, 1));
    right(ui, inside);
    drag(ui, start, end, plain);
    right(ui, outside);
    assert!(requests.borrow().is_empty());
    right(ui, inside);
    {
        let entries = requests.borrow();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].position, inside);
        assert_eq!(&*entries[0].text, "한글");
        assert_eq!(
            entries[0].link,
            Some(Link::Web("https://example.org/doc".into()))
        );
        assert!(entries[0].paste.is_none());
    }
    output(&terminal, ui, b"\x1b[?1000h\x1b[?1006h");
    drag(ui, start, next, shift);
    assert_eq!(requests.borrow().len(), 1);
    right(ui, next);
    assert_eq!(&*requests.borrow()[1].text, "한글 end\nnex");
    assert!(requests.borrow()[1].link.is_none());
    assert!(take_sent(&terminal, ui).is_empty());
    // An unselected cell still belongs to the remote application, press and release.
    right(ui, outside);
    assert_eq!(take_sent(&terminal, ui), b"\x1b[<2;1;1M\x1b[<2;1;1m");
    drag(ui, start, end, shift);
    output(&terminal, ui, b"\x1b[H\x1b[2Kchanged");
    right(ui, inside);
    assert_eq!(requests.borrow().len(), 2);
    assert_eq!(take_sent(&terminal, ui), b"\x1b[<2;4;1M\x1b[<2;4;1m");

    // A selected path can span multiple words. A plain URL uses the whole
    // clicked token, but an unsupported OSC 8 destination hides link actions.
    let url = "https://example.org/test";
    let path = "/tmp/My Documents/result file.md";
    for (wire, label, expected) in [
        (path.to_owned(), path, Some(path)),
        (url.to_owned(), url, Some(url)),
        (
            format!("\x1b]8;;javascript:alert(1)\x07{url}\x1b]8;;\x07"),
            url,
            None,
        ),
    ] {
        output(&terminal, ui, format!("\x1b[H\x1b[2K{wire}").as_bytes());
        let last = position(&terminal, ui, label.len() - 1, 0);
        drag(ui, outside, last, shift);
        right(ui, last);
        let request = requests.borrow_mut().pop().unwrap();
        assert_eq!(&*request.text, label);
        assert_eq!(request.link.as_ref().map(Link::destination), expected);
        assert!(take_sent(&terminal, ui).is_empty());
    }
}

#[gpui::test]
fn copy_keeps_a_shift_drag_selection_that_a_redraw_erased(cx: &mut TestAppContext) {
    let (_runtime, terminal, cx) = setup(cx);
    let copy = |cx: &mut VisualTestContext| {
        let key = if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-shift-c"
        };
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: Keystroke::parse(key).unwrap(),
            is_held: false,
        });
        cx.update(|_, cx| cx.read_from_clipboard())
            .and_then(|item| item.text())
    };
    // A mouse-capturing program, as Claude Code's fullscreen UI is.
    output(&terminal, cx, b"\x1b[?1000h\x1b[?1006hhello world");
    let shifted = Modifiers {
        shift: true,
        ..Default::default()
    };
    cx.simulate_mouse_down(position(&terminal, cx, 0, 0), MouseButton::Left, shifted);
    cx.simulate_mouse_move(position(&terminal, cx, 4, 0), MouseButton::Left, shifted);
    cx.simulate_mouse_up(position(&terminal, cx, 4, 0), MouseButton::Left, shifted);
    assert!(take_sent(&terminal, cx).is_empty());
    // The program repaints the line: erasing it drops the local selection.
    output(&terminal, cx, b"\r\x1b[2Kspinner");
    assert!(terminal.read_with(cx, |t, _| t.term.selection.is_none()));
    assert_eq!(copy(cx).as_deref(), Some("hello"));
    // A visible selection is copied as shown.
    cx.simulate_mouse_down(position(&terminal, cx, 0, 0), MouseButton::Left, shifted);
    cx.simulate_mouse_move(position(&terminal, cx, 2, 0), MouseButton::Left, shifted);
    cx.simulate_mouse_up(position(&terminal, cx, 2, 0), MouseButton::Left, shifted);
    assert_eq!(copy(cx).as_deref(), Some("spi"));
    // A click forgets the last selection, so a later copy keeps the clipboard as it was.
    cx.simulate_mouse_down(position(&terminal, cx, 0, 0), MouseButton::Left, shifted);
    cx.simulate_mouse_up(position(&terminal, cx, 0, 0), MouseButton::Left, shifted);
    output(&terminal, cx, b"\r\x1b[2K");
    assert_eq!(copy(cx).as_deref(), Some("spi"));
}

fn target(pane: &str, generation: u64) -> dgl_core::flow::PaneTarget {
    dgl_core::flow::PaneTarget {
        connection: 1,
        pane_id: pane.into(),
        generation: dgl_core::flow::Generation {
            connection: 1,
            pane: generation,
            size: 0,
        },
    }
}

#[test]
fn a_key_burst_is_held_and_sent_together_instead_of_overrunning_the_queue() {
    use super::input::{Admission, INPUT_IN_FLIGHT, InputBacklog};
    let pane = target("%1", 1);
    let mut backlog = InputBacklog::default();
    // Below the limit keys are pipelined one request each, as before.
    assert!(matches!(
        backlog.admit(&pane, b"a".to_vec(), true, INPUT_IN_FLIGHT - 1),
        Admission::Send(b) if b == b"a"
    ));
    for key in [&b"b"[..], b"c", b"\r"] {
        assert!(matches!(
            backlog.admit(&pane, key.to_vec(), true, INPUT_IN_FLIGHT),
            Admission::Held
        ));
    }
    // A completion that leaves the pane at the limit sends nothing yet.
    assert_eq!(backlog.release(Some(&pane), INPUT_IN_FLIGHT), Ok(None));
    // Keys keep their order behind the held ones even once a slot is free.
    assert!(matches!(
        backlog.admit(&pane, b"d".to_vec(), false, 0),
        Admission::Held
    ));
    // A pointer report would pass the held keys and must be checked alone.
    assert!(matches!(
        backlog.admit(&pane, b"\x1b[<0;1;1M".to_vec(), true, 0),
        Admission::Skipped
    ));
    // A viewport change keeps the destination.
    let resized = dgl_core::flow::PaneTarget {
        generation: dgl_core::flow::Generation {
            size: 3,
            ..pane.generation.clone()
        },
        ..pane.clone()
    };
    assert_eq!(
        backlog.release(Some(&resized), INPUT_IN_FLIGHT - 1),
        Ok(Some((b"bc\rd".to_vec(), true)))
    );
    assert_eq!(backlog.release(Some(&pane), 0), Ok(None));
}

#[test]
fn held_keys_never_outlive_a_failure_or_their_destination() {
    use super::input::{Admission, INPUT_IN_FLIGHT, InputBacklog};
    let pane = target("%1", 1);
    let mut backlog = InputBacklog::default();
    backlog.admit(&pane, b"x".to_vec(), true, INPUT_IN_FLIGHT);
    // An earlier key failed: what was typed after it is not sent.
    assert!(backlog.discard());
    assert!(!backlog.discard());
    assert_eq!(backlog.release(Some(&pane), 0), Ok(None));
    // Recovery replaced the pane generation: held keys are dropped, never resent.
    backlog.admit(&pane, b"y".to_vec(), true, INPUT_IN_FLIGHT);
    assert_eq!(backlog.release(Some(&target("%1", 2)), 0), Err(()));
    backlog.admit(&pane, b"y".to_vec(), true, INPUT_IN_FLIGHT);
    assert_eq!(backlog.release(None, 0), Err(()));
    // New input for another pane drops keys held for the old one.
    backlog.admit(&pane, b"z".to_vec(), true, INPUT_IN_FLIGHT);
    let other = target("%2", 1);
    assert!(matches!(
        backlog.admit(&other, b"w".to_vec(), true, 0),
        Admission::Send(b) if b == b"w"
    ));
    // One request holds at most what the core accepts.
    let mut full = InputBacklog::default();
    full.admit(&pane, vec![b'a'; 65536], true, INPUT_IN_FLIGHT);
    assert!(matches!(
        full.admit(&pane, b"b".to_vec(), true, INPUT_IN_FLIGHT),
        Admission::Overflow
    ));
}
