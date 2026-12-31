//! Render only native text, tables and code. Link actions come from the same
//! parse as the visible label, never from scanning or rewriting the raw body.
use super::model::valid_path;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum VibeBlock {
    Text {
        spans: Vec<VibeSpan>,
    },
    Code {
        language: String,
        text: String,
    },
    Table {
        columns: Vec<VibeColumn>,
        rows: Vec<Vec<Vec<VibeSpan>>>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VibeColumn {
    pub align: VibeAlignment,
    /// Preferred width in character cells. The clients constrain and wrap wide cells.
    pub width: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VibeAlignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VibeSpan {
    pub text: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub code: bool,
}

/// The start of a long report as plain text. Empty if the whole text is short enough to show.
pub(super) fn excerpt(blocks: &[VibeBlock]) -> String {
    const LIMIT: usize = 220;
    let short = blocks.len() <= 4 && blocks.iter().all(|b| matches!(b, VibeBlock::Text { .. }));
    let text = blocks
        .iter()
        .filter_map(|b| match b {
            VibeBlock::Text { spans } => Some(spans.iter().map(|s| s.text.as_str()).collect()),
            VibeBlock::Code { text, .. } => Some(text.clone()),
            VibeBlock::Table { .. } => None,
        })
        .collect::<Vec<String>>()
        .join(" ");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut start: String = text.chars().take(LIMIT).collect();
    if start.len() < text.len() {
        start.push('…');
    } else if short {
        return String::new();
    }
    start
}

#[derive(Default)]
struct Line {
    spans: Vec<VibeSpan>,
    bold: usize,
    italic: usize,
    // CommonMark treats unfinished code spans as ordinary text. While the
    // response is arriving, don't make a link following an unmatched tick live.
    unfinished: bool,
}

impl Line {
    fn push(&mut self, s: &str, code: bool) {
        if s.is_empty() {
            return;
        }
        let (bold, italic) = (self.bold > 0, self.italic > 0);
        if let Some(last) = self.spans.last_mut()
            && (last.bold, last.italic, last.code) == (bold, italic, code)
        {
            last.text.push_str(s);
        } else {
            self.spans.push(VibeSpan {
                text: s.into(),
                bold,
                italic,
                code,
            });
        }
    }

    fn finish(&mut self, blocks: &mut Vec<VibeBlock>) {
        if !self.spans.is_empty() {
            blocks.push(VibeBlock::Text {
                spans: std::mem::take(&mut self.spans),
            });
        }
        self.unfinished = false;
    }
}

fn outside_project(path: &str) -> bool {
    path.starts_with(['/', '~']) || path.as_bytes().get(1) == Some(&b':')
}

/// What to read for a file that the project's text editor cannot show: an image,
/// or a full path from an answer. None means the editor.
pub fn preview_link(root: &str, link: &str) -> Option<String> {
    let file = crate::sftp::PreviewFile::parse(link)?;
    if outside_project(file.path()) {
        return Some(link.to_owned());
    }
    file.image
        .then(|| format!("{}/{link}", root.trim_end_matches(['/', '\\'])))
}

/// A file that the project's editor can open, or a full path that only the
/// read-only preview takes. Nothing is read before the user selects it.
fn add_link(links: &mut Vec<String>, dest: &str, image: bool) -> bool {
    let file = crate::sftp::PreviewFile::parse(dest);
    if image && !file.as_ref().is_some_and(|f| f.image) {
        return false;
    }
    let mut path = dest.trim_start_matches("./");
    let mut full = false;
    if let Some(file) = &file {
        if outside_project(file.path()) {
            full = true;
            path = dest;
        } else if file.line.is_some() {
            // The editor takes the name alone.
            path = file.path().trim_start_matches("./");
        }
    }
    if path == "." || !(full || valid_path(path)) {
        return false;
    }
    if links.iter().any(|s| s == path) {
        return true;
    }
    if links.len() == 16 {
        return false;
    }
    links.push(path.to_owned());
    true
}

pub(super) fn parse(body: &str) -> (Vec<VibeBlock>, Vec<String>) {
    if body.is_empty() {
        return Default::default();
    }
    let mut line = Line::default();
    let mut blocks = Vec::new();
    let mut links = Vec::new();
    let mut lists = Vec::new();
    let mut code = None;
    let mut skip = 0;
    let mut cells = 0;
    let parser = Parser::new_ext(body, Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS);
    for (event, range) in parser.into_offset_iter() {
        // Bound native layout work and table padding for pathological output.
        // Empty blocks mean "show the entire original, without actions".
        if blocks.len() > 2048 || cells > 4096 || line.spans.len() > 4096 {
            return Default::default();
        }
        if skip != 0 {
            match event {
                Event::Start(_) => skip += 1,
                Event::End(_) => skip -= 1,
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                line.finish(&mut blocks);
                let label = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_owned()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                code = Some((label, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                let (language, text) = code.take().unwrap();
                blocks.push(VibeBlock::Code { language, text });
            }
            Event::Text(text) => {
                if let Some((_, contents)) = &mut code {
                    contents.push_str(&text);
                } else {
                    line.unfinished |= text.contains('`');
                    line.push(&text, false);
                }
            }
            Event::Code(text) => line.push(&text, true),
            Event::Start(Tag::Link {
                link_type: LinkType::Inline,
                dest_url,
                ..
            }) if !line.unfinished
                && !body[range.clone()].contains('\\')
                && add_link(&mut links, &dest_url, false) => {}
            Event::Start(Tag::Image {
                link_type: LinkType::Inline,
                dest_url,
                ..
            }) if !line.unfinished
                && !body[range.clone()].contains('\\')
                && add_link(&mut links, &dest_url, true) => {}
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => {
                line.push(&body[range], false);
                skip = 1;
            }
            Event::Start(Tag::Heading { .. } | Tag::Strong) => line.bold += 1,
            Event::End(TagEnd::Heading(_)) => {
                line.bold -= 1;
                line.finish(&mut blocks);
            }
            Event::End(TagEnd::Strong) => line.bold -= 1,
            Event::Start(Tag::Emphasis) => line.italic += 1,
            Event::End(TagEnd::Emphasis) => line.italic -= 1,
            Event::Start(Tag::List(start)) => {
                line.finish(&mut blocks);
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                line.push(&"  ".repeat(lists.len().saturating_sub(1).min(12)), false);
                if let Some(Some(n)) = lists.last_mut() {
                    line.push(&format!("{n}. "), false);
                    *n += 1;
                } else {
                    line.push("• ", false);
                }
            }
            Event::TaskListMarker(done) => line.push(if done { "☑ " } else { "☐ " }, false),
            Event::Start(Tag::Table(align)) => {
                if align.len() > 64 {
                    return Default::default();
                }
                line.finish(&mut blocks);
                let columns = align
                    .into_iter()
                    .map(|a| VibeColumn {
                        align: match a {
                            Alignment::Right => VibeAlignment::Right,
                            Alignment::Center => VibeAlignment::Center,
                            _ => VibeAlignment::Left,
                        },
                        width: 0,
                    })
                    .collect();
                blocks.push(VibeBlock::Table {
                    columns,
                    rows: Vec::new(),
                });
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => {
                if let Some(VibeBlock::Table { rows, .. }) = blocks.last_mut() {
                    rows.push(Vec::new());
                }
            }
            Event::End(TagEnd::TableCell) => {
                cells += 1;
                if let Some(VibeBlock::Table { columns, rows }) = blocks.last_mut()
                    && let Some(row) = rows.last_mut()
                    && let Some(column) = columns.get_mut(row.len())
                {
                    let width = line.spans.iter().map(|s| s.text.width()).sum();
                    column.width = column.width.max(width);
                    row.push(std::mem::take(&mut line.spans));
                }
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => line.unfinished = false,
            Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::HtmlBlock) => {
                line.finish(&mut blocks)
            }
            Event::SoftBreak | Event::HardBreak => line.push("\n", false),
            Event::Html(text) | Event::InlineHtml(text) => line.push(&text, false),
            Event::Rule => {
                line.push("────────", false);
                line.finish(&mut blocks);
            }
            _ => {}
        }
    }
    line.finish(&mut blocks);
    if let [VibeBlock::Text { spans }] = blocks.as_slice()
        && let [span] = spans.as_slice()
        && !span.bold
        && !span.italic
        && !span.code
        && span.text == body
    {
        blocks.clear();
    }
    (blocks, links)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vibe::{VibeEvent, VibeHostOverview, VibeMessage, VibeTask};

    #[test]
    fn messages_and_selected_results_match_the_client_fixtures() {
        let fixture: VibeMessage = serde_json::from_str(include_str!(
            "../../../../androidApp/src/androidTest/assets/vibe-message.json"
        ))
        .unwrap();
        let mut state: VibeHostOverview = serde_json::from_str(include_str!(
            "../../../../androidApp/src/androidTest/assets/vibe.json"
        ))
        .unwrap();
        let mut expected = state.messages.clone();
        expected.push(fixture.clone());
        state.events.push(VibeEvent {
            seq: fixture.seq,
            kind: fixture.role.clone(),
            agent: fixture.agent.clone(),
            body: fixture.body.clone(),
            ..Default::default()
        });
        // The other tasks stay, because the state of their tools depends on them.
        state.tasks.insert(
            0,
            VibeTask {
                kind: "main".into(),
                status: "running".into(),
                result: fixture.body.clone(),
                ..Default::default()
            },
        );
        state.build_messages();
        let stream = state.messages.pop().unwrap();
        assert_eq!(state.messages, expected);
        assert!(stream.streaming);
        assert_eq!(stream.blocks, fixture.blocks);
        assert_eq!(stream.links, fixture.links);
        assert_eq!(state.tasks[0].blocks, fixture.blocks);
        assert_eq!(state.tasks[0].links, fixture.links);
        state.tasks[0].status = "done".into();
        state.build_messages();
        assert_eq!(state.messages, expected);
    }

    #[test]
    fn images_full_paths_and_line_numbers_become_links_without_loading_anything() {
        let (blocks, links) = parse(
            "![Login](./docs/login.png) [shot](/tmp/a%20b.PNG) [src](/work/src/main.rs:42)\n\
             [line](src/lib.rs#L7) [same](src/lib.rs:9) [home](~/out/report.md)\n\
             ![web](https://host/a.png) ![up](../a.png) ![svg](a.svg) [up](/work/../b.png)",
        );
        assert_eq!(
            links,
            [
                "docs/login.png",
                "/tmp/a%20b.PNG",
                "/work/src/main.rs:42",
                "src/lib.rs",
                "~/out/report.md"
            ]
        );
        let VibeBlock::Text { spans } = &blocks[0] else {
            panic!()
        };
        assert!(spans[0].text.starts_with("Login shot src"), "{spans:?}");
        for (link, preview) in [
            ("docs/login.png", Some("/work/docs/login.png")),
            ("/tmp/a.png", Some("/tmp/a.png")),
            ("/work/src/main.rs:42", Some("/work/src/main.rs:42")),
            ("~/out/report.md", Some("~/out/report.md")),
            ("src/lib.rs", None),
            ("a.svg", None),
        ] {
            assert_eq!(preview_link("/work/", link).as_deref(), preview, "{link}");
        }
        assert_eq!(
            preview_link(r"C:\work", "a b.webp").as_deref(),
            Some(r"C:\work/a b.webp")
        );
    }

    #[test]
    fn code_never_creates_a_file_action_even_when_a_real_link_has_the_same_path() {
        let source = "`[a](same.rs)` [b](./same.rs) [c](same.rs) ``copy ` [d](other.rs)``\n\n\
                      ~~~txt\n[tool](fake.rs)\n~~~\n\n    [again](inside.rs)\n\n\
                      [한글](<src/한글 日本語.rs>) [x](../secret) [bad](/tmp/x) ![img](image.exe)\n\
                      [url](https://host) [hide](.git/config) [bad](a\\b) [x](.) [bad](command:edit)\n\
                      ````rust\n```\n[unfinished](private.rs)";
        let (blocks, links) = parse(source);
        assert_eq!(links, ["same.rs", "src/한글 日本語.rs"]);
        let VibeBlock::Text { spans } = &blocks[0] else {
            panic!()
        };
        assert!(spans[0].code);
        assert_eq!(spans[0].text, "[a](same.rs)");
        assert_eq!(spans[1].text, " b c ");
        assert!(matches!(blocks.last(), Some(VibeBlock::Code { text, .. })
            if text == "```\n[unfinished](private.rs)"));
        assert_eq!(
            parse(
                &(0..20)
                    .map(|i| format!("[{i}]({i}.rs) "))
                    .collect::<String>()
            )
            .1
            .len(),
            16
        );
    }

    #[test]
    fn streamed_prefixes_leave_unfinished_markup_readable_and_tools_literal() {
        let mut state = VibeHostOverview::default();
        state.events.push(VibeEvent {
            kind: "tool".into(),
            body: "[tool](out)".into(),
            ..Default::default()
        });
        state.tasks.push(VibeTask {
            kind: "main".into(),
            status: "running".into(),
            ..Default::default()
        });
        for partial in [
            "**진행",
            "1. `[hidden](private.rs)",
            "[open](partial",
            "項目 | 結果\n:---|---:\n`[x](code)` | **미완성",
            "```rs\n[hidden](file)",
        ] {
            state.tasks[0].result = partial.into();
            state.build_messages();
            assert_eq!(state.messages.len(), 2);
            assert!(state.messages[0].links.is_empty() && state.messages[0].blocks.is_empty());
            assert_eq!(state.messages[1].body, partial);
            assert!(state.messages[1].links.is_empty(), "{partial}");
        }
        let (blocks, links) = parse("3. **첫째**\n4. _次_ [ok](a.rs)\n   - nested");
        assert_eq!(links, ["a.rs"]);
        assert!(
            matches!(&blocks[1], VibeBlock::Text { spans } if spans[0].text == "4. " && spans[1].italic)
        );
        assert!(matches!(&blocks[2], VibeBlock::Text { spans } if spans[0].text == "  • nested"));
        let long = "|col|n|\n|---|---|\n".to_owned() + &"|a|1|\n".repeat(3000);
        assert_eq!(parse(&long), Default::default());
        let wide = format!("{}|\n{}|", "|a".repeat(65), "|---".repeat(65));
        assert_eq!(parse(&wide), Default::default());
    }
}
