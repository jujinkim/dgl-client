//! Conversation and job results share the core's block and file-action model.
use super::*;

fn styled(spans: &[VibeSpan], p: theme::Palette) -> StyledText {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for span in spans {
        let start = text.len();
        text.push_str(&span.text);
        if span.bold || span.italic || span.code {
            highlights.push((
                start..text.len(),
                HighlightStyle {
                    font_weight: span.bold.then_some(FontWeight::SEMIBOLD),
                    font_style: span.italic.then_some(FontStyle::Italic),
                    color: span.code.then_some(rgb(p.accent).into()),
                    background_color: span.code.then_some(rgb(p.input).into()),
                    ..Default::default()
                },
            ));
        }
    }
    StyledText::new(text).with_highlights(highlights)
}

fn table(
    p: theme::Palette,
    id: String,
    columns: &[VibeColumn],
    rows: &[Vec<Vec<VibeSpan>>],
) -> Stateful<Div> {
    let widths: Vec<_> = columns
        .iter()
        .map(|col| 20. + 8. * col.width.clamp(8, 40) as f32)
        .collect();
    let mut grid = column()
        .flex_shrink_0()
        .w(px(widths.iter().sum()))
        .text_size(px(13.));
    for (i, cells) in rows.iter().enumerate() {
        let mut line = div()
            .flex()
            .w_full()
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(p.line))
            .when(i == 0, |d| {
                d.bg(rgb(p.input)).font_weight(FontWeight::SEMIBOLD)
            });
        for (j, ((column, width), spans)) in columns.iter().zip(&widths).zip(cells).enumerate() {
            let cell = div()
                .w(px(*width))
                .flex_shrink_0()
                .px_2()
                .py_1()
                .border_r_1()
                .border_color(rgb(p.line))
                .debug_selector(|| format!("{id}-{i}-{j}"))
                .child(styled(spans, p));
            line = line.child(match column.align {
                VibeAlignment::Center => cell.text_center(),
                VibeAlignment::Right => cell.text_right(),
                VibeAlignment::Left => cell.text_left(),
            });
        }
        grid = grid.child(line);
    }
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(|| id)
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .overflow_x_scroll()
        .child(grid)
}

impl Desktop {
    pub(super) fn output_block(
        &self,
        id: &str,
        language: &str,
        text: &str,
        tool: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let copy = text.to_owned();
        let label = if tool {
            t("vibe.copy_tool")
        } else {
            t("vibe.copy_code")
        };
        column()
            .flex_shrink_0()
            .w_full()
            .bg(rgb(p.input))
            .border_1()
            .border_color(rgb(p.line))
            .rounded_sm()
            .child(
                row()
                    .px_2()
                    .py_1()
                    .text_color(rgb(p.muted))
                    .text_size(px(12.))
                    .child(title(language.to_owned()))
                    .child(self.vbtn(format!("{id}-copy"), label, cx, move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    })),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id}-source")))
                    .w_full()
                    .overflow_x_scroll()
                    .px_2()
                    .pb_2()
                    .font_family(platform::TERMINAL_FONT)
                    .text_size(px(13.))
                    .whitespace_nowrap()
                    .child(text.strip_suffix('\n').unwrap_or(text).to_owned()),
            )
    }

    pub(super) fn markdown(
        &self,
        id: &str,
        source: &str,
        blocks: &[VibeBlock],
        links: &[String],
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette;
        let mut out = column().flex_shrink_0().w_full().gap_1().text_size(px(14.));
        if blocks.is_empty() {
            out = out.child(div().w_full().child(source.to_owned()));
        }
        for (i, block) in blocks.iter().enumerate() {
            out = match block {
                VibeBlock::Text { spans } => out.child(div().w_full().child(styled(spans, p))),
                VibeBlock::Table { columns, rows } => {
                    out.child(table(p, format!("{id}-table-{i}"), columns, rows))
                }
                VibeBlock::Code { language, text } => out.child(self.output_block(
                    &format!("{id}-code-{i}"),
                    language,
                    text,
                    false,
                    cx,
                )),
            };
        }
        let key = self.vibe.key();
        for (i, path) in links.iter().enumerate() {
            let name = path.clone();
            let target = key.clone();
            out = out.child(
                self.vbutton(
                    format!("{id}-link-{i}").into(),
                    path.clone().into(),
                    cx,
                    move |s, _, cx| {
                        if s.vibe.key() == target {
                            s.open_document(&name, cx);
                        }
                    },
                )
                .h_auto()
                .min_h(px(CONTROL_HEIGHT))
                .px_0()
                .w_full()
                .text_color(rgb(p.accent))
                .child(div().min_w_0().flex_1().child(path.clone())),
            );
        }
        out
    }
}
