//! Shared text editing and cursor rendering for panel fields.
use crate::theme::INPUT_CURSOR;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    widgets::{Block, Widget},
    Frame,
};
use tui_textarea::{CursorMove, TextArea};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const NORMAL: Style = Style::new();
const FOCUSED: Style = Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD);
const PLACEHOLDER: Style = Style::new().fg(Color::Gray).add_modifier(Modifier::DIM);
const SELECTION: Style = Style::new().add_modifier(Modifier::REVERSED);

pub(crate) fn textarea(value: &str) -> TextArea<'static> {
    let mut area = TextArea::from(value.lines().map(str::to_string).collect::<Vec<_>>());
    area.set_style(NORMAL);
    area.set_cursor_line_style(NORMAL);
    area.set_selection_style(SELECTION);
    area.set_placeholder_style(PLACEHOLDER);
    area.move_cursor(CursorMove::Bottom);
    area.move_cursor(CursorMove::End);
    area
}

pub(crate) fn text(area: &TextArea<'_>) -> String {
    area.lines().join("\n")
}

pub(crate) fn paint_input(
    frame: &mut Frame,
    area: Rect,
    input: &mut TextArea<'_>,
    title: &str,
    active: bool,
) {
    let block = Block::bordered().title(title).border_style(if active {
        FOCUSED
    } else {
        NORMAL.fg(Color::DarkGray)
    });
    let inner = block.inner(area);
    frame.render_widget(block, area);
    render_input(frame, inner, input, active);
}

pub(crate) fn render_input(frame: &mut Frame, inner: Rect, input: &mut TextArea<'_>, active: bool) {
    if inner.is_empty() {
        return;
    }
    input.remove_block();
    input.set_cursor_style(if active { INPUT_CURSOR } else { NORMAL });

    // tui-textarea 0.7 scrolls by character count, while ratatui scrolls by
    // terminal columns. Render a wide viewport first so the editor retains its
    // cursor, selection and vertical scrolling, then crop by display width.
    let (row, col) = input.cursor();
    let line = &input.lines()[row];
    let mut prefix = String::new();
    let mut columns = 0;
    for ch in line.chars().take(col) {
        if ch == '\t' {
            let tab = usize::from(input.tab_length());
            let spaces = if tab == 0 { 0 } else { tab - columns % tab };
            prefix.extend(std::iter::repeat_n(' ', spaces));
            columns += spaces;
        } else {
            prefix.push(ch);
            columns += ch.width().unwrap_or(0);
        }
    }
    let cursor_col = prefix.width();
    let cursor_width = line
        .chars()
        .nth(col)
        .and_then(UnicodeWidthChar::width)
        .unwrap_or(1)
        .max(1);
    let left = (cursor_col + cursor_width).saturating_sub(usize::from(inner.width));
    let width = (left + usize::from(inner.width)).max(col + 1);
    let viewport = Rect::new(0, 0, u16::try_from(width).unwrap_or(u16::MAX), inner.height);
    let mut buffer = Buffer::empty(viewport);
    (&*input).render(viewport, &mut buffer);
    for y in 0..inner.height {
        for x in 0..inner.width {
            let source_x = left + usize::from(x);
            let target = &mut frame.buffer_mut()[(inner.x + x, inner.y + y)];
            if source_x < usize::from(viewport.width) {
                let cell = &buffer[(source_x as u16, y)];
                // A wide character at the right edge must not cover the border.
                if cell.symbol().width() <= usize::from(inner.width - x) {
                    *target = cell.clone();
                    continue;
                }
            }
            target.reset();
        }
    }
}
