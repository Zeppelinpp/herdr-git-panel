//! Shared diff rendering and interaction for inline previews and popup views.
use crate::{
    diff::{DiffMode, Document, ExpandResult, PreparedContext, Row},
    forge::diff::Reference,
    git::DiffSource,
    host::{DiffData, SelectionDelivery},
    review::{CommentAction, Comments, Delivery, Progress},
    theme::{shortcut_hint, NAVIGATION},
};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::Paragraph,
    Frame,
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    thread,
};

enum Loaded {
    Context(PreparedContext),
    Refresh(Box<ReadyDiff>),
}

struct ReadyDiff {
    title: String,
    doc: Document,
    source: Option<DiffSource>,
    remote_reference: Option<Arc<Reference>>,
    patch_identity: (usize, u64),
}

impl ReadyDiff {
    fn new(data: DiffData, mode: DiffMode) -> Self {
        let path = data.source.as_ref().map(DiffSource::review_path);
        let path = path.as_deref().unwrap_or_else(|| {
            data.title
                .split_once(" · ")
                .map_or(data.title.as_str(), |(_, path)| path)
        });
        let mut doc = Document::with_mode(&data.patch, mode, path);
        if data.remote_reference.is_some() {
            doc.limit_to_patch();
        }
        Self {
            patch_identity: patch_identity(&data.patch),
            doc,
            title: data.title,
            source: data.source,
            remote_reference: data.remote_reference,
        }
    }
}

fn patch_identity(patch: &str) -> (usize, u64) {
    let mut hash = DefaultHasher::new();
    patch.hash(&mut hash);
    (patch.len(), hash.finish())
}

#[derive(Clone, Copy)]
struct Expansion {
    row: usize,
    bottom: bool,
    all: bool,
}

enum ReviewOverlay {
    Comments(Box<Comments>),
    Agent {
        picker: Box<Delivery>,
        draft: Option<Box<Comments>>,
    },
}

pub(crate) struct Viewer {
    title: String,
    doc: Document,
    source: Option<DiffSource>,
    remote_reference: Option<Arc<Reference>>,
    top: usize,
    cursor: usize,
    horizontal: usize,
    body: Rect,
    status: String,
    loading: Option<Receiver<Result<Loaded>>>,
    pending: Option<Expansion>,
    wake: Option<SyncSender<()>>,
    patch_identity: (usize, u64),
    selection: Option<usize>,
    overlay: Option<ReviewOverlay>,
    agent_focused: bool,
}

impl Viewer {
    pub(crate) fn new(data: DiffData, mode: DiffMode, wake: Option<SyncSender<()>>) -> Self {
        let ready = ReadyDiff::new(data, mode);
        Self {
            patch_identity: ready.patch_identity,
            title: ready.title,
            doc: ready.doc,
            source: ready.source,
            remote_reference: ready.remote_reference,
            top: 0,
            cursor: 0,
            horizontal: 0,
            body: Rect::default(),
            status: String::new(),
            loading: None,
            pending: None,
            wake,
            selection: None,
            overlay: None,
            agent_focused: false,
        }
    }

    pub(crate) fn review_active(&self) -> bool {
        self.selection.is_some() || self.captures_input()
    }

    /// Embedded navigation may leave the diff only after reaching a boundary.
    /// A review keeps its cursor and selected snapshot inside this document.
    pub(crate) fn at_navigation_edge(&self, forward: bool) -> bool {
        !self.review_active()
            && (self.doc.is_empty()
                || if forward {
                    self.cursor >= self.doc.len().saturating_sub(1)
                } else {
                    self.cursor == 0
                })
    }

    pub(crate) fn enter_navigation_edge(&mut self, forward: bool) {
        if self.review_active() {
            return;
        }
        self.cursor = if forward {
            0
        } else {
            self.doc.len().saturating_sub(1)
        };
        if forward {
            self.top = 0;
        }
        self.clamp();
    }

    pub(crate) fn captures_input(&self) -> bool {
        self.overlay.is_some()
    }

    pub(crate) fn hide_review(&mut self) {
        if let Some(ReviewOverlay::Agent { picker, .. }) = &mut self.overlay {
            picker.hide();
        }
    }

    pub(crate) fn paste(&mut self, value: &str) {
        if let Some(ReviewOverlay::Comments(draft)) = &mut self.overlay {
            draft.paste(value);
        }
    }

    fn selected_payload(&self) -> std::result::Result<String, String> {
        let anchor = self.selection.unwrap_or(self.cursor);
        let range = self.doc.selected_line_range(anchor, self.cursor);
        if let Some(reference) = &self.remote_reference {
            if let Ok((start, end)) = range {
                return Ok(reference.new_lines(start, end));
            }
            if let Some((start, end)) = self.doc.selected_old_line_range(anchor, self.cursor) {
                return Ok(reference.old_lines(start, end));
            }
            return Err("Select a source line supplied by the forge before sending".into());
        }
        let (start, end) = range?;
        let source = self.source.as_ref().ok_or_else(|| {
            "Reopen this diff from the file list to include source information".to_string()
        })?;
        Ok(format!("{}:L{start}-L{end}", source.review_path()))
    }

    fn choose_agent(&self, payload: String, draft: Option<Box<Comments>>) -> ReviewOverlay {
        ReviewOverlay::Agent {
            picker: Box::new(Delivery::new(payload, self.wake.clone())),
            draft,
        }
    }

    fn open_review(&mut self, write_comment: bool) {
        match self.selected_payload() {
            Ok(reference) => {
                self.status.clear();
                self.overlay = Some(if write_comment {
                    ReviewOverlay::Comments(Box::new(Comments::new(reference)))
                } else {
                    self.choose_agent(reference, None)
                });
            }
            Err(error) => self.status = error,
        }
    }

    /// Unchanged content keeps its loaded context and folding state. A new
    /// snapshot restores source coordinates without reusing obsolete text.
    pub(crate) fn reconcile(&mut self, mut next: Self) {
        let same_content = match (&self.source, &next.source) {
            (Some(a), Some(b)) => a.same_content(b),
            (None, None) => {
                self.title == next.title && self.remote_reference == next.remote_reference
            }
            _ => false,
        };
        if same_content && self.patch_identity == next.patch_identity {
            self.title = next.title;
            self.source = next.source;
            self.wake = next.wake;
            // A context read may have captured the previous worktree stamp.
            self.loading = None;
            self.pending = None;
            self.status.clear();
            return;
        }
        let screen_row = self.cursor.saturating_sub(self.top);
        next.doc.set_mode(self.doc.mode());
        next.cursor = self
            .doc
            .source_line(self.cursor)
            .and_then(|(old, new)| next.doc.row_for_source(old, new))
            .unwrap_or(0);
        next.top = next.cursor.saturating_sub(screen_row);
        next.horizontal = self.horizontal;
        next.body = self.body;
        next.clamp();
        *self = next;
    }

    fn start(&mut self, refresh: bool) {
        if self.loading.is_some() {
            return;
        }
        let Some(source) = self.source.clone() else {
            self.status = "Context unavailable for this diff; reopen it from the panel".into();
            self.pending = None;
            return;
        };
        let (tx, rx) = mpsc::channel();
        let wake = self.wake.clone();
        self.loading = Some(rx);
        self.status = if refresh {
            "Refreshing diff…"
        } else {
            "Loading context…"
        }
        .into();
        let mode = self.doc.mode();
        thread::spawn(move || {
            let result = if refresh {
                source
                    .reload()
                    .map(|data| Loaded::Refresh(Box::new(ReadyDiff::new(data, mode))))
            } else {
                source.load_context().map(|text| {
                    Loaded::Context(Document::prepare_context(text, &source.review_path()))
                })
            };
            let _ = tx.send(result);
            if let Some(wake) = wake {
                let _ = wake.try_send(());
            }
        });
    }

    /// Worker completion wakes the same event loop as terminal input.
    pub(crate) fn poll(&mut self) -> bool {
        let progress = match &mut self.overlay {
            Some(ReviewOverlay::Agent { picker, .. }) => picker.poll(),
            _ => Progress::Idle,
        };
        let changed = !matches!(progress, Progress::Idle);
        if let Progress::Sent(label, outcome) = progress {
            self.overlay = None;
            self.selection = None;
            self.status = match outcome {
                SelectionDelivery::Focused => {
                    self.agent_focused = true;
                    format!("Pasted to {label}. Submit with Enter in that pane.")
                }
                SelectionDelivery::FocusFailed(error) => {
                    format!("Pasted to {label}. Switch panes manually. Focus error: {error}")
                }
            };
        }
        // Keep the selected snapshot stable while choosing or addressing an
        // agent. Queued context results attach once the review is finished.
        if self.review_active() {
            return changed;
        }
        let delivery_notice = changed.then(|| self.status.clone());
        let Some(rx) = &self.loading else {
            return changed;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return changed,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.loading = None;
                self.pending = None;
                self.status = "Context worker stopped; press r to refresh".into();
                return true;
            }
        };
        self.loading = None;
        self.status.clear();
        match result {
            Ok(Loaded::Context(context)) => match self.doc.provide_prepared(context) {
                Ok(()) => {
                    if let Some(request) = self.pending.take() {
                        // Navigation during loading must not pull the reader back.
                        if self.cursor == request.row {
                            self.expand(request.bottom, request.all);
                        }
                    }
                }
                Err(error) => {
                    self.failed(error);
                }
            },
            Ok(Loaded::Refresh(data)) => {
                let position = self.doc.source_line(self.cursor);
                let screen_row = self.cursor.saturating_sub(self.top);
                self.title = data.title;
                let mode = self.doc.mode();
                self.doc = data.doc;
                self.doc.set_mode(mode);
                self.source = data.source;
                self.remote_reference = data.remote_reference;
                self.patch_identity = data.patch_identity;
                self.pending = None;
                self.cursor = position
                    .and_then(|(old, new)| self.doc.row_for_source(old, new))
                    .unwrap_or(0);
                self.top = self.cursor.saturating_sub(screen_row);
            }
            Err(error) => {
                self.failed(format!("{error:#}"));
            }
        }
        self.clamp();
        if let Some(notice) = delivery_notice {
            self.status = notice;
        }
        true
    }

    pub(crate) fn take_agent_focus(&mut self) -> bool {
        std::mem::take(&mut self.agent_focused)
    }

    fn failed(&mut self, message: String) {
        self.pending = None;
        self.status = message;
        if !self.status.contains("press r") {
            self.status.push_str("; press r to refresh");
        }
    }

    fn clamp(&mut self) {
        let height = usize::from(self.body.height).max(1);
        self.horizontal = self
            .horizontal
            .min(self.doc.horizontal_limit(self.body.width.saturating_sub(1)));
        self.cursor = self.cursor.min(self.doc.len().saturating_sub(1));
        self.top = self.top.min(self.doc.len().saturating_sub(height));
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if self.cursor >= self.top + height {
            self.top = self.cursor + 1 - height;
        }
    }

    fn anchor(&mut self, row: usize) {
        let screen_row = self.cursor.saturating_sub(self.top);
        self.cursor = row;
        self.top = row.saturating_sub(screen_row);
        self.clamp();
    }

    fn toggle_mode(&mut self) {
        let cursor = self.doc.source_line(self.cursor);
        let pending = self
            .pending
            .and_then(|request| self.doc.source_line(request.row));
        self.doc.set_mode(match self.doc.mode() {
            DiffMode::Unified => DiffMode::SideBySide,
            DiffMode::SideBySide => DiffMode::Unified,
        });
        if let (Some(request), Some((old, new))) = (&mut self.pending, pending) {
            if let Some(row) = self.doc.row_for_source(old, new) {
                request.row = row;
            }
        }
        if let Some(row) = cursor.and_then(|(old, new)| self.doc.row_for_source(old, new)) {
            self.anchor(row);
        }
    }

    fn can_select_lines(&self) -> bool {
        !self.doc.patch_only() || !self.doc.is_empty()
    }

    fn expand(&mut self, bottom: bool, all: bool) {
        if self.doc.patch_only() {
            return;
        }
        match self.doc.toggle(self.cursor, bottom, all) {
            ExpandResult::Changed { anchor } => self.anchor(anchor),
            ExpandResult::NeedsContext => {
                self.pending = Some(Expansion {
                    row: self.cursor,
                    bottom,
                    all,
                });
                self.start(false);
            }
            ExpandResult::Unchanged => (),
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        if let Some(overlay) = self.overlay.take() {
            self.overlay = match overlay {
                ReviewOverlay::Comments(mut draft) => match draft.key(key) {
                    CommentAction::Edit => Some(ReviewOverlay::Comments(draft)),
                    CommentAction::Back => None,
                    CommentAction::ChooseAgent(payload) => {
                        Some(self.choose_agent(payload, Some(draft)))
                    }
                },
                ReviewOverlay::Agent { mut picker, draft } => {
                    if picker.key(key) {
                        draft.map(ReviewOverlay::Comments)
                    } else {
                        Some(ReviewOverlay::Agent { picker, draft })
                    }
                }
            };
            return false;
        }
        if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') {
            return true;
        }
        let code = if key.code == KeyCode::Enter && key.modifiers == KeyModifiers::SHIFT {
            KeyCode::Enter
        } else if let Some(code) = crate::keys::navigation_key(key) {
            code
        } else {
            return false;
        };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                if self.selection.take().is_none() {
                    return true;
                }
            }
            KeyCode::Char('v' | 'p' | 'c') if !self.can_select_lines() => (),
            KeyCode::Char('r' | ' ') if self.doc.patch_only() => (),
            KeyCode::Char('v') => {
                self.selection = if self.selection.is_some() {
                    None
                } else {
                    Some(self.cursor)
                };
            }
            KeyCode::Char('s') if !self.review_active() => {
                self.toggle_mode();
            }
            KeyCode::Char('p') => self.open_review(false),
            KeyCode::Char('c') if self.selection.is_some() => self.open_review(true),
            KeyCode::Down => self.cursor = self.cursor.saturating_add(1),
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::PageDown => {
                self.cursor = self
                    .cursor
                    .saturating_add(usize::from(self.body.height).max(1));
            }
            KeyCode::PageUp => {
                self.cursor = self
                    .cursor
                    .saturating_sub(usize::from(self.body.height).max(1));
            }
            KeyCode::Right => self.horizontal = self.horizontal.saturating_add(4),
            KeyCode::Left => self.horizontal = self.horizontal.saturating_sub(4),
            KeyCode::Home => {
                self.cursor = 0;
                self.horizontal = 0;
            }
            KeyCode::End => self.cursor = self.doc.len().saturating_sub(1),
            KeyCode::Enter if !self.review_active() => self.expand(
                key.modifiers.contains(KeyModifiers::SHIFT)
                    || self.doc.expand_from_bottom(self.cursor),
                false,
            ),
            KeyCode::Char('t') if !self.review_active() => self.expand(false, false),
            KeyCode::Char('b') if !self.review_active() => self.expand(true, false),
            KeyCode::Char('a') if !self.review_active() => self.expand(false, true),
            KeyCode::Char(' ') => {
                self.selection = None;
                if let Some(anchor) = self.doc.collapse(self.cursor) {
                    self.anchor(anchor);
                }
            }
            KeyCode::Char('[') | KeyCode::Char(']') => {
                if let Some(row) = self
                    .doc
                    .next_change(self.cursor, key.code == KeyCode::Char(']'))
                {
                    self.cursor = row;
                }
            }
            KeyCode::Char('r') => {
                self.selection = None;
                self.pending = None;
                self.start(true);
            }
            _ => (),
        }
        self.clamp();
        false
    }

    pub(crate) fn mouse(&mut self, mouse: MouseEvent) {
        match &mut self.overlay {
            Some(ReviewOverlay::Agent { picker, .. }) => {
                picker.mouse(mouse);
                return;
            }
            Some(ReviewOverlay::Comments(_)) => return,
            None => (),
        }
        if !self.body.contains((mouse.column, mouse.row).into()) {
            return;
        }
        match mouse.kind {
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let max = self.doc.len().saturating_sub(usize::from(self.body.height));
                self.top = if mouse.kind == MouseEventKind::ScrollDown {
                    self.top.saturating_add(3).min(max)
                } else {
                    self.top.saturating_sub(3)
                };
                self.cursor = self.cursor.clamp(
                    self.top,
                    self.top + usize::from(self.body.height).saturating_sub(1),
                );
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let previous = self.cursor;
                self.cursor = self.top + usize::from(mouse.row - self.body.y);
                if self.can_select_lines() && !self.doc.is_fold(self.cursor) {
                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                        self.selection.get_or_insert(previous);
                    } else {
                        self.selection = None;
                    }
                }
                let bottom = mouse.column >= self.body.x + self.body.width / 2;
                if self.doc.is_fold(self.cursor) && !self.review_active() {
                    self.expand(bottom, mouse.modifiers.contains(KeyModifiers::SHIFT));
                }
            }
            _ => (),
        }
        self.clamp();
    }

    pub(crate) fn render_mode(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        focused: bool,
        embedded: bool,
    ) {
        let comments_height = match &self.overlay {
            Some(ReviewOverlay::Comments(draft)) => draft.height(area.height),
            _ => 0,
        };
        let [title_area, metadata_area, body, status_area, hints, comments] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(u16::from(!self.doc.metadata().is_empty())),
            Constraint::Min(1),
            Constraint::Length(u16::from(!self.status.is_empty())),
            Constraint::Length(u16::from(comments_height == 0)),
            Constraint::Length(comments_height),
        ])
        .areas(area);
        self.body = body;
        self.clamp();
        let title: String = self
            .title
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        frame.render_widget(
            Paragraph::new(title).style(Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD)),
            title_area,
        );
        frame.render_widget(
            Paragraph::new(self.doc.metadata()).style(Style::new().fg(Color::Yellow)),
            metadata_area,
        );
        for screen in 0..self.body.height {
            let index = self.top + usize::from(screen);
            if index >= self.doc.len() {
                break;
            }
            let width = self.body.width.saturating_sub(1);
            let row = self.doc.row(index, self.horizontal, width);
            let area = Rect::new(self.body.x, self.body.y + screen, self.body.width, 1);
            let selected = focused
                && self.selection.is_some_and(|anchor| {
                    (anchor.min(self.cursor)..=anchor.max(self.cursor)).contains(&index)
                });
            let cursor = focused && index == self.cursor;
            match row {
                Row::Full(line) => render_line(frame, area, line, selected, Some(cursor)),
                Row::Split(old, new) => {
                    let left = (self.doc.column_width(width) + 1).min(area.width);
                    let divider = area.x + left;
                    render_line(
                        frame,
                        Rect {
                            width: left,
                            ..area
                        },
                        old,
                        selected,
                        Some(cursor),
                    );
                    if divider < area.right() {
                        frame.render_widget(
                            Line::styled("│", Style::new().fg(Color::DarkGray)),
                            Rect::new(divider, area.y, 1, 1),
                        );
                        let right = Rect::new(divider + 1, area.y, area.right() - divider - 1, 1);
                        render_line(frame, right, new, selected, None);
                    }
                }
            }
        }
        frame.render_widget(
            Paragraph::new(self.status.as_str()).style(Style::new().fg(Color::Yellow)),
            status_area,
        );
        let layout = match self.doc.mode() {
            DiffMode::Unified => "s split",
            DiffMode::SideBySide => "s unified",
        };
        let close = if embedded { "Esc files" } else { "q close" };
        let shortcuts: &[&str] = if self.selection.is_some() {
            &["c comment", "p send to agent", "↑↓ extend", "v/Esc cancel"]
        } else if self.doc.patch_only() && self.can_select_lines() {
            &[
                "v select",
                "p agent",
                layout,
                "←→ pan",
                "[ ] changes",
                close,
            ]
        } else if self.doc.patch_only() {
            &[layout, "←→ pan", "[ ] changes", close]
        } else if self.doc.is_empty() {
            &["r refresh", close]
        } else {
            &[
                layout,
                "←→ pan",
                "v select",
                "p agent",
                "Enter expand",
                "[ ] changes",
                "Space fold",
                "r refresh",
                close,
                "↑↓ move",
                "t/b edges",
                "a all",
            ]
        };
        let hint = shortcut_hint(shortcuts, area.width);
        frame.render_widget(
            Paragraph::new(hint).style(Style::new().fg(Color::Gray)),
            hints,
        );
        match &mut self.overlay {
            Some(ReviewOverlay::Comments(draft)) => draft.render(frame, comments),
            Some(ReviewOverlay::Agent { picker, .. }) => picker.render(frame, area),
            None => (),
        }
    }
}

fn render_line(
    frame: &mut Frame,
    area: Rect,
    mut line: Line<'static>,
    selected: bool,
    cursor: Option<bool>,
) {
    if selected {
        line = line.style(NAVIGATION);
        for span in &mut line.spans {
            span.style = span.style.patch(NAVIGATION);
        }
    }
    // The right column shares the left column's gutter cursor.
    if let Some(active) = cursor {
        let marker = if active { "›" } else { " " };
        line.spans.insert(
            0,
            ratatui::text::Span::styled(marker, Style::new().fg(Color::Blue)),
        );
    }
    let style = line.style;
    frame.render_widget(Paragraph::new(line).style(style), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};
    use std::time::Instant;

    #[test]
    fn navigation_edges_follow_document_bounds_and_hold_an_active_review() {
        let mut viewer = fixture();
        assert!(viewer.at_navigation_edge(false));
        assert!(!viewer.at_navigation_edge(true));

        viewer.cursor = 1;
        assert!(!viewer.at_navigation_edge(false));
        assert!(!viewer.at_navigation_edge(true));

        viewer.cursor = viewer.doc.len() - 1;
        assert!(viewer.at_navigation_edge(true));
        assert!(!viewer.at_navigation_edge(false));
        viewer.key(KeyEvent::from(KeyCode::Char('v')));
        assert!(!viewer.at_navigation_edge(true));
        assert!(!viewer.at_navigation_edge(false));
        viewer.key(KeyEvent::from(KeyCode::Esc));
        assert!(viewer.at_navigation_edge(true));
    }

    #[test]
    fn modified_letters_do_not_start_delivery_or_change_the_diff_selection() {
        let mut viewer = fixture();
        viewer.cursor = 3;
        for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
            for ch in ['p', 'j', 'v', 'q'] {
                assert!(!viewer.key(KeyEvent::new(KeyCode::Char(ch), modifiers)));
            }
        }
        assert_eq!(viewer.cursor, 3);
        assert!(!viewer.review_active());
        assert!(viewer.status.is_empty());
        // This fixture has no source; plain p still attempts delivery.
        viewer.key(KeyCode::Char('p').into());
        assert!(viewer.status.contains("source information"));
    }

    #[test]
    fn empty_diff_is_a_navigation_edge_in_either_direction() {
        let viewer = Viewer::new(data(String::new()), DiffMode::Unified, None);
        assert!(viewer.at_navigation_edge(false));
        assert!(viewer.at_navigation_edge(true));
    }

    #[test]
    fn entering_a_diff_uses_the_near_edge_and_preserves_an_active_selection() {
        let mut viewer = fixture();
        viewer.body = Rect::new(0, 0, 100, 5);
        viewer.cursor = 3;
        viewer.top = 1;
        viewer.enter_navigation_edge(true);
        assert_eq!((viewer.cursor, viewer.top), (0, 0));
        viewer.enter_navigation_edge(false);
        assert_eq!(viewer.cursor, viewer.doc.len() - 1);
        assert_eq!(
            viewer.top + usize::from(viewer.body.height),
            viewer.doc.len()
        );

        viewer.key(KeyEvent::from(KeyCode::Char('v')));
        let cursor = viewer.cursor;
        let anchor = viewer.selection;
        viewer.enter_navigation_edge(true);
        assert_eq!(viewer.cursor, cursor);
        assert_eq!(viewer.selection, anchor);
    }

    fn data(patch: String) -> DiffData {
        DiffData {
            title: "unstaged · 中文.rs".into(),
            patch,
            source: None,
            remote_reference: None,
        }
    }

    fn fixture() -> Viewer {
        let patch = "@@ -26,11 +26,11 @@\n line26\n line27\n line28\n line29\n line30\n-old31\n+new31\n line32\n line33\n line34\n line35\n line36\n";
        Viewer::new(data(patch.into()), DiffMode::Unified, None)
    }

    fn context() -> String {
        (1..=100)
            .map(|i| {
                if i == 31 {
                    "new31\n".into()
                } else {
                    format!("line{i}\n")
                }
            })
            .collect()
    }

    fn draw(viewer: &mut Viewer, terminal: &mut Terminal<TestBackend>) -> String {
        terminal
            .draw(|f| viewer.render_mode(f, f.area(), true, false))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn syntax_uses_title_fallback_and_keeps_theme_washes_emphasis_and_selection() {
        use crate::theme::{Appearance, Theme};
        let patch = "@@ -1,2 +1,2 @@\n fn demo() {\n-    let id = 42;\n+    let id = 43;\n";
        let mut viewer = Viewer::new(data(patch.into()), DiffMode::Unified, None);
        let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
        draw(&mut viewer, &mut terminal);
        let first = viewer.body.y;
        for name in ["catppuccin", "one-light"] {
            let theme =
                Theme::from_config(&format!("[theme]\nname='{name}'"), Appearance::Dark).unwrap();
            let mut buffer = terminal.backend().buffer().clone();
            theme.apply(&mut buffer);
            assert_eq!(buffer[(13, first)].fg, theme.branch);
            assert_eq!(buffer[(16, first)].fg, theme.blue);
            for y in [first + 1, first + 2] {
                let edited = &buffer[(27, y)];
                assert_eq!(edited.fg, theme.peach);
                assert!(edited
                    .modifier
                    .contains(Modifier::BOLD | Modifier::UNDERLINED));
                assert_eq!(edited.bg, buffer[(59, y)].bg);
                assert_ne!(edited.bg, theme.background);
                assert_eq!(buffer[(17, y)].fg, theme.branch);
            }
            assert_ne!(buffer[(27, first + 1)].bg, buffer[(27, first + 2)].bg);
        }
        viewer.cursor = 1;
        viewer.key(KeyEvent::from(KeyCode::Char('v')));
        viewer.key(KeyEvent::from(KeyCode::Down));
        draw(&mut viewer, &mut terminal);
        let mut buffer = terminal.backend().buffer().clone();
        let theme = Theme::default();
        theme.apply(&mut buffer);
        for y in [first + 1, first + 2] {
            assert_eq!(buffer[(27, y)].bg, theme.navigation);
            assert_eq!(buffer[(27, y)].fg, theme.peach);
            assert!(buffer[(27, y)].modifier.contains(Modifier::UNDERLINED));
        }
    }

    #[test]
    fn split_view_draws_independent_columns_and_full_width_folds() {
        let patch = "@@ -1,4 +1,3 @@\n before\n-old\n-removed\n+new\n after\n";
        let mut viewer = Viewer::new(data(patch.into()), DiffMode::SideBySide, None);
        let mut terminal = Terminal::new(TestBackend::new(60, 10)).unwrap();
        draw(&mut viewer, &mut terminal);
        let buffer = terminal.backend().buffer();
        let row = |y: u16| -> String { (0..60).map(|x| buffer[(x, y)].symbol()).collect() };
        let first = viewer.body.y;
        assert!(row(first).contains("1   before"));
        assert!(row(first).contains("│   1   before"));
        assert!(row(first + 1).contains("2 - old"));
        assert!(row(first + 1).contains("│   2 + new"));
        assert_eq!(buffer[(29, first + 1)].bg, Color::Red);
        assert_eq!(buffer[(31, first + 1)].bg, Color::Green);
        assert!(row(first + 2).trim_end().ends_with('│'));
        assert!(row(first + 3).contains("4   after"));
        assert!(row(first + 3).contains("│   3   after"));
        assert!(!row(first + 4).contains('│'));

        viewer.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 48,
            row: first + 1,
            modifiers: KeyModifiers::NONE,
        });
        viewer.key(KeyEvent::from(KeyCode::Char('v')));
        viewer.key(KeyEvent::from(KeyCode::Down));
        assert_eq!(
            viewer
                .doc
                .selected_line_range(viewer.selection.unwrap(), viewer.cursor),
            Ok((2, 2))
        );
        viewer.key(KeyEvent::from(KeyCode::Char('s')));
        assert_eq!(viewer.doc.mode(), DiffMode::SideBySide);
    }

    #[test]
    fn split_view_pans_both_columns_and_reclamps_on_resize() {
        let patch = "@@ -1 +1 @@\n-0123456789old\n+0123456789new\n";
        let mut viewer = Viewer::new(data(patch.into()), DiffMode::SideBySide, None);
        let mut terminal = Terminal::new(TestBackend::new(30, 8)).unwrap();
        draw(&mut viewer, &mut terminal);
        for _ in 0..5 {
            viewer.key(KeyEvent::from(KeyCode::Right));
        }
        let screen = draw(&mut viewer, &mut terminal);
        assert!(screen.contains("1 - 6789old│   1 + 6789new"));
        assert!(screen.trim_end().ends_with("s unified  ←→ pan  v select"));
        terminal.backend_mut().resize(9, 8);
        draw(&mut viewer, &mut terminal);
        terminal.backend_mut().resize(90, 8);
        let screen = draw(&mut viewer, &mut terminal);
        assert!(screen.contains("0123456789old"));
        assert!(screen.contains("0123456789new"));
        assert_eq!(viewer.horizontal, 0);
    }

    #[test]
    fn layout_switch_preserves_expanded_context_and_tracks_the_new_line() {
        let mut viewer = fixture();
        viewer.doc.provide_context(context()).unwrap();
        viewer.key(KeyEvent::from(KeyCode::Char('a')));
        viewer.key(KeyEvent::from(KeyCode::Char(']')));
        let unified_len = viewer.doc.len();
        viewer.key(KeyEvent::from(KeyCode::Char('s')));
        assert_eq!(viewer.doc.len(), unified_len - 1);
        assert_eq!(
            viewer.doc.source_line(viewer.cursor),
            Some((Some(31), Some(31)))
        );
        assert!(!viewer.doc.is_fold(0));
        viewer.key(KeyEvent::from(KeyCode::Char('s')));
        assert_eq!(
            viewer.doc.source_line(viewer.cursor),
            Some((None, Some(31)))
        );
        assert_eq!(viewer.doc.len(), unified_len);
    }

    #[test]
    fn keyboard_and_mouse_expand_collapse_and_keep_source_coordinates() {
        let mut viewer = fixture();
        viewer.doc.provide_context(context()).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        let screen = draw(&mut viewer, &mut terminal);
        assert!(screen.contains('中') && screen.contains('文') && screen.contains(".rs"));
        assert!(screen.contains("25 unchanged"));
        assert!(screen.contains("line28"));
        viewer.key(KeyEvent::from(KeyCode::Char('t')));
        assert_eq!(
            viewer.doc.source_line(viewer.cursor),
            Some((Some(1), Some(1)))
        );
        viewer.key(KeyEvent::from(KeyCode::Char(' ')));
        assert!(viewer.doc.is_fold(viewer.cursor));
        draw(&mut viewer, &mut terminal);
        viewer.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: viewer.body.right() - 1,
            row: viewer.body.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(
            viewer.doc.source_line(viewer.cursor),
            Some((Some(11), Some(11)))
        );
        viewer.key(KeyEvent::from(KeyCode::Char(' ')));
        viewer.key(KeyEvent::from(KeyCode::Char(']')));
        assert_eq!(
            viewer.doc.source_line(viewer.cursor),
            Some((Some(31), None))
        );
    }

    #[test]
    fn late_context_does_not_move_a_reader_who_navigated_during_loading() {
        let mut viewer = fixture();
        let (tx, rx) = mpsc::channel();
        viewer.loading = Some(rx);
        viewer.pending = Some(Expansion {
            row: 0,
            bottom: false,
            all: false,
        });
        viewer.key(KeyEvent::from(KeyCode::Char(']')));
        let selected = viewer.doc.source_line(viewer.cursor);
        tx.send(Ok(Loaded::Context(Document::prepare_context(
            context(),
            "",
        ))))
        .unwrap();
        assert!(viewer.poll());
        assert_eq!(viewer.doc.source_line(viewer.cursor), selected);
        assert!(viewer.doc.is_fold(0));
        assert!(!viewer.poll());
        assert!(viewer.key(KeyEvent::from(KeyCode::Esc)));
    }

    #[test]
    fn default_expansion_reveals_adjacent_patch_context_before_loading() {
        let mut viewer = fixture();
        viewer.cursor = viewer.doc.row_for_source(None, Some(26)).unwrap();
        viewer.key(KeyEvent::from(KeyCode::Char(' ')));
        viewer.key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(
            viewer.doc.source_line(viewer.cursor),
            Some((Some(26), Some(26)))
        );
        assert!(viewer.loading.is_none());
        assert!(viewer.status.is_empty());
        viewer.key(KeyEvent::from(KeyCode::Char(' ')));
        assert!(viewer.doc.is_fold(viewer.cursor));
    }

    #[test]
    fn refresh_preserves_source_location_and_reports_failed_context() {
        let mut viewer = fixture();
        viewer.doc.provide_context(context()).unwrap();
        viewer.key(KeyEvent::from(KeyCode::Char('a')));
        viewer.cursor = 24;
        let selected = viewer.doc.source_line(viewer.cursor);
        let (tx, rx) = mpsc::channel();
        viewer.loading = Some(rx);
        tx.send(Ok(Loaded::Refresh(Box::new(ReadyDiff::new(data(
            "@@ -26,11 +26,11 @@\n line26\n line27\n line28\n line29\n line30\n-old31\n+new31\n line32\n line33\n line34\n line35\n line36\n".into(),
        ), DiffMode::Unified))))).unwrap();
        viewer.poll();
        assert!(viewer.doc.is_fold(viewer.cursor));
        let (old, new) = selected.unwrap();
        assert_eq!(viewer.doc.row_for_source(old, new), Some(viewer.cursor));
        let (tx, rx) = mpsc::channel();
        viewer.loading = Some(rx);
        tx.send(Ok(Loaded::Context(Document::prepare_context(
            "changed\n".into(),
            "",
        ))))
        .unwrap();
        viewer.poll();
        assert!(viewer.status.contains("refresh"));
    }

    fn inserted_patch(count: usize) -> String {
        let mut patch = format!("--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,{count} @@\n");
        for i in 0..count {
            patch.push_str(&format!("+line {i:06} let timeout = 5000;\n"));
        }
        patch
    }

    #[test]
    fn large_offsets_resize_and_page_navigation_stay_inside_content() {
        let mut viewer = Viewer::new(data(inserted_patch(70_000)), DiffMode::Unified, None);
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        draw(&mut viewer, &mut terminal);
        viewer.key(KeyEvent::from(KeyCode::End));
        let screen = draw(&mut viewer, &mut terminal);
        assert!(viewer.cursor > usize::from(u16::MAX));
        assert!(screen.contains("069999"));
        for _ in 0..3 {
            viewer.key(KeyEvent::from(KeyCode::PageDown));
        }
        assert_eq!(viewer.cursor, 69_999);
        assert_eq!(
            viewer.top + usize::from(viewer.body.height),
            viewer.doc.len()
        );
        terminal.backend_mut().resize(80, 30);
        draw(&mut viewer, &mut terminal);
        assert_eq!(
            viewer.top + usize::from(viewer.body.height),
            viewer.doc.len()
        );
        viewer.key(KeyEvent::from(KeyCode::PageUp));
        assert_eq!(viewer.cursor, 69_999 - usize::from(viewer.body.height));
    }

    #[test]
    fn horizontal_scroll_is_bounded_and_reclamped_after_resize() {
        let mut viewer = Viewer::new(data(inserted_patch(2)), DiffMode::Unified, None);
        let mut terminal = Terminal::new(TestBackend::new(20, 10)).unwrap();
        draw(&mut viewer, &mut terminal);
        for _ in 0..100 {
            viewer.key(KeyEvent::from(KeyCode::Right));
        }
        assert!(viewer.horizontal > 0);
        assert_eq!(viewer.horizontal, viewer.doc.horizontal_limit(19));
        terminal.backend_mut().resize(120, 10);
        draw(&mut viewer, &mut terminal);
        assert_eq!(viewer.horizontal, 0);
    }

    #[test]
    fn unchanged_preview_refresh_keeps_loaded_context_and_manual_expansion() {
        let mut viewer = fixture();
        viewer.doc.provide_context(context()).unwrap();
        viewer.key(KeyEvent::from(KeyCode::Char('a')));
        let rows = viewer.doc.len();
        viewer.cursor = 14;
        let position = viewer.doc.source_line(viewer.cursor);
        viewer.reconcile(fixture());
        assert_eq!(viewer.doc.len(), rows);
        assert_eq!(viewer.doc.source_line(viewer.cursor), position);
        assert_eq!(viewer.cursor, 14);
    }

    #[test]
    fn visual_selection_tracks_both_directions_and_escape_cancels_before_closing() {
        let mut viewer = fixture();
        viewer.cursor = viewer.doc.row_for_source(Some(31), None).unwrap();
        let start = viewer.cursor;
        viewer.key(KeyEvent::from(KeyCode::Char('v')));
        viewer.key(KeyEvent::from(KeyCode::Down));
        viewer.horizontal = 200;
        let range = viewer
            .doc
            .selected_line_range(viewer.selection.unwrap(), viewer.cursor)
            .unwrap();
        assert_eq!(range, (31, 31));
        viewer.key(KeyEvent::from(KeyCode::Up));
        viewer.key(KeyEvent::from(KeyCode::Up));
        assert_eq!(viewer.selection, Some(start));
        assert!(viewer.review_active());
        assert!(!viewer.key(KeyEvent::from(KeyCode::Esc)));
        assert!(!viewer.review_active());
        assert!(viewer.key(KeyEvent::from(KeyCode::Esc)));
    }

    #[test]
    fn agent_payload_contains_only_the_file_path_and_selected_line_range() {
        use crate::git::{ChangeKind, FileStat, Repo, WorkingFile};

        let root = tempfile::tempdir().unwrap();
        let repo = Repo {
            path: root.path().to_path_buf(),
        };
        let path = "中文 file.rs";
        std::fs::write(root.path().join(path), "first\nsecond\nthird\n").unwrap();
        let file = WorkingFile {
            kind: ChangeKind::Untracked,
            stat: FileStat {
                path: path.into(),
                added: "3".into(),
                deleted: "0".into(),
            },
        };
        let mut viewer = Viewer::new(
            repo.working_diff_data(&file).unwrap(),
            DiffMode::Unified,
            None,
        );
        viewer.key(KeyEvent::from(KeyCode::Down));
        viewer.key(KeyEvent::from(KeyCode::Char('v')));
        viewer.key(KeyEvent::from(KeyCode::Down));
        assert_eq!(
            viewer.selected_payload().unwrap(),
            format!("{}:L2-L3", root.path().join(path).display())
        );
    }

    #[test]
    fn remote_selection_uses_the_old_revision_for_deletions_and_new_revision_for_mixed_rows() {
        use crate::forge::diff::gitlab_fixture_reference;

        let mut patch = data(
            "@@ -10,3 +10,2 @@\n-deleted line\n-removed too\n+replacement\n unchanged\n".into(),
        );
        patch.remote_reference = Some(Arc::new(gitlab_fixture_reference("src/path new#.rs")));
        let mut viewer = Viewer::new(patch, DiffMode::Unified, None);
        viewer.cursor = viewer.doc.row_for_source(Some(10), None).unwrap();
        viewer.key(KeyCode::Char('v').into());
        viewer.key(KeyCode::Down.into());
        assert_eq!(
            viewer.selected_payload().unwrap(),
            format!(
                "https://gitlab.example.com/org/project/-/blob/{}/src/path%20new%23.rs#L10-11",
                "a".repeat(40)
            )
        );
        viewer.key(KeyCode::Down.into());
        viewer.key(KeyCode::Down.into());
        assert_eq!(
            viewer.selected_payload().unwrap(),
            format!(
                "https://gitlab.example.com/org/project/-/blob/{}/src/path%20new%23.rs#L10-11",
                "b".repeat(40)
            )
        );
    }

    #[test]
    fn click_moves_cursor_and_shift_click_selects_source_rows_without_expanding_them() {
        let mut viewer = fixture();
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        draw(&mut viewer, &mut terminal);
        let start = viewer.doc.row_for_source(Some(31), None).unwrap();
        let y = viewer.body.y + (start - viewer.top) as u16;
        let rows_before = viewer.doc.len();
        let click = |row, modifiers| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 30,
            row,
            modifiers,
        };

        viewer.mouse(click(y, KeyModifiers::NONE));
        assert_eq!(viewer.cursor, start);
        assert_eq!(viewer.selection, None);
        assert!(!viewer.review_active());

        viewer.mouse(click(y + 2, KeyModifiers::SHIFT));
        assert_eq!(viewer.selection, Some(start));
        assert_eq!(viewer.cursor, start + 2);
        assert!(viewer.review_active());

        viewer.mouse(click(y + 3, KeyModifiers::SHIFT));
        assert_eq!(viewer.selection, Some(start));
        assert_eq!(viewer.cursor, start + 3);
        let range = viewer
            .doc
            .selected_line_range(start, viewer.cursor)
            .unwrap();
        assert_eq!(range, (31, 33));
        assert_eq!(viewer.doc.len(), rows_before);
        assert!(viewer.loading.is_none());

        viewer.mouse(click(y + 1, KeyModifiers::NONE));
        assert_eq!(viewer.cursor, start + 1);
        assert_eq!(viewer.selection, None);
        assert!(!viewer.review_active());
    }

    #[test]
    fn same_content_rewrite_keeps_folds_and_replaces_the_worktree_stamp() {
        use crate::git::{ChangeKind, FileStat, Repo, WorkingFile};
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let result = std::process::Command::new("git")
                .arg("-C")
                .arg(root.path())
                .args(args)
                .output()
                .unwrap();
            assert!(result.status.success());
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "Refresh Test"]);
        git(&["config", "user.email", "refresh@example.invalid"]);
        let original: String = (1..=100).map(|i| format!("line{i}\n")).collect();
        std::fs::write(root.path().join("file.txt"), original).unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "Base"]);
        std::fs::write(root.path().join("file.txt"), context()).unwrap();
        let repo = Repo::discover(root.path()).unwrap();
        let file = WorkingFile {
            kind: ChangeKind::Unstaged,
            stat: FileStat {
                path: "file.txt".into(),
                added: "1".into(),
                deleted: "1".into(),
            },
        };
        let mut viewer = Viewer::new(
            repo.working_diff_data(&file).unwrap(),
            DiffMode::Unified,
            None,
        );
        viewer.doc.provide_context(context()).unwrap();
        viewer.key(KeyEvent::from(KeyCode::Char('a')));
        let rows = viewer.doc.len();
        let old_source = viewer.source.clone().unwrap();
        std::fs::write(root.path().join("file.txt"), context()).unwrap();
        let next = Viewer::new(
            repo.working_diff_data(&file).unwrap(),
            DiffMode::Unified,
            None,
        );
        assert_ne!(
            viewer.source, next.source,
            "the rewrite must change the stamp"
        );
        assert!(old_source.load_context().is_err());
        viewer.reconcile(next);
        assert_eq!(viewer.doc.len(), rows);
        assert_eq!(viewer.source.unwrap().load_context().unwrap(), context());
    }

    #[test]
    fn mode_changes_remain_visible_alongside_the_code_diff() {
        let mut viewer = Viewer::new(
            data("old mode 100644\nnew mode 100755\n@@ -1 +1 @@\n-old\n+new\n".into()),
            DiffMode::Unified,
            None,
        );
        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        let screen = draw(&mut viewer, &mut terminal);
        assert!(screen.contains("old mode 100644"));
        assert!(screen.contains("new mode 100755"));
        assert!(screen.contains("new"));
    }

    /// Run with --release --ignored --nocapture; timings are observations,
    /// not thresholds that depend on the machine executing the test suite.
    #[test]
    #[ignore]
    fn diff_viewport_benchmark() {
        for count in [1_000, 10_000, 100_000] {
            let patch = inserted_patch(count);
            let start = Instant::now();
            let mut viewer = Viewer::new(data(patch), DiffMode::Unified, None);
            let build = start.elapsed();
            let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
            draw(&mut viewer, &mut terminal);
            let start = Instant::now();
            for _ in 0..300 {
                viewer.key(KeyEvent::from(KeyCode::Down));
                terminal
                    .draw(|f| viewer.render_mode(f, f.area(), true, false))
                    .unwrap();
            }
            eprintln!(
                "{count} changed lines: build={build:?}, 300 frames={:?}",
                start.elapsed()
            );
        }
    }
}
