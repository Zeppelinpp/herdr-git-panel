//! Target selection and asynchronous delivery of one immutable diff selection.
use crate::{
    graph::truncate,
    host::{self, AgentPane, SelectionDelivery},
    theme::NAVIGATION,
};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};
use std::{
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
};
use unicode_width::UnicodeWidthStr;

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
            rows.items.push(ListItem::new(Span::styled(
                root[0].group.root_label.clone(),
                Style::new().fg(Color::Magenta).bold(),
            )));
            let mut spaces = root
                .chunk_by(|a, b| a.workspace_id == b.workspace_id)
                .peekable();
            while let Some(space) = spaces.next() {
                let last_space = spaces.peek().is_none();
                let indent = if let Some(label) = &space[0].group.worktree {
                    let branch = if last_space { "└─ " } else { "├─ " };
                    rows.items.push(ListItem::new(Span::styled(
                        format!("{branch}{label}"),
                        Style::new().fg(Color::Cyan).bold(),
                    )));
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
                    let prefix = format!("{indent}{branch}");
                    let detail = format!("  {} {}  {}", target.kind, target.status, target.pane_id)
                        .replace(char::is_control, " ");
                    let title = truncate(
                        &target.name,
                        width.saturating_sub(prefix.width() + detail.width()),
                    );
                    rows.positions.push(rows.items.len());
                    rows.items.push(ListItem::new(Line::from(vec![
                        Span::styled(prefix, Style::new().fg(Color::DarkGray)),
                        Span::raw(title),
                        Span::styled(detail, Style::new().fg(Color::Gray)),
                    ])));
                }
            }
        }
        rows
    }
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
            KeyCode::Down => {
                self.selected = self
                    .selected
                    .saturating_add(1)
                    .min(self.targets.len().saturating_sub(1))
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.targets.len().saturating_sub(1),
            KeyCode::Enter => self.send(),
            _ => (),
        }
        false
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
            MouseEventKind::ScrollDown => {
                self.selected = self
                    .selected
                    .saturating_add(1)
                    .min(self.targets.len().saturating_sub(1))
            }
            MouseEventKind::ScrollUp => self.selected = self.selected.saturating_sub(1),
            _ => (),
        }
    }

    pub(crate) fn render(&mut self, frame: &mut Frame, area: Rect) {
        self.hide();
        if area.height < 8 || area.width < 35 {
            frame.render_widget(Clear, area);
            frame.render_widget(
                Paragraph::new("Enlarge diff area to choose an agent. Esc cancels.")
                    .wrap(Wrap { trim: false }),
                area,
            );
            return;
        }
        let width = area.width.min(90);
        let tree = TargetRows::build(&self.targets, usize::from(width - 2));
        let height = area.height.min((tree.items.len() + 5).clamp(7, 20) as u16);
        let popup = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let block = Block::bordered()
            .title("Paste diff location to agent")
            .border_style(Style::new().fg(Color::Blue));
        let inner = block.inner(popup);
        frame.render_widget(Clear, popup);
        frame.render_widget(block, popup);
        let rows = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(2),
            Constraint::Length(1),
        ])
        .split(inner);
        if self.loading {
            frame.render_widget(Paragraph::new("Loading available agents…"), rows[0]);
        } else if self.targets.is_empty() {
            frame.render_widget(
                Paragraph::new("No available agent panes. Press r to refresh.")
                    .wrap(Wrap { trim: false }),
                rows[0],
            );
        } else {
            self.can_send = !self.retry_required;
            self.list.select(Some(tree.positions[self.selected]));
            frame.render_stateful_widget(
                List::new(tree.items)
                    .scroll_padding(2)
                    .highlight_style(NAVIGATION),
                rows[0],
                &mut self.list,
            );
            let offset = self.list.offset();
            let visible = offset..offset + usize::from(rows[0].height);
            for (index, position) in tree.positions.into_iter().enumerate() {
                if visible.contains(&position) {
                    let y = rows[0].y + (position - offset) as u16;
                    self.hits
                        .push((Rect::new(rows[0].x, y, rows[0].width, 1), index));
                }
            }
        }
        let message = if self.sending {
            "Pasting selection…"
        } else {
            self.error.as_str()
        };
        frame.render_widget(
            Paragraph::new(message)
                .wrap(Wrap { trim: false })
                .style(Style::new().fg(Color::Yellow)),
            rows[1],
        );
        let hint = if self.retry_required {
            "Inspect target input · r reload before retry · Esc cancel"
        } else {
            "[Send]  Enter paste · r refresh · Esc cancel"
        };
        frame.render_widget(
            Paragraph::new(hint).style(Style::new().fg(Color::Blue)),
            rows[2],
        );
        if self.can_send && !self.sending && !self.loading && !self.targets.is_empty() {
            self.send_hit = Rect::new(rows[2].x, rows[2].y, rows[2].width.min(6), rows[2].height);
        }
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
                        worktree: None,
                        current: true,
                    },
                    terminal_id: format!("term{i}"),
                    revision: 1,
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
            "├─ Agent 1",
            "└─ Patch  fix",
            "   └─ Agent 2",
            "Other",
            "└─ Agent 3",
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
        picker.mouse(click(2)); // Other Space heading
        assert_eq!(picker.selected, 2);
        picker.mouse(click(1)); // Agent in the linked worktree
        assert_eq!(picker.selected, 1);
        assert!(picker.receiver.is_none());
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
