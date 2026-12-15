//! Resolve a gesture from cells (including scrollback), never from a log of
//! received bytes. OSC 8 survives a redraw only as long as its cells do.
use super::*;
use dgl_core::{flow::PaneTarget, sftp::PreviewFile};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    Web(String),
    File(PreviewFile),
}

pub(crate) struct LinkClick {
    pub target: PaneTarget,
    pub link: Link,
}
impl EventEmitter<LinkClick> for WindowTerminal {}

impl Link {
    fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 4096 {
            return None;
        }
        if let Some((scheme, _)) = raw.split_once("://")
            && (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        {
            if raw.len() > 2048
                || raw.contains('\\')
                || raw.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                return None;
            }
            let url = url::Url::parse(raw).ok()?;
            return (url.has_host() && url.username().is_empty() && url.password().is_none())
                .then(|| Self::Web(url.into()));
        }
        PreviewFile::parse(raw).map(Self::File)
    }

    fn at(text: &str, i: usize) -> Option<Self> {
        let i = text.floor_char_boundary(i);
        let before = &text[..i];
        // Preserve spaces in quoted paths and Markdown destinations. Clicking
        // the label of an unrendered Markdown reference works too.
        if let Some(start) = before.rfind('[')
            && let Some((label, rest)) = text[start..].split_once("](")
            && let Some((dest, _)) = rest.split_once(')')
            && i < start + label.len() + dest.len() + 3
            && let Some(link) = Self::parse(dest)
        {
            return Some(link);
        }
        for quote in ['"', '\'', '\u{60}'] {
            if let Some((_, left)) = before.rsplit_once(quote)
                && let Some((right, _)) = text[i..].split_once(quote)
                && let Some(link) = Self::parse(&format!("{left}{right}"))
            {
                return Some(link);
            }
        }
        let separator =
            |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\u{60}' | '<' | '>' | '│');
        let start = before.rsplit(separator).next()?.len();
        let end = text[i..].split(separator).next()?.len();
        if end == 0 {
            return None;
        }
        let mut raw = text[i - start..i + end]
            .trim_start_matches(['(', '[', '{'])
            .trim_end_matches(['.', ',', ';', '!', ':', '。', '，']);
        for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
            if raw.ends_with(close) && raw.matches(close).count() > raw.matches(open).count() {
                raw = raw.strip_suffix(close)?;
            }
        }
        Self::parse(raw)
    }
}

impl Terminal {
    // tmux capture-pane restores each row with a cursor move, losing
    // WRAPLINE. Accept a long path near the margin with a continuation
    // aligned no further right than its start (as in the Android bridge).
    fn link_wrap(&self, y: Line) -> Option<(usize, usize)> {
        let grid = self.term.grid();
        if y >= grid.bottommost_line() {
            return None;
        }
        let row = &grid[y];
        if row[grid.last_column()].flags.contains(Flags::WRAPLINE) {
            return Some((grid.columns(), 0));
        }
        let next = &grid[Line(y.0 + 1)];
        let word = |c: char| !c.is_whitespace() && !"()[]{}'\"\u{60},".contains(c);
        let mut end = grid.columns();
        while end > 0 && row[Column(end - 1)].c == ' ' {
            end -= 1;
        }
        if grid.columns() - end > 8 || end < 16 {
            return None;
        }
        let mut start = end;
        while start > 0 && word(row[Column(start - 1)].c) {
            start -= 1;
        }
        if end - start < 16 {
            return None;
        }
        let mut indent = 0;
        while indent < start && next[Column(indent)].c == ' ' {
            indent += 1;
        }
        if !word(next[Column(indent)].c) {
            return None;
        }
        let looks_like_path = (start..end).any(|x| matches!(row[Column(x)].c, '/' | '\\' | '.'));
        if !looks_like_path {
            return None;
        }
        Some((end, indent))
    }

    pub(super) fn link_at(&self, mut p: CellPoint) -> Option<Link> {
        let grid = self.term.grid();
        if grid[p].flags.contains(Flags::WIDE_CHAR_SPACER) && p.column.0 > 0 {
            p.column.0 -= 1;
        }
        if grid[p].flags.contains(Flags::HIDDEN) {
            return None;
        }
        if let Some(link) = grid[p].hyperlink() {
            return Link::parse(link.uri());
        }
        let mut first = p.line;
        while first > grid.topmost_line()
            && p.line.0 - first.0 < 32
            && self.link_wrap(Line(first.0 - 1)).is_some()
        {
            first.0 -= 1;
        }
        let mut text = String::new();
        let mut index = None;
        let mut indent = 0;
        for y in first.0..=grid.bottommost_line().0.min(p.line.0 + 32) {
            let row = &grid[Line(y)];
            let wrap = self.link_wrap(Line(y));
            let end = wrap.map_or(grid.columns(), |(end, _)| end);
            for x in indent..end {
                let cell = &row[Column(x)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                if y == p.line.0 && x == p.column.0 {
                    index = Some(text.len());
                }
                if cell.flags.contains(Flags::HIDDEN) {
                    text.push(' ');
                    continue;
                }
                text.push(cell.c);
                if let Some(marks) = cell.zerowidth() {
                    text.extend(marks);
                }
            }
            let Some((_, next)) = wrap else {
                break;
            };
            indent = next;
        }
        Link::at(&text, index?)
    }

    pub(super) fn click_link(&self, e: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        if e.button != MouseButton::Left
            || !(e.modifiers.platform || e.modifiers.control)
            || e.modifiers.shift
            || e.modifiers.alt
        {
            return false;
        }
        let Some(owner) = &self.font_owner else {
            return false;
        };
        let Some(link) = self.link_at(self.point(e.position)) else {
            return false;
        };
        let state = self.connection.state();
        let Some(pane) = self.pane_id.as_deref() else {
            return false;
        };
        let target = if pane == "shell" {
            state.input_target()
        } else {
            state.render_targets.get(pane).cloned()
        };
        if let Some(target) = target.filter(|t| state.accepts_pointer() && state.accepts_output(t))
        {
            let _ = owner.update(cx, |_, cx| cx.emit(LinkClick { target, link }));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Link;
    #[test]
    fn links_and_file_references() {
        for (s, i) in [
            ("here [see](images/my screen.png)", 7),
            (" \u{60}src/main.rs:42\u{60}", 8),
            (" (./notes.md).", 4),
            ("사진 '한 글.jpg'", 10),
        ] {
            assert!(matches!(Link::at(s, i), Some(Link::File(_))), "{s}");
        }
        assert_eq!(
            Link::at("see (https://example.org/a(b)).", 10),
            Some(Link::Web("https://example.org/a(b)".into()))
        );
        for s in [
            "javascript:alert(1)",
            "file://evil/path.png",
            "https://a@b/",
            "http://x/\ny",
            "data:text",
        ] {
            assert!(Link::parse(s).is_none(), "{s}");
        }
    }
}
