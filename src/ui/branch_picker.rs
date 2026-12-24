use super::{dialog_area, footer, move_list, BOLD, DIM};
use crate::{
    editor::{paint_input, text, textarea},
    git::matching_branches,
    theme::NAVIGATION,
};
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    text::Line,
    widgets::{Block, Clear, List, ListState},
    Frame,
};
use tui_textarea::TextArea;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BranchMode {
    Comparison,
    Target,
}

impl BranchMode {
    fn choices<'a>(self, input: &'a TextArea<'_>, branches: &'a [String]) -> Vec<&'a str> {
        if self == Self::Comparison {
            return matching_branches(branches, &text(input));
        }
        // A target can be cleared or queried by an exact, unfetched name.
        let query = input.lines()[0].trim();
        let mut matches = matching_branches(branches, query);
        if query.is_empty() {
            matches.insert(0, "");
        } else if let Some(index) = matches.iter().position(|name| *name == query) {
            matches.swap(0, index);
        } else if !query.contains(char::is_whitespace) {
            matches.push(query);
        }
        matches
    }
}

pub(super) struct BranchPicker {
    mode: BranchMode,
    // Keep the same candidates for display, scrolling and confirmation.
    branches: Vec<String>,
    input: TextArea<'static>,
    list: ListState,
    area: Rect,
}

impl BranchPicker {
    pub(super) fn new(mode: BranchMode, mut branches: Vec<String>) -> Self {
        let mut input = textarea("");
        if mode == BranchMode::Target {
            branches.sort_unstable();
            branches.dedup();
            input.set_placeholder_text("Search or type a branch name");
        }
        Self {
            mode,
            branches,
            input,
            list: ListState::default().with_selected(Some(0)),
            area: Rect::default(),
        }
    }

    fn reset(&mut self) {
        self.list = ListState::default().with_selected(Some(0));
    }

    pub(super) fn paste(&mut self, value: &str) {
        self.input.insert_str(match self.mode {
            BranchMode::Comparison => value.replace(['\r', '\n'], ""),
            BranchMode::Target => value.replace(char::is_control, ""),
        });
        self.reset();
    }

    fn confirm(&self, index: usize) -> Option<String> {
        self.mode
            .choices(&self.input, &self.branches)
            .get(index)
            .map(|s| s.to_string())
    }

    pub(super) fn key(&mut self, key: KeyEvent) -> Option<String> {
        match key.code {
            KeyCode::Enter => return self.confirm(self.list.selected()?),
            KeyCode::Down | KeyCode::Up => {
                let len = self.mode.choices(&self.input, &self.branches).len();
                move_list(
                    &mut self.list,
                    len,
                    if key.code == KeyCode::Down { 1 } else { -1 },
                );
            }
            _ if self.mode == BranchMode::Comparison => {
                self.input.input(key);
                self.reset();
            }
            KeyCode::Char(_)
            | KeyCode::Backspace
            | KeyCode::Delete
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Home
            | KeyCode::End
                if self.input.input(key) =>
            {
                self.reset();
            }
            _ => (),
        }
        None
    }

    pub(super) fn mouse(&mut self, mouse: MouseEvent) -> Option<String> {
        match mouse.kind {
            MouseEventKind::ScrollDown => self.key(KeyCode::Down.into()),
            MouseEventKind::ScrollUp => self.key(KeyCode::Up.into()),
            MouseEventKind::Down(MouseButton::Left)
                if self.area.contains((mouse.column, mouse.row).into()) =>
            {
                let index = self.list.offset() + usize::from(mouse.row - self.area.y);
                self.confirm(index)
            }
            _ => None,
        }
    }

    pub(super) fn hide(&mut self) {
        self.area = Rect::default();
    }

    pub(super) fn render(&mut self, frame: &mut Frame, area: Rect, current: &str) {
        let (bounds, block, label) = match self.mode {
            BranchMode::Comparison => (
                dialog_area(area, 80, 20),
                Block::bordered().title("Compare with · local / fetched refs"),
                "Branch name",
            ),
            BranchMode::Target => (
                dialog_area(area, 66, 18),
                Block::bordered().title("Target branch").border_style(BOLD),
                "Filter",
            ),
        };
        let inner = block.inner(bounds);
        frame.render_widget(Clear, bounds);
        frame.render_widget(block, bounds);
        let [input, list, hint] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        paint_input(frame, input, &mut self.input, label, true);
        self.area = list;
        let branches = &self.branches;
        let choices = self.mode.choices(&self.input, branches);
        let count = choices.len();
        move_list(&mut self.list, count, 0);
        let options = choices.into_iter().map(|name| {
            let check = if name == current { "✓" } else { " " };
            if self.mode == BranchMode::Target {
                if name.is_empty() {
                    return format!("{check} All branches");
                }
                if branches
                    .binary_search_by(|branch| branch.as_str().cmp(name))
                    .is_err()
                {
                    return format!("  Use exact name: {name}");
                }
            }
            format!("{check} {name}")
        });
        let items = List::new(options).highlight_style(NAVIGATION);
        frame.render_stateful_widget(items, list, &mut self.list);
        match self.mode {
            BranchMode::Comparison if count == 0 => footer(frame, hint, "No matches · Esc cancel"),
            BranchMode::Comparison => footer(
                frame,
                hint,
                &format!(
                    "{count}/{} branches · ↑↓ choose · Enter select",
                    branches.len()
                ),
            ),
            BranchMode::Target => frame.render_widget(
                Line::styled("↑↓ choose  Enter apply  Esc cancel", DIM),
                hint,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_and_pasting_return_to_the_first_match() {
        let branches = ["topic/a".into(), "topic/b".into(), "topic/c".into()];
        for mode in [BranchMode::Comparison, BranchMode::Target] {
            let mut picker = BranchPicker::new(mode, branches.to_vec());
            picker.key(KeyCode::Down.into());
            picker.key(KeyCode::Down.into());
            picker.key(KeyCode::Char('t').into());
            assert_eq!(
                picker.key(KeyCode::Enter.into()).as_deref(),
                Some("topic/a")
            );
            picker.key(KeyCode::Down.into());
            picker.paste("op\r\nic");
            assert_eq!(
                picker.key(KeyCode::Enter.into()).as_deref(),
                Some("topic/a")
            );
        }
    }

    #[test]
    fn only_targets_promote_exact_names_and_offer_unfetched_names_after_matches() {
        let branches = ["local/release".into(), "release".into()];
        let mut comparison = BranchPicker::new(BranchMode::Comparison, branches.to_vec());
        let mut target = BranchPicker::new(BranchMode::Target, branches.to_vec());
        comparison.paste("release");
        target.paste("release");
        assert_eq!(
            comparison.key(KeyCode::Enter.into()).as_deref(),
            Some("local/release")
        );
        assert_eq!(
            target.key(KeyCode::Enter.into()).as_deref(),
            Some("release")
        );
        let mut target = BranchPicker::new(BranchMode::Target, branches.to_vec());
        target.paste("loc");
        assert_eq!(
            target.key(KeyCode::Enter.into()).as_deref(),
            Some("local/release")
        );
        target.key(KeyCode::Down.into());
        assert_eq!(target.key(KeyCode::Enter.into()).as_deref(), Some("loc"));
        target.paste(" unknown");
        assert_eq!(target.key(KeyCode::Enter.into()), None);
    }
}
