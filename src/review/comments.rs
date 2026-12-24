use super::{ACCENT, MUTED, WARNING};
use crate::{
    editor::{render_input, text, textarea},
    host::{has_input_controls, DELIVERY_LIMIT},
    theme::shortcut_hint,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, Clear},
    Frame,
};
use tui_textarea::TextArea;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(crate) struct Comments {
    reference: String,
    input: TextArea<'static>,
    notice: Option<&'static str>,
}

pub(crate) enum CommentAction {
    Edit,
    Back,
    ChooseAgent(String),
}

impl Comments {
    pub(crate) fn new(reference: String) -> Self {
        let mut input = textarea("");
        input.set_placeholder_text("Write a question or comment");
        Self {
            reference,
            input,
            notice: None,
        }
    }

    pub(crate) fn height(&self, available: u16) -> u16 {
        let ideal = self.input.lines().len().saturating_add(2).clamp(5, 9) as u16;
        ideal.min((available / 2).max(3)).min(available)
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> CommentAction {
        match (key.code, key.modifiers) {
            (KeyCode::Esc, KeyModifiers::NONE) => return CommentAction::Back,
            (KeyCode::Enter, KeyModifiers::NONE) if key.kind == KeyEventKind::Press => {
                let comment = text(&self.input);
                self.notice = if comment.trim().is_empty() {
                    Some("Write a comment first")
                } else if self.reference.len() + 2 + comment.len() > DELIVERY_LIMIT {
                    Some("Shorten the comment (128 KiB limit)")
                } else {
                    return CommentAction::ChooseAgent(format!("{}\n\n{comment}", self.reference));
                };
            }
            (KeyCode::Enter, KeyModifiers::SHIFT | KeyModifiers::ALT) => {
                self.input.insert_newline();
                self.notice = None;
            }
            (KeyCode::Enter, _) => (),
            (KeyCode::Char(ch), _) if ch.is_control() => (),
            _ => {
                if self.input.input(key) {
                    self.notice = None;
                }
            }
        }
        CommentAction::Edit
    }

    pub(crate) fn paste(&mut self, value: &str) {
        if value.len() > DELIVERY_LIMIT {
            self.notice = Some("Paste less than 128 KiB at a time");
            return;
        }
        let value = value.replace("\r\n", "\n").replace('\r', "\n");
        if has_input_controls(&value) {
            self.notice = Some("Paste text without control characters");
        } else if self.input.insert_str(value) {
            self.notice = None;
        }
    }

    pub(crate) fn render(&mut self, frame: &mut Frame, area: Rect) {
        let width = area.width.saturating_sub(2);
        let mut title = Line::styled("Comments", ACCENT);
        let tail_width = usize::from(width).saturating_sub(title.width() + 2);
        if tail_width > 1 {
            title.push_span(Span::styled("  ", MUTED));
            title.push_span(Span::styled(
                reference_tail(&self.reference, tail_width),
                MUTED,
            ));
        }
        let footer = if let Some(notice) = self.notice {
            Line::styled(notice, WARNING)
        } else {
            let shortcuts: &[&str] = if width >= 46 {
                &["Enter choose agent", "Shift+Enter newline", "Esc back"]
            } else if width >= 25 {
                &["Enter next", "Shift+Enter ↵", "Esc"]
            } else {
                &["↵ next", "⇧↵ newline", "Esc"]
            };
            Line::styled(shortcut_hint(shortcuts, width), MUTED)
        };
        let block = Block::bordered()
            .title(title)
            .title_bottom(footer)
            .border_style(ACCENT);
        let inner = block.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        render_input(frame, inner, &mut self.input, true);
    }
}

// Keep the line range and filename visible when a repo lives deep in a path.
fn reference_tail(reference: &str, width: usize) -> String {
    if reference.width() <= width {
        return reference.to_owned();
    }
    let mut cells = 1;
    let mut start = reference.len();
    for (offset, grapheme) in reference.grapheme_indices(true).rev() {
        cells += grapheme.width();
        if cells > width {
            break;
        }
        start = offset;
    }
    format!("…{}", &reference[start..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::INPUT_CURSOR;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn builds_a_draft_with_the_reference_and_the_comment_as_typed() {
        let mut draft = Comments::new("/repo/src/lib.rs:L2-L3".into());
        let enter = KeyCode::Enter.into();
        assert!(matches!(draft.key(enter), CommentAction::Edit));
        assert_eq!(draft.notice, Some("Write a comment first"));
        draft.paste("问题：为什么要重试？");
        draft.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        draft.paste("  保留缩进\r\n再检查一次");
        draft.paste("\x1b[201~");
        let CommentAction::ChooseAgent(payload) = draft.key(enter) else {
            panic!("expected a message after Enter");
        };
        assert_eq!(
            payload,
            "/repo/src/lib.rs:L2-L3\n\n问题：为什么要重试？\n  保留缩进\n再检查一次"
        );
    }

    #[test]
    fn cursor_follows_long_wide_lines_and_multiple_rows_in_a_narrow_view() {
        let mut draft = Comments::new("/repo/with/a/long/path/文件.rs:L2-L3".into());
        draft.paste(&format!(
            "First line\nSecond line\n{}tail",
            "中文".repeat(24)
        ));
        let mut terminal = Terminal::new(TestBackend::new(30, 4)).unwrap();
        let mut draw = |draft: &mut Comments| {
            terminal.draw(|f| draft.render(f, f.area())).unwrap();
            let buffer = terminal.backend().buffer();
            let screen = buffer
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            let cursor = buffer
                .content
                .iter()
                .position(|c| {
                    Some(c.bg) == INPUT_CURSOR.bg
                        && c.modifier.contains(ratatui::style::Modifier::REVERSED)
                })
                .expect("the input cursor must be visible");
            (screen, (cursor % 30, cursor / 30))
        };
        let (bottom, cursor) = draw(&mut draft);
        assert!(bottom.contains(".rs:L2-L3"), "{bottom}");
        assert!(bottom.contains("tail"));
        assert_eq!(cursor, (28, 2));
        for _ in 0..2 {
            draft.key(KeyCode::Up.into());
        }
        draft.key(KeyCode::Home.into());
        let (top, cursor) = draw(&mut draft);
        assert!(top.contains("First line"));
        assert_eq!(cursor, (1, 1));
    }
}
