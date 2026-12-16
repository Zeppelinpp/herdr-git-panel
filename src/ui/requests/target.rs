//! A target branch is a forge branch name, not a local comparison ref.
use crate::{
    git::{matching_branches, Snapshot},
    theme::NAVIGATION,
    ui::{dialog_area, move_list, paint_input, textarea, BOLD, DIM},
};
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    text::Line,
    widgets::{Block, Clear, List, ListState},
    Frame,
};
use tui_textarea::TextArea;

pub(super) fn suggestions(snapshot: &Snapshot, remote: &str) -> Vec<String> {
    let mut branches = Vec::new();
    for name in &snapshot.branches {
        let owner = snapshot
            .remotes
            .iter()
            .filter(|r| {
                name.strip_prefix(r.as_str())
                    .is_some_and(|suffix| suffix.starts_with('/'))
            })
            .max_by_key(|r| r.len());
        match owner {
            Some(r) if r == remote => branches.push(name[r.len() + 1..].to_owned()),
            Some(_) => (),
            None => branches.push(name.clone()),
        }
    }
    branches
}

pub(super) struct Picker {
    input: TextArea<'static>,
    list: ListState,
    area: Rect,
    branches: Vec<String>,
}

impl Picker {
    pub fn new(mut branches: Vec<String>) -> Self {
        branches.sort_unstable();
        branches.dedup();
        let mut input = textarea("");
        input.set_placeholder_text("Search or type a branch name");
        Self {
            input,
            list: ListState::default().with_selected(Some(0)),
            area: Rect::default(),
            branches,
        }
    }

    // Empty input always offers a one-key reset. A branch not yet fetched
    // can still be queried by its exact name.
    fn choices(&self) -> Vec<&str> {
        let query = self.input.lines()[0].trim();
        let mut matches = matching_branches(&self.branches, query);
        if query.is_empty() {
            matches.insert(0, "");
        } else if let Some(index) = matches.iter().position(|name| *name == query) {
            matches.swap(0, index);
        } else if !query.contains(char::is_whitespace) {
            matches.push(query);
        }
        matches
    }

    pub fn paste(&mut self, value: &str) {
        self.input.insert_str(value.replace(char::is_control, ""));
        self.list.select(Some(0));
    }

    pub fn key(&mut self, key: KeyEvent) -> Option<String> {
        match key.code {
            KeyCode::Enter => {
                return self
                    .choices()
                    .get(self.list.selected()?)
                    .map(|s| s.to_string())
            }
            KeyCode::Down | KeyCode::Up => {
                let len = self.choices().len();
                move_list(
                    &mut self.list,
                    len,
                    if key.code == KeyCode::Down { 1 } else { -1 },
                );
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
                self.list.select(Some(0));
            }
            _ => (),
        }
        None
    }

    pub fn mouse(&mut self, mouse: MouseEvent) -> Option<String> {
        match mouse.kind {
            MouseEventKind::ScrollDown => self.key(KeyCode::Down.into()),
            MouseEventKind::ScrollUp => self.key(KeyCode::Up.into()),
            MouseEventKind::Down(MouseButton::Left)
                if self.area.contains((mouse.column, mouse.row).into()) =>
            {
                let index = self.list.offset() + usize::from(mouse.row - self.area.y);
                self.choices().get(index).map(|s| s.to_string())
            }
            _ => None,
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, current: &str) {
        let bounds = dialog_area(area, 66, 18);
        let block = Block::bordered().title("Target branch").border_style(BOLD);
        let inner = block.inner(bounds);
        frame.render_widget(Clear, bounds);
        frame.render_widget(block, bounds);
        let [input, list, footer] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        paint_input(frame, input, &mut self.input, "Filter", true);
        self.area = list;
        let options = self.choices().into_iter().map(|name| {
            let check = if name == current { "✓" } else { " " };
            if name.is_empty() {
                format!("{check} All branches")
            } else if self
                .branches
                .binary_search_by(|branch| branch.as_str().cmp(name))
                .is_err()
            {
                format!("  Use exact name: {name}")
            } else {
                format!("{check} {name}")
            }
        });
        let items = List::new(options).highlight_style(NAVIGATION);
        frame.render_stateful_widget(items, list, &mut self.list);
        frame.render_widget(
            Line::styled("↑↓ choose  Enter apply  Esc cancel", DIM),
            footer,
        );
    }
}
