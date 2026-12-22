use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
};

const CODE: Style = Style::new().fg(Color::Cyan);
const DECORATION: Style = Style::new().fg(Color::DarkGray);

/// Render CommonMark directly as terminal text. HTML is ignored, and links and
/// images display their labels without opening URLs or loading remote content.
pub(super) fn preview(source: &str) -> Text<'static> {
    let mut render = Renderer::default();
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
    for event in Parser::new_ext(source, options) {
        render.event(event);
    }
    render.flush();
    render.text
}

#[derive(Default)]
struct Renderer {
    text: Text<'static>,
    line: Line<'static>,
    styles: Vec<Style>,
    lists: Vec<Option<u64>>,
    marker: Option<String>,
    quotes: usize,
    code: bool,
    gap: bool,
}

impl Renderer {
    fn flush(&mut self) {
        if !self.line.spans.is_empty() {
            self.text.push_line(std::mem::take(&mut self.line));
        }
    }

    fn block_end(&mut self) {
        self.flush();
        self.gap = true;
    }

    fn prefix(&mut self) {
        if !self.line.spans.is_empty() {
            return;
        }
        if std::mem::take(&mut self.gap) && !self.text.lines.is_empty() {
            self.text.push_line(Line::default());
        }
        if self.quotes > 0 {
            self.line
                .push_span(Span::styled("│ ".repeat(self.quotes), DECORATION));
        }
        if let Some(marker) = self.marker.take() {
            self.line.push_span(Span::styled(
                format!(
                    "{}{marker}",
                    "  ".repeat(self.lists.len().saturating_sub(1))
                ),
                DECORATION,
            ));
        } else if !self.lists.is_empty() {
            self.line
                .push_span(Span::raw("  ".repeat(self.lists.len())));
        }
        if self.code {
            self.line.push_span(Span::styled("│ ", DECORATION));
        }
    }

    fn span(&mut self, value: &str, extra: Style) {
        self.prefix();
        let style = self
            .styles
            .iter()
            .copied()
            .fold(Style::default(), Style::patch);
        // Character references can introduce controls after the forge response
        // has been cleaned. Never send those bytes to the terminal.
        let value = value.replace('\t', "    ").replace(char::is_control, " ");
        self.line.push_span(Span::styled(value, style.patch(extra)));
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(Tag::Heading { .. }) => {
                self.flush();
                self.styles
                    .push(Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD));
            }
            Event::Start(Tag::BlockQuote(_)) => {
                self.flush();
                self.quotes += 1;
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                self.flush();
                self.code = true;
                if let CodeBlockKind::Fenced(language) = kind {
                    if !language.is_empty() {
                        self.span(&language, DECORATION);
                        self.flush();
                    }
                }
            }
            Event::Start(Tag::List(next)) => {
                self.flush();
                self.lists.push(next);
            }
            Event::Start(Tag::Item) => {
                self.flush();
                self.marker = Some(match self.lists.last_mut().and_then(Option::as_mut) {
                    Some(next) => {
                        let marker = format!("{next}. ");
                        *next = next.saturating_add(1);
                        marker
                    }
                    None => "• ".into(),
                });
            }
            Event::Start(Tag::Strong | Tag::TableHead) => {
                self.styles.push(Style::new().add_modifier(Modifier::BOLD));
            }
            Event::Start(Tag::Emphasis) => {
                self.styles
                    .push(Style::new().add_modifier(Modifier::ITALIC));
            }
            Event::Start(Tag::Strikethrough) => {
                self.styles
                    .push(Style::new().add_modifier(Modifier::CROSSED_OUT));
            }
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => {
                self.styles.push(
                    Style::new()
                        .fg(Color::Blue)
                        .add_modifier(Modifier::UNDERLINED),
                );
            }
            Event::Start(Tag::TableCell) => self.span("│ ", DECORATION),
            Event::End(TagEnd::Heading(_)) => {
                self.styles.pop();
                self.block_end();
            }
            Event::End(
                TagEnd::Strong
                | TagEnd::Emphasis
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image,
            ) => {
                self.styles.pop();
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                self.quotes -= 1;
                self.block_end();
            }
            Event::End(TagEnd::CodeBlock) => {
                self.code = false;
                self.block_end();
            }
            Event::End(TagEnd::List(_)) => {
                self.lists.pop();
                if self.lists.is_empty() {
                    self.block_end();
                }
            }
            Event::End(TagEnd::Item) => {
                self.marker = None;
                self.flush();
            }
            Event::End(TagEnd::TableHead) => {
                self.styles.pop();
                self.flush();
            }
            Event::End(TagEnd::TableCell) => self.span(" ", Style::default()),
            Event::End(TagEnd::TableRow) => self.flush(),
            Event::End(TagEnd::Paragraph | TagEnd::Table) => self.block_end(),
            Event::Text(value) if self.code => {
                for line in value.split_inclusive('\n') {
                    if let Some(line) = line.strip_suffix('\n') {
                        self.span(line, CODE);
                        self.flush();
                    } else {
                        self.span(line, CODE);
                    }
                }
            }
            Event::Text(value) => self.span(&value, Style::default()),
            Event::Code(value) => self.span(&value, CODE),
            Event::TaskListMarker(done) => self.span(if done { "[x] " } else { "[ ] " }, CODE),
            Event::SoftBreak => self.span(" ", Style::default()),
            Event::HardBreak => self.flush(),
            Event::Rule => {
                self.flush();
                self.span("────────", DECORATION);
                self.block_end();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_markup_as_styled_terminal_text_without_html_or_control_bytes() {
        let text = preview(concat!(
            "## Summary\n\n**bold** and [docs](https://example.com)\n\n",
            "- [x] Ready\n  - Child\n\n> Quote\n\n```sh\n  cargo test\n\n  exit\n```\n\n",
            "<!-- private template note -->\n\n&#27;[31m\n\n",
            "| Name | State |\n| --- | --- |\n| API | Done |\n",
        ));
        let plain = text.to_string();
        assert!(plain.contains("Summary\n\nbold and docs"));
        assert!(plain.contains("• [x] Ready\n  • Child"));
        assert!(plain.contains("│ Quote"));
        assert!(plain.contains("│   cargo test\n│ \n│   exit"));
        assert!(plain.contains("│ API │ Done"));
        for hidden in ["https://", "private template", "\x1b"] {
            assert!(!plain.contains(hidden));
        }
        assert!(text.lines[0].spans[0]
            .style
            .add_modifier
            .contains(Modifier::BOLD));
        assert!(text.lines.iter().flat_map(|line| &line.spans).any(|span| {
            span.content == "docs" && span.style.add_modifier.contains(Modifier::UNDERLINED)
        }));
    }
}
