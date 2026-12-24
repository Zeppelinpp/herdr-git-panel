//! Compose and deliver a message about one immutable diff selection.
mod comments;
pub(crate) use comments::{CommentAction, Comments};

use crate::{
    graph::truncate,
    host::{self, AgentInput, AgentPane, SelectionDelivery},
    theme::{shortcut_hint, NAVIGATION},
};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};
use std::{
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
};
use unicode_width::UnicodeWidthStr;

const ACCENT: Style = Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD);
const MUTED: Style = Style::new().fg(Color::Gray);
const GUIDE: Style = Style::new().fg(Color::DarkGray);
const WARNING: Style = Style::new().fg(Color::Yellow);

/// Keep selection in agent indices. Only the view knows about heading rows.
#[derive(Default)]
struct TargetRows {
    items: Vec<ListItem<'static>>,
    positions: Vec<usize>,
}

impl TargetRows {
    fn build(targets: &[AgentPane], width: usize) -> Self {
        let mut rows = Self::default();
        for root in targets.chunk_by(|a, b| a.group.root_id == b.group.root_id) {
            let group = &root[0].group;
            let mut metadata = vec![Span::styled(agent_count(root.len()), MUTED)];
            if group.root_current {
                metadata.extend([Span::raw("  "), Span::styled("Current", ACCENT)]);
            }
            rows.items.push(annotated_row(
                vec![],
                &group.root_label,
                Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD),
                metadata,
                width,
            ));
            let mut spaces = root
                .chunk_by(|a, b| a.workspace_id == b.workspace_id)
                .peekable();
            while let Some(space) = spaces.next() {
                let last_space = spaces.peek().is_none();
                let indent = if let Some(label) = &space[0].group.worktree {
                    let branch = if last_space { "└─ " } else { "├─ " };
                    let current = space[0]
                        .group
                        .current
                        .then(|| Span::styled("Current", ACCENT));
                    rows.items.push(annotated_row(
                        vec![Span::styled(branch, GUIDE)],
                        label,
                        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                        current.into_iter().collect(),
                        width,
                    ));
                    if last_space {
                        "   "
                    } else {
                        "│  "
                    }
                } else {
                    ""
                };
                for (i, target) in space.iter().enumerate() {
                    let last = i + 1 == space.len() && (last_space || !indent.is_empty());
                    let branch = if last { "└─ " } else { "├─ " };
                    let (glyph, status, style) = agent_status(target);
                    rows.positions.push(rows.items.len());
                    rows.items.push(annotated_row(
                        vec![
                            Span::styled(format!("{indent}{branch}"), GUIDE),
                            Span::styled(format!("{glyph} "), style),
                        ],
                        &target.name,
                        Style::default(),
                        vec![
                            Span::styled(target.kind.replace(char::is_control, " "), MUTED),
                            Span::raw("  "),
                            Span::styled(status, style),
                        ],
                        width,
                    ));
                }
            }
        }
        rows
    }
}

fn agent_count(count: usize) -> String {
    let label = if count == 1 { "agent" } else { "agents" };
    format!("{count} {label}")
}

fn agent_status(target: &AgentPane) -> (&'static str, &'static str, Style) {
    if target.input == AgentInput::Starting {
        return ("◌", "starting", ACCENT);
    }
    match target.status.as_str() {
        "blocked" => ("◉", "blocked", Style::new().fg(Color::Red)),
        "working" => ("◐", "working", WARNING),
        "done" => ("●", "done", Style::new().fg(Color::Cyan)),
        "idle" => ("✓", "idle", Style::new().fg(Color::Green)),
        _ => ("○", "unknown", MUTED),
    }
}

fn annotated_row(
    mut leading: Vec<Span<'static>>,
    title: &str,
    style: Style,
    mut metadata: Vec<Span<'static>>,
    width: usize,
) -> ListItem<'static> {
    let available = width.saturating_sub(leading.iter().map(Span::width).sum());
    let mut meta_width = metadata.iter().map(Span::width).sum::<usize>();
    if available.saturating_sub(meta_width + 2) < 10 {
        // Keep the final field (usually status) if the pane is narrow.
        metadata = metadata.pop().into_iter().collect();
        meta_width = metadata.iter().map(Span::width).sum();
        if available.saturating_sub(meta_width + 2) < 10 {
            metadata.clear();
            meta_width = 0;
        }
    }
    let title_width = available.saturating_sub(meta_width + if meta_width > 0 { 2 } else { 0 });
    let title = truncate(title, title_width);
    let title_used = title.width();
    leading.push(Span::styled(title, style));
    if meta_width > 0 {
        leading.push(Span::raw(
            " ".repeat(available.saturating_sub(title_used + meta_width)),
        ));
        leading.extend(metadata);
    }
    ListItem::new(Line::from(leading))
}

enum Update {
    Targets(Vec<AgentPane>),
    Sent(String, SelectionDelivery),
}

pub(crate) enum Progress {
    Idle,
    Changed,
    Sent(String, SelectionDelivery),
}

pub(crate) struct Delivery {
    payload: String,
    targets: Vec<AgentPane>,
    selected: usize,
    list: ListState,
    loading: bool,
    sending: bool,
    error: String,
    receiver: Option<Receiver<Result<Update>>>,
    wake: Option<SyncSender<()>>,
    hits: Vec<(Rect, usize)>,
    send_hit: Rect,
    can_send: bool,
    retry_required: bool,
}

impl Delivery {
    pub(crate) fn hide(&mut self) {
        self.can_send = false;
        self.hits.clear();
        self.send_hit = Rect::default();
    }

    pub(crate) fn new(payload: String, wake: Option<SyncSender<()>>) -> Self {
        let mut delivery = Self {
            payload,
            targets: Vec::new(),
            selected: 0,
            list: ListState::default(),
            loading: false,
            sending: false,
            error: String::new(),
            receiver: None,
            wake,
            hits: Vec::new(),
            send_hit: Rect::default(),
            can_send: false,
            retry_required: false,
        };
        delivery.discover();
        delivery
    }

    fn spawn(&mut self, job: impl FnOnce() -> Result<Update> + Send + 'static) {
        let (sender, receiver) = mpsc::channel();
        self.receiver = Some(receiver);
        let wake = self.wake.clone();
        thread::spawn(move || {
            let _ = sender.send(job());
            if let Some(wake) = wake {
                let _ = wake.try_send(());
            }
        });
    }

    fn discover(&mut self) {
        if self.receiver.is_some() {
            return;
        }
        self.hide();
        self.loading = true;
        self.error.clear();
        self.spawn(|| host::available_agents().map(Update::Targets));
    }

    fn send(&mut self) {
        if self.receiver.is_some() || !self.can_send || self.retry_required {
            return;
        }
        let Some(target) = self.targets.get(self.selected).cloned() else {
            return;
        };
        let text = self.payload.clone();
        self.sending = true;
        self.error.clear();
        self.spawn(move || {
            let outcome = host::send_selection(&target, &text)?;
            let label = format!("{} ({})", target.name, target.pane_id);
            Ok(Update::Sent(label, outcome))
        });
    }

    pub(crate) fn poll(&mut self) -> Progress {
        let Some(receiver) = &self.receiver else {
            return Progress::Idle;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Progress::Idle,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("Herdr worker stopped")),
        };
        let was_sending = self.sending;
        self.receiver = None;
        self.loading = false;
        self.sending = false;
        match result {
            Ok(Update::Targets(targets)) => {
                self.retry_required = false;
                self.selected = self
                    .targets
                    .get(self.selected)
                    .and_then(|previous| targets.iter().position(|t| t.pane_id == previous.pane_id))
                    .or_else(|| targets.iter().position(|t| t.group.current))
                    .unwrap_or(0);
                self.targets = targets;
            }
            Ok(Update::Sent(label, outcome)) => return Progress::Sent(label, outcome),
            Err(error) => {
                self.error = format!("{error:#}");
                self.retry_required |= was_sending;
            }
        }
        Progress::Changed
    }

    /// Sending is an external write: a second Enter never queues a duplicate.
    /// Closing the picker is allowed while discovering, before any write starts.
    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        if self.sending {
            return false;
        }
        let Some(code) = crate::keys::navigation_key(key) else {
            return false;
        };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => return true,
            KeyCode::Char('r') => self.discover(),
            KeyCode::Down => self.navigate(1),
            KeyCode::Up => self.navigate(-1),
            KeyCode::PageDown => self.navigate(self.hits.len().max(1) as isize),
            KeyCode::PageUp => self.navigate(-(self.hits.len().max(1) as isize)),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.targets.len().saturating_sub(1),
            KeyCode::Enter if key.kind == KeyEventKind::Press => self.send(),
            _ => (),
        }
        false
    }

    fn navigate(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.targets.len().saturating_sub(1));
    }

    pub(crate) fn mouse(&mut self, mouse: MouseEvent) {
        if self.sending {
            return;
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self.send_hit.contains((mouse.column, mouse.row).into()) {
                    self.send();
                } else if let Some((_, row)) = self
                    .hits
                    .iter()
                    .find(|(rect, _)| rect.contains((mouse.column, mouse.row).into()))
                {
                    self.selected = *row;
                }
            }
            MouseEventKind::ScrollDown => self.navigate(1),
            MouseEventKind::ScrollUp => self.navigate(-1),
            _ => (),
        }
    }

    pub(crate) fn render(&mut self, frame: &mut Frame, area: Rect) {
        self.hide();
        if area.height < 7 || area.width < 28 {
            frame.render_widget(Clear, area);
            frame.render_widget(
                Paragraph::new("Enlarge diff area to choose an agent. Esc cancels.")
                    .wrap(Wrap { trim: false }),
                area,
            );
            return;
        }
        let width = area.width.min(94);
        let message = if self.sending {
            "Pasting selection…"
        } else {
            self.error.as_str()
        };
        let notice_lines = message.width().div_ceil(usize::from(width - 2)).min(2);
        // Reserve two cells for the selection marker, including on headings.
        let tree = TargetRows::build(&self.targets, usize::from(width - 4));
        let height = area
            .height
            .min((tree.items.len() + 4 + notice_lines).clamp(7, 20) as u16);
        let popup = Rect::new(
            area.x + (area.width - width) / 2,
            area.bottom() - height,
            width,
            height,
        );
        let block = Block::bordered()
            .title("Send diff location")
            .border_style(ACCENT);
        let inner = block.inner(popup);
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);
        let [list, context, notice, footer] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(notice_lines as u16),
            Constraint::Length(1),
        ])
        .areas(inner);
        let target = self.targets.get(self.selected).filter(|_| !self.loading);
        if self.loading {
            frame.render_widget(Line::styled("Loading agents…", MUTED), list);
        } else if let Some(target) = target {
            self.list.select(Some(tree.positions[self.selected]));
            frame.render_stateful_widget(
                List::new(tree.items)
                    .scroll_padding(1)
                    .highlight_symbol("▌ ")
                    .highlight_style(NAVIGATION),
                list,
                &mut self.list,
            );
            let offset = self.list.offset();
            let visible = offset..offset + usize::from(list.height);
            for (index, position) in tree.positions.into_iter().enumerate() {
                if visible.contains(&position) {
                    let y = list.y + (position - offset) as u16;
                    self.hits.push((Rect::new(list.x, y, list.width, 1), index));
                }
            }
            let mut location = Line::styled(target.group.root_label.as_str(), MUTED);
            if let Some(worktree) = &target.group.worktree {
                location.push_span(Span::styled(" › ", GUIDE));
                location.push_span(Span::styled(worktree.as_str(), MUTED));
            }
            if target.input == AgentInput::Unavailable {
                // Put the input warning first so it remains visible in splits.
                location
                    .spans
                    .insert(0, Span::styled("Input not ready  ", WARNING));
            }
            frame.render_widget(location, context);
            self.can_send = !self.retry_required && !self.sending;
        } else if self.error.is_empty() {
            frame.render_widget(
                Line::styled("No agent panes. Press r to refresh.", MUTED),
                list,
            );
        }
        frame.render_widget(
            Paragraph::new(message)
                .wrap(Wrap { trim: false })
                .style(WARNING),
            notice,
        );
        let count = if target.is_some() {
            format!(" {}/{}", self.selected + 1, agent_count(self.targets.len()))
        } else {
            String::new()
        };
        let [action, hints, count_area] = Layout::horizontal([
            Constraint::Length(7),
            Constraint::Min(0),
            Constraint::Length(count.width() as u16),
        ])
        .areas(footer);
        frame.render_widget(
            Line::styled("[Send]", if self.can_send { ACCENT } else { MUTED }),
            action,
        );
        if self.can_send {
            self.send_hit = Rect::new(action.x, action.y, 6, action.height);
        }
        let shortcuts: &[&str] = match (self.can_send, hints.width) {
            (true, 32..) => &["Enter paste", "r refresh", "Esc back"],
            (true, 13..) => &["Enter", "r", "Esc"],
            (true, 9..) => &["↵", "r", "Esc"],
            (false, 19..) => &["r refresh", "Esc back"],
            _ => &["r", "Esc"],
        };
        frame.render_widget(
            Line::styled(shortcut_hint(shortcuts, hints.width), MUTED),
            hints,
        );
        frame.render_widget(Line::styled(count, ACCENT), count_area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn picker() -> Delivery {
        Delivery {
            payload: "selected diff".into(),
            targets: (1..=3)
                .map(|i| AgentPane {
                    pane_id: format!("w1:p{i}"),
                    name: format!("Agent {i}"),
                    kind: "codex".into(),
                    status: "idle".into(),
                    workspace_id: "w1".into(),
                    tab_id: "w1:t1".into(),
                    group: host::AgentGroup {
                        root_id: "w1".into(),
                        root_label: "Project".into(),
                        root_current: true,
                        worktree: None,
                        current: true,
                    },
                    input: AgentInput::Interactive,
                    identity: None,
                })
                .collect(),
            selected: 0,
            list: ListState::default(),
            loading: false,
            sending: false,
            error: String::new(),
            receiver: None,
            wake: None,
            hits: Vec::new(),
            send_hit: Rect::default(),
            can_send: false,
            retry_required: false,
        }
    }

    #[test]
    fn target_navigation_and_mouse_selection_do_not_write_until_send() {
        let mut picker = picker();
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal.draw(|f| picker.render(f, f.area())).unwrap();
        assert!(picker.can_send);
        picker.key(KeyEvent::from(KeyCode::Down));
        assert_eq!(picker.selected, 1);
        let rect = picker.hits[2].0;
        picker.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        assert_eq!(picker.selected, 2);
        assert!(picker.receiver.is_none());
        assert!(picker.key(KeyEvent::from(KeyCode::Esc)));
    }

    #[test]
    fn space_and_worktree_headings_are_skipped_even_after_scrolling() {
        let mut picker = picker();
        picker.targets[1].workspace_id = "linked".into();
        picker.targets[1].group.worktree = Some("Patch  fix".into());
        picker.targets[2].workspace_id = "other".into();
        picker.targets[2].group.root_id = "other".into();
        picker.targets[2].group.root_label = "Other".into();
        picker.targets[2].group.root_current = false;
        let mut terminal = Terminal::new(TestBackend::new(50, 11)).unwrap();
        terminal.draw(|f| picker.render(f, f.area())).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        for line in [
            "Project",
            "├─ ✓ Agent 1",
            "└─ Patch  fix",
            "   └─ ✓ Agent 2",
            "Other",
            "└─ ✓ Agent 3",
            "2 agents  Current",
            "1/3 agents",
        ] {
            assert!(screen.contains(line), "missing {line} in {screen}");
        }
        assert_eq!(picker.hits.len(), 3);
        picker.key(KeyCode::Char('j').into());
        terminal.draw(|f| picker.render(f, f.area())).unwrap();
        assert_eq!(picker.list.selected(), Some(3));

        terminal.backend_mut().resize(50, 8);
        picker.key(KeyCode::End.into());
        terminal.draw(|f| picker.render(f, f.area())).unwrap();
        assert_eq!(picker.list.selected(), Some(5));
        assert_eq!(picker.hits.len(), 2);
        let click = |row| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 3,
            row,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        let linked = picker.hits[0].0.y;
        let other = picker.hits[1].0.y;
        picker.mouse(click(other - 1)); // Other Space heading
        assert_eq!(picker.selected, 2);
        picker.mouse(click(linked));
        assert_eq!(picker.selected, 1);
        assert!(picker.receiver.is_none());
    }

    #[test]
    fn narrow_picker_preserves_agent_titles_status_glyphs_and_position() {
        let mut picker = picker();
        picker.targets[0].name = "Refresh the request pipeline and its description".into();
        picker.targets[0].status = "working".into();
        picker.targets[1].status = "blocked".into();
        picker.targets[2].input = AgentInput::Starting;
        let mut terminal = Terminal::new(TestBackend::new(28, 9)).unwrap();
        let mut draw = |picker: &mut Delivery| -> String {
            terminal.draw(|f| picker.render(f, f.area())).unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect()
        };
        let screen = draw(&mut picker);
        for visible in [
            "▌ ├─ ◐ Refresh",
            "◉ Agent 2",
            "◌ Agent 3",
            "Esc ",
            "1/3 agents",
        ] {
            assert!(screen.contains(visible), "missing {visible} in {screen}");
        }
        assert!(!screen.contains("Esc1/3 agents"));
        assert!(!screen.contains("w1:p1"));
        picker.key(KeyCode::Down.into());
        assert!(draw(&mut picker).contains("2/3 agents"));
        assert!(picker.can_send);
    }

    #[test]
    fn discovery_prefers_current_space_then_keeps_the_chosen_pane_on_refresh() {
        let mut picker = picker();
        let mut targets = std::mem::take(&mut picker.targets);
        targets[0].group.current = false;
        let load = |picker: &mut Delivery, targets| {
            let (sender, receiver) = mpsc::channel();
            picker.receiver = Some(receiver);
            sender.send(Ok(Update::Targets(targets))).unwrap();
            assert!(matches!(picker.poll(), Progress::Changed));
        };
        load(&mut picker, targets.clone());
        assert_eq!(picker.selected, 1);
        picker.key(KeyCode::Home.into());
        targets.rotate_left(1);
        load(&mut picker, targets);
        assert_eq!(picker.selected, 2);
        assert_eq!(picker.targets[picker.selected].pane_id, "w1:p1");
    }

    #[test]
    fn loading_can_cancel_and_inflight_delivery_never_queues_a_second_write() {
        let mut picker = picker();
        let (sender, receiver) = mpsc::channel();
        picker.receiver = Some(receiver);
        picker.loading = true;
        assert!(picker.key(KeyEvent::from(KeyCode::Esc)));
        picker.loading = false;
        picker.sending = true;
        assert!(!picker.key(KeyEvent::from(KeyCode::Enter)));
        assert!(!picker.key(KeyEvent::from(KeyCode::Esc)));
        sender
            .send(Err(anyhow::anyhow!(
                "Delivery unconfirmed; inspect target input"
            )))
            .ok()
            .unwrap();
        assert!(matches!(picker.poll(), Progress::Changed));
        assert!(!picker.sending);
        assert!(picker.error.contains("unconfirmed"));
        assert_eq!(picker.payload, "selected diff");
        assert!(picker.receiver.is_none());
        assert!(matches!(picker.poll(), Progress::Idle));
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal.draw(|f| picker.render(f, f.area())).unwrap();
        picker.key(KeyEvent::from(KeyCode::Enter));
        assert!(
            picker.receiver.is_none(),
            "unconfirmed writes require an explicit reload before retry"
        );
    }

    #[test]
    fn an_unreadable_picker_cannot_send_to_an_invisible_target() {
        let mut picker = picker();
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal.draw(|f| picker.render(f, f.area())).unwrap();
        assert!(picker.can_send);
        picker.hide();
        picker.key(KeyEvent::from(KeyCode::Enter));
        assert!(picker.receiver.is_none());
        terminal.backend_mut().resize(25, 6);
        terminal.draw(|f| picker.render(f, f.area())).unwrap();
        assert!(!picker.can_send);
        picker.key(KeyEvent::from(KeyCode::Enter));
        assert!(picker.receiver.is_none());
    }
}
