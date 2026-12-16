//! A target branch is a forge branch name, not a local comparison ref.
use crate::{
    git::Snapshot,
    ui::branch_picker::{BranchMode, BranchPicker},
};
use crossterm::event::{KeyEvent, MouseEvent};
use ratatui::{layout::Rect, Frame};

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
    picker: BranchPicker,
    branches: Vec<String>,
}

impl Picker {
    pub fn new(mut branches: Vec<String>) -> Self {
        branches.sort_unstable();
        branches.dedup();
        Self {
            picker: BranchPicker::new(BranchMode::Target),
            branches,
        }
    }

    pub fn paste(&mut self, value: &str) {
        self.picker.paste(value);
    }

    pub fn key(&mut self, key: KeyEvent) -> Option<String> {
        self.picker.key(key, &self.branches)
    }

    pub fn mouse(&mut self, mouse: MouseEvent) -> Option<String> {
        self.picker.mouse(mouse, &self.branches)
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, current: &str) {
        self.picker.render(frame, area, &self.branches, current);
    }
}
