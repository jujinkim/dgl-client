//! File-only editing behavior. The terminal composer retains its own input rules.
use super::*;

type Change = (SharedString, Range<usize>);

#[derive(Default)]
pub(super) struct Code {
    undo: std::collections::VecDeque<Change>,
    redo: Vec<Change>,
    pub(super) no_wrap: bool,
    too_large: bool,
}

impl TextInput {
    pub fn code(value: &str, cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(value, "", false, cx);
        input.multiline = Some(Multiline::default());
        input.code = Some(Code::default());
        input.fill_height = true;
        input.selected_range = 0..0;
        input
    }

    pub fn selection(&self) -> (&str, usize, usize) {
        let prefix = &self.content[..self.selected_range.start];
        (
            &self.content[self.selected_range.clone()],
            prefix.matches('\n').count() + 1,
            prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1,
        )
    }

    pub fn go_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let start = self
            .content
            .split_inclusive('\n')
            .take(line.saturating_sub(1))
            .map(str::len)
            .sum::<usize>();
        self.selected_range =
            start..start + self.content[start..].split('\n').next().unwrap_or("").len();
        self.selection_reversed = false;
        self.reveal_cursor();
        cx.notify();
    }

    pub fn rejected_size(&self) -> bool {
        self.code.as_ref().is_some_and(|code| code.too_large)
    }

    pub(super) fn prepare_change(
        &mut self,
        range: &Range<usize>,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(code) = &mut self.code {
            code.too_large =
                self.content.len() - range.len() + text.len() > dgl_core::sftp::TEXT_LIMIT as usize;
            if code.too_large {
                cx.notify();
                return false;
            }
            self.remember_change();
        }
        self.edit_revision += 1;
        true
    }

    fn remember_change(&mut self) {
        if let Some(code) = self.code.as_mut()
            && self.marked_range.is_none()
        {
            if code.undo.len() >= 32 {
                code.undo.pop_front();
            }
            code.undo
                .push_back((self.content.clone(), self.selected_range.clone()));
            code.redo.clear();
            code.too_large = false;
        }
    }

    pub fn history(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.read_only || self.is_composing() {
            return;
        }
        let Some(code) = &mut self.code else { return };
        let current = (self.content.clone(), self.selected_range.clone());
        let previous = if redo {
            let Some(next) = code.redo.pop() else { return };
            code.undo.push_back(current);
            next
        } else {
            let Some(previous) = code.undo.pop_back() else {
                return;
            };
            code.redo.push(current);
            previous
        };
        self.edit_revision += 1;
        (self.content, self.selected_range) = previous;
        code.too_large = false;
        self.selection_reversed = false;
        self.reveal_cursor();
        cx.notify();
    }

    pub fn wraps(&self) -> bool {
        !self.code.as_ref().unwrap().no_wrap
    }

    pub fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        let code = self.code.as_mut().unwrap();
        code.no_wrap = !code.no_wrap;
        self.reveal_cursor();
        cx.notify();
    }

    pub fn find_replace(
        &mut self,
        query: &str,
        replacement: Option<&str>,
        all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if query.is_empty() || self.is_composing() {
            return Ok(());
        }
        if let Some(replace) = replacement {
            if self.read_only {
                return Ok(());
            }
            if all {
                let count = self.content.matches(query).count();
                if count == 0 {
                    return Err("editor.no_match");
                }
                if self.content.len() + replace.len().saturating_sub(query.len()) * count
                    > dgl_core::sftp::TEXT_LIMIT as usize
                {
                    return Err("editor.unsupported");
                }
                let new = self.content.replace(query, replace);
                self.remember_change();
                self.edit_revision += 1;
                self.content = new.into();
                self.move_to(0, cx);
                return Ok(());
            }
            if &self.content[self.selected_range.clone()] == query {
                self.replace_text_in_range(None, replace, window, cx);
                return Ok(());
            }
        }
        let start = self.selected_range.end;
        let index = self.content[start..]
            .find(query)
            .map(|i| i + start)
            .or_else(|| self.content.find(query))
            .ok_or("editor.no_match")?;
        self.selected_range = index..index + query.len();
        self.selection_reversed = false;
        self.reveal_cursor();
        cx.notify();
        Ok(())
    }
}

// Lightweight highlighting for common configuration files and scripts.
// All ranges are UTF-8 byte offsets, as required by GPUI TextRun.
pub(super) fn highlight(text: &str, run: TextRun, palette: crate::theme::Palette) -> Vec<TextRun> {
    let bytes = text.as_bytes();
    let mut runs = vec![];
    let mut plain = 0;
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let b = bytes[i];
        i += 1;
        let color = if b == b'#' || (b == b'/' && bytes.get(i) == Some(&b'/')) {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            palette.muted
        } else if matches!(b, b'"' | b'\'') {
            while i < bytes.len() && bytes[i] != b'\n' {
                let c = bytes[i];
                i += 1;
                if c == b {
                    break;
                }
                if c == b'\\' && i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            palette.caution
        } else if b.is_ascii_alphanumeric() || b == b'_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if !b.is_ascii_digit()
                && !matches!(
                    &text[start..i],
                    "true"
                        | "false"
                        | "null"
                        | "if"
                        | "then"
                        | "else"
                        | "fi"
                        | "for"
                        | "in"
                        | "do"
                        | "done"
                        | "export"
                        | "return"
                        | "function"
                        | "def"
                        | "class"
                        | "import"
                        | "const"
                        | "let"
                        | "var"
                )
            {
                continue;
            }
            palette.accent
        } else {
            continue;
        };
        if start > plain {
            runs.push(TextRun {
                len: start - plain,
                ..run.clone()
            });
        }
        runs.push(TextRun {
            len: i - start,
            color: rgb(color).into(),
            ..run.clone()
        });
        plain = i;
    }
    if plain < text.len() || runs.is_empty() {
        runs.push(TextRun {
            len: text.len() - plain,
            ..run
        });
    }
    runs
}
