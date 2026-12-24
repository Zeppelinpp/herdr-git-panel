//! The local dialog and the Herdr popup share the same file navigation and
//! coalesced preview worker. The inline preview retains its own reading state.
use super::{tree::FileTree, Preview, Viewer};
use crate::{
    git::Repo,
    host::{DiffMode, DiffPopup},
};
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    widgets::Block,
    Frame,
};
use std::{
    sync::mpsc::SyncSender,
    time::{Duration, Instant},
};

pub(crate) struct Browser {
    tree: FileTree,
    focus_files: bool,
    list_area: Rect,
    diff_area: Rect,
    preview: Preview,
}

impl Browser {
    pub(crate) fn new(data: DiffPopup, mode: DiffMode, wake: Option<SyncSender<()>>) -> Self {
        let mut preview = Preview::new(Repo { path: data.repo }, mode);
        let selected = data.selected.min(data.files.len().saturating_sub(1));
        let tree = FileTree::new(data.files, selected);
        let request = tree.request();
        if let Some(initial) = data.initial {
            preview.desired = request;
            preview.settled = Some(preview.revision);
            preview.wake = wake.clone();
            preview.viewer = Some(Viewer::new(initial, mode, wake));
        } else {
            preview.select(request, wake);
            preview.deadline = Some(Instant::now());
            preview.start_latest(Instant::now());
        }
        Self {
            focus_files: data.focus_files && !tree.is_empty(),
            tree,
            list_area: Rect::default(),
            diff_area: Rect::default(),
            preview,
        }
    }

    pub(crate) fn poll(&mut self) -> bool {
        self.preview.poll()
    }

    pub(crate) fn wait(&self) -> Option<Duration> {
        self.preview.wait(Instant::now())
    }

    pub(crate) fn take_agent_focus(&mut self) -> bool {
        self.preview
            .viewer
            .as_mut()
            .is_some_and(Viewer::take_agent_focus)
    }

    pub(crate) fn hide_review(&mut self) {
        self.preview.hide_review();
    }

    fn update_tree<T>(&mut self, edit: impl FnOnce(&mut FileTree) -> T) -> T {
        let before = self.tree.active();
        let handled = edit(&mut self.tree);
        if self.tree.active() != before {
            self.preview
                .select(self.tree.request(), self.preview.wake.clone());
        }
        handled
    }

    pub(crate) fn paste(&mut self, value: &str) {
        if self.preview.captures_input() {
            self.preview.paste(value);
        } else if self.focus_files {
            self.update_tree(|tree| tree.paste(value));
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        if self.preview.captures_input() || self.tree.is_empty() {
            return self
                .preview
                .viewer
                .as_mut()
                .is_some_and(|viewer| viewer.key(key));
        }
        let navigation = crate::keys::navigation_key(key);
        if navigation == Some(KeyCode::Char('/')) && !self.preview.review_active() {
            self.focus_files = true;
        }
        if self.focus_files && self.update_tree(|tree| tree.key(key)) {
            return false;
        }
        if matches!(navigation, Some(KeyCode::Tab | KeyCode::BackTab)) {
            self.focus_files = !self.focus_files;
            return false;
        }
        if !self.focus_files {
            return self.preview.key(key);
        }
        match navigation {
            Some(KeyCode::Esc | KeyCode::Char('q')) => return true,
            Some(KeyCode::Enter | KeyCode::Right) => self.focus_files = false,
            Some(KeyCode::Char('v' | 'c' | 'p')) if self.preview.available() => {
                self.focus_files = false;
                return self.preview.key(key);
            }
            Some(KeyCode::Char('r' | 's')) => return self.preview.key(key),
            _ => (),
        }
        false
    }

    pub(crate) fn mouse(&mut self, mouse: MouseEvent) {
        let point = (mouse.column, mouse.row).into();
        if self.preview.captures_input() {
            self.preview.mouse(mouse);
        } else if self.list_area.contains(point) {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                self.focus_files = true;
            }
            self.update_tree(|tree| tree.mouse(mouse));
        } else if self.diff_area.contains(point) {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                self.focus_files = false;
                self.tree.end_search();
            }
            self.preview.mouse(mouse);
        }
    }

    pub(crate) fn render(&mut self, frame: &mut Frame, area: Rect) {
        let focused = |active| Style::new().fg(if active { Color::Blue } else { Color::Gray });
        let modal = self.preview.captures_input() || self.tree.is_empty();
        let width = if modal {
            0
        } else if area.width < 54 {
            // At small widths Tab swaps full-width views rather than hiding code.
            if self.focus_files {
                area.width
            } else {
                0
            }
        } else {
            (area.width / 3).clamp(24, 52)
        };
        let [files, diff] =
            Layout::horizontal([Constraint::Length(width), Constraint::Min(0)]).areas(area);
        let block = Block::bordered()
            .title(self.tree.title())
            .title_bottom(self.tree.hint(files.width))
            .border_style(focused(self.focus_files));
        let inner = block.inner(files);
        if !files.is_empty() {
            frame.render_widget(block, files);
            self.tree.render(frame, inner);
        }
        self.list_area = inner;
        self.diff_area = diff;
        if diff.is_empty() {
            return;
        }
        let body = if modal {
            diff
        } else {
            let block = Block::bordered()
                .title("Diff · Tab files · Esc close")
                .border_style(focused(!self.focus_files));
            let body = block.inner(diff);
            frame.render_widget(block, diff);
            body
        };
        self.preview
            .render_content(frame, body, !self.focus_files, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        forge::diff::{gitlab_fixture_reference, File},
        preview::ReviewFile,
    };
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn serialized_mr_review_navigates_patches_without_reading_local_files() {
        let (wake, events) = std::sync::mpsc::sync_channel(1);
        let files = [
            ("src/lib.rs", "@@ -5,2 +5,2 @@\n-old\n+remote\n same\n"),
            (
                "picture.png",
                "Forge: No text patch supplied (binary or omitted)\n",
            ),
        ]
        .into_iter()
        .map(|(path, patch)| {
            ReviewFile::remote(
                "!45".into(),
                File {
                    path: path.into(),
                    patch: patch.into(),
                    counts: None,
                    reference: gitlab_fixture_reference(path),
                },
            )
        })
        .collect();
        let popup = DiffPopup {
            initial: None,
            repo: "/no-local-checkout".into(),
            files,
            selected: 0,
            focus_files: true,
        };
        let data = serde_json::to_vec(&popup).unwrap();
        let mut browser = Browser::new(
            serde_json::from_slice(&data).unwrap(),
            DiffMode::SideBySide,
            Some(wake),
        );
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        let mut draw = |browser: &mut Browser| -> String {
            terminal.draw(|f| browser.render(f, f.area())).unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect()
        };
        let wait_for_patch =
            |browser: &mut Browser, draw: &mut dyn FnMut(&mut Browser) -> String, text: &str| {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    browser.poll();
                    let screen = draw(browser);
                    if screen.contains(text) {
                        return screen;
                    }
                    events
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .unwrap();
                }
            };
        let first = wait_for_patch(&mut browser, &mut draw, "+ remote");
        assert!(first.contains("!45 · src/lib.rs"));
        assert!(first.contains("4 unchanged lines outside patch"));
        assert!(!first.contains("Enter to load"));
        assert!(first.contains("v select") && first.contains("p agent"));

        // Start selecting straight from the file list, then move onto a source
        // row. The popup routes input to the same comment field as local diffs.
        browser.key(KeyCode::Char('v').into());
        browser.key(KeyCode::Down.into());
        assert!(draw(&mut browser).contains("c comment"));
        browser.key(KeyCode::Char('c').into());
        browser.paste("Why change this?");
        let draft = draw(&mut browser);
        assert!(draft.contains("Comments") && draft.contains("/src/lib.rs#L5"));
        assert!(draft.contains("Why change this?"));
        browser.key(KeyCode::Enter.into());
        assert!(draw(&mut browser).contains("Send diff location"));
        browser.key(KeyCode::Esc.into());
        assert!(draw(&mut browser).contains("Why change this?"));
        browser.key(KeyCode::Esc.into());
        browser.key(KeyCode::Esc.into());
        browser.key(KeyCode::Tab.into());
        browser.key(KeyCode::Char('j').into());
        browser
            .preview
            .start_latest(browser.preview.deadline.unwrap());
        let second = wait_for_patch(&mut browser, &mut draw, "No text patch supplied");
        assert!(second.contains("!45 · picture.png"));
        assert!(!second.contains("v select") && !second.contains("p agent"));
    }
}
