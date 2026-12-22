//! Read-only MR browsing. Each worktree/remote/branch owns its receivers, so
//! replies from an old checkout cannot populate a new checkout's panel.
mod detail;
mod markdown;
mod picker;

use self::{
    detail::Detail,
    picker::{Mode, Picker},
};
use super::branch_picker::{BranchMode, BranchPicker};

use crate::{
    forge::{self, Request, State},
    git::{Repo, Snapshot},
    host::{Config, DiffPopup},
    preview::ReviewFile,
    theme::{shortcut_hint, NAVIGATION},
};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, List, ListState, Paragraph, Wrap},
    Frame,
};
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};

const BRANCH_MAX_AGE: Duration = Duration::from_secs(60);
const BRANCH_RETRY_DELAY: Duration = Duration::from_secs(5);
const REVIEW_KEY: &str = "Shift+D";
const ACCENT: Style = Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD);
const MUTED: Style = Style::new().fg(Color::Gray);

#[derive(Clone)]
struct Client {
    repo: Repo,
    remote: String,
    hosts: HashMap<String, String>,
    wake: SyncSender<()>,
}

enum Load<T> {
    Idle,
    Loading(Receiver<Result<T>>),
    Ready(T),
    Failed(String),
}

impl Client {
    fn query<T: Send + 'static>(
        &self,
        read: impl FnOnce(&Self) -> Result<T> + Send + 'static,
    ) -> Load<T> {
        let client = self.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let result = read(&client);
            if tx.send(result).is_ok() {
                let _ = client.wake.try_send(());
            }
        });
        Load::Loading(rx)
    }

    fn list(&self, branch: Option<String>, target: Option<String>) -> Load<Vec<Request>> {
        if branch.as_deref() == Some("") {
            return Load::Ready(Vec::new());
        }
        self.query(move |c| {
            forge::list(
                &c.repo,
                &c.remote,
                &c.hosts,
                branch.as_deref(),
                target.as_deref(),
            )
        })
    }
}

impl<T> Load<T> {
    fn poll(&mut self) -> bool {
        let Self::Loading(rx) = self else {
            return false;
        };
        *self = match rx.try_recv() {
            Ok(Ok(data)) => Self::Ready(data),
            Ok(Err(error)) => Self::Failed(error.to_string()),
            Err(mpsc::TryRecvError::Disconnected) => Self::Failed("Request worker stopped".into()),
            Err(mpsc::TryRecvError::Empty) => return false,
        };
        true
    }
}

enum Overlay {
    Target(Box<BranchPicker>),
    Search(Box<Picker>, Option<Box<Detail>>),
    Detail(Box<Detail>),
}

struct Filtered {
    target: String,
    data: Load<Vec<Request>>,
}

pub(crate) struct Manager {
    client: Client,
    nerd_font: bool,
    branch: String,
    associated: Load<Vec<Request>>,
    branch_checked: Instant,
    retry_available: bool,
    recent: Load<Vec<Request>>,
    branch_only: bool,
    branches: Vec<String>,
    filtered: Option<Filtered>,
    target_area: Rect,
    selection: ListState,
    list_area: Rect,
    overlay: Option<Overlay>,
    review: Load<DiffPopup>,
}

impl Manager {
    pub(crate) fn remote<'a>(snapshot: &'a Snapshot, cfg: &Config) -> Option<&'a str> {
        snapshot
            .push
            .as_ref()
            .map(|(name, _)| name)
            .or_else(|| {
                snapshot
                    .remotes
                    .iter()
                    .find(|name| *name == &cfg.default_remote)
            })
            .or_else(|| snapshot.remotes.first())
            .map(String::as_str)
    }

    pub(crate) fn new(
        repo: &Repo,
        remote: &str,
        branch: &str,
        cfg: &Config,
        wake: SyncSender<()>,
    ) -> Self {
        let client = Client {
            repo: repo.clone(),
            remote: remote.into(),
            hosts: cfg.hosts.clone(),
            wake,
        };
        Self {
            associated: client.list(Some(branch.into()), None),
            branch_checked: Instant::now(),
            retry_available: true,
            client,
            nerd_font: cfg.nerd_font,
            branch: branch.into(),
            recent: Load::Idle,
            branches: Vec::new(),
            filtered: None,
            target_area: Rect::default(),
            branch_only: false,
            selection: ListState::default(),
            list_area: Rect::default(),
            overlay: None,
            review: Load::Idle,
        }
    }

    pub(crate) fn matches(&self, remote: &str, branch: &str) -> bool {
        self.client.remote == remote && self.branch == branch
    }

    pub(crate) fn after_creation(&mut self) {
        // A query started before creation cannot reliably include the new MR.
        self.associated = Load::Idle;
        self.refresh_branch();
        self.recent = Load::Idle;
        if let Some(filter) = &mut self.filtered {
            filter.data = Load::Idle;
        }
    }

    pub(crate) fn refresh_branch(&mut self) {
        if !matches!(self.associated, Load::Loading(_)) {
            self.associated = self.client.list(Some(self.branch.clone()), None);
            self.retry_available = true;
        }
    }

    pub(crate) fn retry_wait(&self) -> Option<Duration> {
        (self.retry_available && matches!(self.associated, Load::Failed(_)))
            .then(|| BRANCH_RETRY_DELAY.saturating_sub(self.branch_checked.elapsed()))
    }

    pub(crate) fn update_branches(&mut self, snapshot: &Snapshot) {
        // Target branch names are relative to the selected forge remote.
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
                Some(r) if r == &self.client.remote => {
                    branches.push(name[r.len() + 1..].to_owned())
                }
                Some(_) => (),
                None => branches.push(name.clone()),
            }
        }
        self.branches = branches;
    }

    pub(crate) fn has_overlay(&self) -> bool {
        self.overlay.is_some() || !matches!(self.review, Load::Idle)
    }

    fn start_review(&mut self) {
        let selected = match &self.overlay {
            Some(Overlay::Detail(detail)) => {
                let Some(item) = detail.request() else { return };
                item
            }
            None => {
                let Load::Ready(items) = self.current() else {
                    return;
                };
                let Some(item) = items.get(self.selection.selected().unwrap_or(0)) else {
                    return;
                };
                item
            }
            _ => return,
        };
        let reference = selected.reference.clone();
        let number = selected.number;
        self.review = self.client.query(move |c| {
            let changes = forge::diff::files(&c.repo, &c.remote, &c.hosts, number)?;
            let files = changes
                .into_iter()
                .map(|file| ReviewFile::remote(reference.clone(), file))
                .collect();
            Ok(DiffPopup {
                initial: None,
                repo: c.repo.path.clone(),
                files,
                selected: 0,
                focus_files: true,
            })
        });
    }

    pub(crate) fn take_review(&mut self) -> Option<DiffPopup> {
        if !matches!(self.review, Load::Ready(_)) {
            return None;
        }
        let Load::Ready(popup) = std::mem::replace(&mut self.review, Load::Idle) else {
            unreachable!()
        };
        Some(popup)
    }

    pub(crate) fn review_failed(&mut self, message: String) {
        self.review = Load::Failed(message);
    }

    pub(crate) fn open(&mut self) {
        if self.branch_checked.elapsed() >= BRANCH_MAX_AGE
            || matches!(self.associated, Load::Failed(_))
        {
            self.refresh_branch();
        }
        self.ensure_loaded();
    }

    pub(crate) fn ensure_loaded(&mut self) {
        if matches!(self.recent, Load::Idle) {
            self.recent = self.client.list(None, None);
        }
        if matches!(self.current(), Load::Idle) {
            self.refresh_list();
        }
    }

    fn open_target(&mut self) {
        let mut branches = self.branches.clone();
        for data in [&self.recent, &self.associated, self.current()] {
            if let Load::Ready(items) = data {
                branches.extend(items.iter().map(|item| item.target.clone()));
            }
        }
        if let Some(filter) = &self.filtered {
            branches.push(filter.target.clone());
        }
        self.overlay = Some(Overlay::Target(Box::new(BranchPicker::new(
            BranchMode::Target,
            branches,
        ))));
    }

    fn set_target(&mut self, target: String) {
        self.overlay = None;
        self.selection = ListState::default();
        // Replacing the receiver drops replies from superseded filters. Keep the
        // unfiltered branch data separate for the Commit page's status icons.
        self.filtered = (!target.is_empty()).then(|| {
            let source = self.branch_only.then(|| self.branch.clone());
            let data = self.client.list(source, Some(target.clone()));
            Filtered { target, data }
        });
    }

    fn refresh_list(&mut self) {
        if matches!(self.current(), Load::Loading(_)) {
            return;
        }
        if let Some(filtered) = &mut self.filtered {
            let source = self.branch_only.then(|| self.branch.clone());
            filtered.data = self.client.list(source, Some(filtered.target.clone()));
        } else if !self.branch_only {
            self.recent = self.client.list(None, None);
        }
    }

    fn detail(&mut self, number: u64) {
        if let Some(Overlay::Search(_, Some(detail))) = &self.overlay {
            if detail.number == number {
                self.close_search();
                return;
            }
        }
        self.overlay = Some(Overlay::Detail(Box::new(Detail::new(&self.client, number))));
    }

    fn open_search(&mut self, mode: Mode) {
        let back = match self.overlay.take() {
            Some(Overlay::Detail(detail)) => Some(detail),
            _ => None,
        };
        self.overlay = Some(Overlay::Search(Box::new(Picker::new(mode)), back));
        self.update_search();
    }

    fn close_search(&mut self) {
        if let Some(Overlay::Search(_, back)) = self.overlay.take() {
            self.overlay = back.map(Overlay::Detail);
        }
    }

    fn update_search(&mut self) {
        if !matches!(self.overlay, Some(Overlay::Search(..))) {
            return;
        }
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        let mut loading = false;
        for load in [&self.recent, &self.associated]
            .into_iter()
            .chain(self.filtered.iter().map(|f| &f.data))
        {
            match load {
                Load::Ready(items) => candidates.extend(
                    items
                        .iter()
                        .filter(|request| seen.insert(request.number))
                        .cloned(),
                ),
                Load::Loading(_) => loading = true,
                _ => (),
            }
        }
        if let Some(Overlay::Search(picker, back)) = &mut self.overlay {
            if let Some(request) = back.as_ref().and_then(|detail| detail.request()) {
                if let Some(cached) = candidates
                    .iter_mut()
                    .find(|item| item.number == request.number)
                {
                    *cached = request.clone();
                } else {
                    candidates.push(request.clone());
                }
            }
            picker.update(candidates, loading);
        }
    }

    pub(crate) fn poll(&mut self) -> bool {
        let mut changed = self.review.poll();
        let branch_changed = self.associated.poll();
        if branch_changed {
            self.branch_checked = Instant::now();
        }
        let recent_changed = self.recent.poll();
        let filter_changed = self.filtered.as_mut().is_some_and(|f| f.data.poll());
        changed |= branch_changed || recent_changed || filter_changed;

        // Either response can arrive first. A branch hit is evidence to retry,
        // never a replacement for the summary across all targets.
        let check_filter = filter_changed || (branch_changed && self.retry_available);
        if self.retry_wait() == Some(Duration::ZERO)
            || (check_filter && self.filter_found_missing_branch())
        {
            self.refresh_branch();
            self.retry_available = false;
            changed = true;
        }
        let detail_changed = match &mut self.overlay {
            Some(Overlay::Detail(detail) | Overlay::Search(_, Some(detail))) => detail.poll(),
            _ => false,
        };
        if branch_changed || recent_changed || filter_changed || detail_changed {
            self.update_search();
        }
        changed || detail_changed
    }

    fn filter_found_missing_branch(&self) -> bool {
        self.branch_only
            && self.filtered.is_some()
            && matches!(self.current(), Load::Ready(items) if !items.is_empty())
            && (matches!(&self.associated, Load::Ready(items) if items.is_empty())
                || matches!(self.associated, Load::Failed(_)))
    }

    fn current(&self) -> &Load<Vec<Request>> {
        if let Some(filtered) = &self.filtered {
            &filtered.data
        } else if self.branch_only {
            &self.associated
        } else {
            &self.recent
        }
    }

    fn selected(&self) -> Option<u64> {
        let Load::Ready(items) = self.current() else {
            return None;
        };
        items
            .get(self.selection.selected().unwrap_or(0))
            .map(|item| item.number)
    }

    fn navigate(&mut self, delta: isize) {
        let Load::Ready(items) = self.current() else {
            return;
        };
        let last = items.len().saturating_sub(1);
        let index = self
            .selection
            .selected()
            .unwrap_or(0)
            .saturating_add_signed(delta);
        self.selection.select(Some(index.min(last)));
    }

    pub(crate) fn paste(&mut self, value: &str) {
        if let Some(Overlay::Target(picker)) = &mut self.overlay {
            picker.paste(value);
        } else if let Some(Overlay::Search(picker, _)) = &mut self.overlay {
            picker.paste(value);
        }
    }

    /// Escape dismisses the topmost layer first. Only the list closes the manager.
    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        let navigation = crate::keys::navigation_key(key);
        if !matches!(self.review, Load::Idle) {
            if matches!(navigation, Some(KeyCode::Esc | KeyCode::Char('q'))) {
                self.review = Load::Idle;
            }
            return false;
        }
        if let Some(Overlay::Search(picker, _)) = &mut self.overlay {
            if navigation == Some(KeyCode::Esc) {
                self.close_search();
            } else if let Some(number) = picker.key(key) {
                self.detail(number);
            }
            return false;
        }
        if !matches!(self.overlay, Some(Overlay::Target(_)))
            && crate::keys::key_matches(key, REVIEW_KEY)
        {
            self.start_review();
            return false;
        }
        let code = if matches!(self.overlay, Some(Overlay::Target(_))) {
            key.code
        } else if let Some(code) = navigation {
            code
        } else {
            return false;
        };
        if code == KeyCode::Esc
            || (code == KeyCode::Char('q') && !matches!(self.overlay, Some(Overlay::Target(_))))
        {
            return self.overlay.take().is_none();
        }
        match &mut self.overlay {
            Some(Overlay::Target(picker)) => {
                if let Some(target) = picker.key(key) {
                    self.set_target(target);
                }
            }
            Some(Overlay::Search(..)) => unreachable!(),
            Some(Overlay::Detail(detail)) => match code {
                KeyCode::Char('g') => self.open_search(Mode::Jump),
                KeyCode::Char('/') => self.open_search(Mode::Search),
                _ => detail.key(code, &self.client),
            },
            None => match code {
                KeyCode::Tab | KeyCode::BackTab => {
                    self.branch_only = !self.branch_only;
                    self.selection = ListState::default();
                    if let Some(filter) = &self.filtered {
                        self.set_target(filter.target.clone());
                    }
                }
                KeyCode::Char('t') => self.open_target(),
                KeyCode::Char('x') => self.set_target(String::new()),
                KeyCode::Char('r') => {
                    self.refresh_branch();
                    self.refresh_list();
                }
                KeyCode::Char('g') => self.open_search(Mode::Jump),
                KeyCode::Char('/') => self.open_search(Mode::Search),
                KeyCode::Enter => {
                    if let Some(number) = self.selected() {
                        self.detail(number);
                    }
                }
                KeyCode::Down => self.navigate(1),
                KeyCode::Up => self.navigate(-1),
                KeyCode::PageDown => self.navigate(self.list_area.height as isize),
                KeyCode::PageUp => self.navigate(-(self.list_area.height as isize)),
                _ => (),
            },
        }
        false
    }

    pub(crate) fn mouse(&mut self, mouse: MouseEvent) {
        if !matches!(self.review, Load::Idle) {
            return;
        }
        if let Some(Overlay::Target(picker)) = &mut self.overlay {
            if let Some(target) = picker.mouse(mouse) {
                self.set_target(target);
            }
            return;
        }
        if let Some(Overlay::Search(picker, _)) = &mut self.overlay {
            if let Some(number) = picker.mouse(mouse) {
                self.detail(number);
            }
            return;
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left)
                if self.overlay.is_none()
                    && self.target_area.contains((mouse.column, mouse.row).into()) =>
            {
                self.open_target();
            }
            MouseEventKind::ScrollDown => {
                self.key(KeyCode::Down.into());
            }
            MouseEventKind::ScrollUp => {
                self.key(KeyCode::Up.into());
            }
            MouseEventKind::Down(MouseButton::Left)
                if self.overlay.is_none()
                    && self.list_area.contains((mouse.column, mouse.row).into()) =>
            {
                let index = self.selection.offset() + usize::from(mouse.row - self.list_area.y);
                if let Load::Ready(items) = self.current() {
                    if let Some(item) = items.get(index) {
                        let number = item.number;
                        self.selection.select(Some(index));
                        self.detail(number);
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(Overlay::Detail(detail)) = &mut self.overlay {
                    detail.click(mouse.column, mouse.row, &self.client);
                }
            }
            _ => (),
        }
    }

    pub(crate) fn branch_status(&self) -> Line<'static> {
        let mut line = Line::default();
        if let Load::Ready(items) = &self.associated {
            for request in items.iter().take(3) {
                let (icon, _, color) = state_label(request.state, self.nerd_font);
                line.push_span(Span::styled(
                    format!("  {icon} {}", request.reference),
                    Style::new().fg(color),
                ));
            }
        }
        line
    }

    pub(crate) fn render(&mut self, frame: &mut Frame, area: Rect) {
        frame.render_widget(Clear, area);
        let block = Block::bordered()
            .title(format!("MRs · {}", self.client.remote))
            .border_style(ACCENT);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [tabs, target, list, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        let tab = |text, active| Span::styled(text, if active { NAVIGATION } else { MUTED });
        frame.render_widget(
            Line::from(vec![
                tab(" Recent ".to_string(), !self.branch_only),
                tab(format!(" Branch: {} ", self.branch), self.branch_only),
            ]),
            tabs,
        );
        self.target_area = target;
        let target_name = self
            .filtered
            .as_ref()
            .map_or("All branches", |filter| filter.target.as_str());
        frame.render_widget(
            Line::from(vec![
                Span::styled("t Target: ", ACCENT),
                Span::raw(target_name),
                Span::styled(
                    if self.filtered.is_some() {
                        " ▾  x clear"
                    } else {
                        " ▾"
                    },
                    MUTED,
                ),
            ]),
            target,
        );
        self.list_area = list;
        let mut selection = std::mem::take(&mut self.selection);
        match self.current() {
            Load::Idle | Load::Loading(_) => {
                frame.render_widget(Paragraph::new("Loading requests…"), list)
            }
            Load::Failed(error) => frame.render_widget(
                Paragraph::new(error.as_str())
                    .wrap(Wrap { trim: false })
                    .style(Style::new().fg(Color::Yellow)),
                list,
            ),
            Load::Ready(items) if items.is_empty() => {
                frame.render_widget(Paragraph::new("No requests in this view"), list)
            }
            Load::Ready(items) => {
                selection.select(Some(selection.selected().unwrap_or(0).min(items.len() - 1)));
                frame.render_stateful_widget(
                    List::new(items.iter().map(|request| {
                        let mut line = summary(request, self.nerd_font);
                        if self.filtered.is_none() {
                            line.push_span(Span::styled(format!(" → {}", request.target), MUTED));
                        }
                        line
                    }))
                    .highlight_style(NAVIGATION),
                    list,
                    &mut selection,
                );
            }
        }
        self.selection = selection;
        frame.render_widget(
            Line::styled(
                shortcut_hint(
                    &[
                        "g goto",
                        "/ search",
                        &format!("{REVIEW_KEY} diff"),
                        "Enter details",
                        "j/k move",
                        "Tab scope",
                        "r refresh",
                        "Esc commit",
                    ],
                    footer.width,
                ),
                MUTED,
            ),
            footer,
        );
        match &mut self.overlay {
            Some(Overlay::Target(picker)) => {
                let target = self
                    .filtered
                    .as_ref()
                    .map_or("", |filter| filter.target.as_str());
                picker.render(frame, area, target);
            }
            Some(Overlay::Search(picker, back)) => {
                if let Some(detail) = back {
                    detail.render(frame, area, self.nerd_font);
                }
                picker.render(frame, area);
            }
            Some(Overlay::Detail(detail)) => detail.render(frame, area, self.nerd_font),
            None => (),
        }
        let notice = match &self.review {
            Load::Loading(_) => "Loading MR diff…",
            Load::Failed(error) => error,
            _ => return,
        };
        let bounds = super::dialog_area(area, 68, 8);
        let block = Block::bordered()
            .title("Review changes")
            .title_bottom("Esc back")
            .border_style(ACCENT);
        frame.render_widget(Clear, bounds);
        frame.render_widget(
            Paragraph::new(notice)
                .block(block)
                .wrap(Wrap { trim: false }),
            bounds,
        );
    }
}

fn state_label(state: State, nerd_font: bool) -> (&'static str, &'static str, Color) {
    // Nerd Fonts Octicons: git-pull-request, git-merge, git-pull-request-closed.
    let (plain, octicon, label, color) = match state {
        State::Open => ("●", "\u{f407}", "Open  ", Color::Green),
        State::Merged => ("✓", "\u{f419}", "Merged", Color::Magenta),
        State::Closed => ("×", "\u{f4dc}", "Closed", Color::Red),
    };
    (if nerd_font { octicon } else { plain }, label, color)
}

fn summary(request: &Request, nerd_font: bool) -> Line<'_> {
    let (icon, label, color) = state_label(request.state, nerd_font);
    Line::from(vec![
        Span::styled(format!("{icon} {label}"), Style::new().fg(color)),
        Span::styled(format!(" {} ", request.reference), MUTED),
        Span::raw(&request.title),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn item(number: u64, state: State) -> Request {
        Request {
            number,
            reference: format!("!{number}"),
            title: format!("Change {number}"),
            state,
            author: "alex".into(),
            source: "topic".into(),
            target: "main".into(),
            url: format!("https://gitlab.com/org/project/-/merge_requests/{number}"),
            description: "First paragraph\n\n".repeat(50) + "Last paragraph",
        }
    }

    fn branch_manager(root: &std::path::Path) -> Manager {
        let repo = Repo { path: root.into() };
        let (wake, _) = mpsc::sync_channel(1);
        let mut manager = Manager::new(&repo, "origin", "", &Config::default(), wake);
        manager.branch = "topic".into();
        manager.branch_only = true;
        manager.recent = Load::Ready(Vec::new());
        manager
    }

    #[test]
    fn nerd_font_icons_preserve_the_width_of_the_three_request_header() {
        let root = tempfile::tempdir().unwrap();
        let mut manager = branch_manager(root.path());
        manager.associated = Load::Ready(vec![
            item(14, State::Closed),
            item(13, State::Merged),
            item(12, State::Open),
        ]);
        let plain = manager.branch_status();
        manager.nerd_font = true;
        let icons = manager.branch_status();
        assert_eq!(icons.width(), plain.width());
        assert_eq!(
            icons.to_string(),
            "  \u{f4dc} !14  \u{f419} !13  \u{f407} !12"
        );
    }

    #[test]
    fn filtered_branch_hit_repairs_a_missing_summary_without_copying_the_filter() {
        let root = tempfile::tempdir().unwrap();
        for missing in [Load::Ready(Vec::new()), Load::Failed("offline".into())] {
            let mut manager = branch_manager(root.path());
            manager.associated = missing;
            let (tx, rx) = mpsc::channel();
            manager.filtered = Some(Filtered {
                target: "main".into(),
                data: Load::Loading(rx),
            });
            tx.send(Ok(vec![item(12, State::Merged)])).unwrap();
            assert!(manager.poll());
            assert_eq!(manager.selected(), Some(12));
            assert!(matches!(manager.associated, Load::Loading(_)));
            // The unfiltered response can also include requests to other targets.
            let mut other = item(13, State::Open);
            other.target = "release".into();
            manager.associated = Load::Ready(vec![other, item(12, State::Merged)]);
            assert_eq!(manager.branch_status().to_string(), "  ● !13  ✓ !12");
            assert_eq!(manager.selected(), Some(12));
        }
    }

    #[test]
    fn slow_empty_summary_after_a_filter_hit_only_retries_once() {
        let root = tempfile::tempdir().unwrap();
        let mut manager = branch_manager(root.path());
        manager.filtered = Some(Filtered {
            target: "main".into(),
            data: Load::Ready(vec![item(12, State::Merged)]),
        });
        for attempt in 0..2 {
            let (tx, rx) = mpsc::channel();
            manager.associated = Load::Loading(rx);
            tx.send(Ok(Vec::new())).unwrap();
            assert!(manager.poll());
            assert_eq!(matches!(manager.associated, Load::Loading(_)), attempt == 0);
        }
        assert_eq!(manager.retry_wait(), None);
    }

    #[test]
    fn opening_mrs_rechecks_stale_results_but_local_updates_do_not() {
        let root = tempfile::tempdir().unwrap();
        let mut manager = branch_manager(root.path());
        manager.open();
        assert!(matches!(manager.associated, Load::Ready(_)));
        manager.branch_checked -= BRANCH_MAX_AGE;
        manager.ensure_loaded();
        assert!(matches!(manager.associated, Load::Ready(_)));
        manager.open();
        assert!(matches!(manager.associated, Load::Loading(_)));
    }

    #[test]
    fn failed_branch_query_retries_once_without_recurring_polling() {
        let root = tempfile::tempdir().unwrap();
        let mut manager = branch_manager(root.path());
        manager.associated = Load::Failed("offline".into());
        assert!(manager.retry_wait().is_some());
        manager.branch_checked -= BRANCH_RETRY_DELAY;
        assert!(manager.poll());
        assert!(matches!(manager.associated, Load::Loading(_)));
        manager.associated = Load::Failed("still offline".into());
        assert_eq!(manager.retry_wait(), None);
        assert!(!manager.poll());
        manager.key(KeyCode::Char('r').into());
        assert!(matches!(manager.associated, Load::Loading(_)));
    }

    #[test]
    fn list_refresh_also_reloads_the_branch_summary_in_every_scope() {
        let root = tempfile::tempdir().unwrap();
        for branch_only in [false, true] {
            for filtered in [false, true] {
                let mut manager = branch_manager(root.path());
                manager.branch_only = branch_only;
                manager.filtered = filtered.then(|| Filtered {
                    target: "main".into(),
                    data: Load::Ready(vec![item(12, State::Merged)]),
                });
                manager.key(KeyCode::Char('r').into());
                assert!(matches!(manager.current(), Load::Loading(_)));
                assert!(matches!(manager.associated, Load::Loading(_)));
            }
        }
    }

    #[test]
    fn target_filter_handles_unfetched_names_scope_switches_and_reset() {
        let root = tempfile::tempdir().unwrap();
        let repo = Repo {
            path: root.path().to_owned(),
        };
        let (wake, _rx) = mpsc::sync_channel(1);
        let mut manager = Manager::new(&repo, "origin", "", &Config::default(), wake);
        manager.branch = "topic".into();
        manager.branches = vec!["main".into(), "release/a".into()];
        manager.recent = Load::Ready(vec![item(23, State::Open)]);
        manager.associated = Load::Ready(vec![item(22, State::Merged)]);
        manager.key(KeyCode::Char('t').into());
        manager.paste("rele");
        manager.key(KeyCode::Enter.into());
        assert_eq!(manager.filtered.as_ref().unwrap().target, "release/a");
        assert!(manager.selected().is_none());
        manager.key(KeyCode::Tab.into());
        assert_eq!(manager.filtered.as_ref().unwrap().target, "release/a");
        manager.key(KeyCode::Char('t').into());
        for ch in "qa/12m".chars() {
            manager.key(KeyCode::Char(ch).into());
        }
        manager.key(KeyCode::Enter.into());
        assert_eq!(manager.filtered.as_ref().unwrap().target, "qa/12m");
        manager.key(KeyCode::Char('t').into());
        manager.key(KeyCode::Esc.into());
        manager.open();
        assert_eq!(manager.filtered.as_ref().unwrap().target, "qa/12m");
        manager.key(KeyCode::Char('x').into());
        assert_eq!(manager.selected(), Some(22));
        manager.key(KeyCode::Tab.into());
        assert_eq!(manager.selected(), Some(23));
    }

    #[test]
    fn slash_search_updates_the_bottom_prompt_and_opens_a_description_match() {
        let root = tempfile::tempdir().unwrap();
        let mut manager = branch_manager(root.path());
        let mut first = item(12, State::Open);
        first.title = "Quartz indexing".into();
        first.description = "Retries keep the queue intact".into();
        let mut second = item(13, State::Open);
        second.title = "Quartz metrics".into();
        second.description = "Shows v0 counters".into();
        let (tx, rx) = mpsc::channel();
        manager.recent = Load::Loading(rx);
        manager.associated = Load::Ready(vec![first.clone()]);

        let mut terminal = Terminal::new(TestBackend::new(56, 20)).unwrap();
        let mut draw = |manager: &mut Manager| -> Vec<String> {
            terminal
                .draw(|frame| manager.render(frame, frame.area()))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .chunks(56)
                .map(|row| row.iter().map(|cell| cell.symbol()).collect())
                .collect()
        };
        manager.key(KeyCode::Char('/').into());
        for ch in "qz".chars() {
            manager.key(KeyCode::Char(ch).into());
        }
        assert!(draw(&mut manager)
            .iter()
            .any(|line| line.contains("1/1 matches")));
        tx.send(Ok(vec![second, first])).unwrap();
        assert!(manager.poll());
        let rows = draw(&mut manager);
        assert!(rows.iter().any(|line| line.contains("2/2 matches")));
        assert!(rows[rows.len() - 2].contains("> qz"));
        manager.paste(" retries");
        let rows = draw(&mut manager);
        assert!(rows.iter().any(|line| line.contains("1/2 matches")));
        assert!(rows
            .iter()
            .any(|line| line.contains("Description: Retries keep the queue intact")));
        manager.key(KeyCode::Enter.into());
        let Some(Overlay::Detail(detail)) = &mut manager.overlay else {
            panic!("expected description match to open");
        };
        assert_eq!(detail.number, 12);
        let mut request = item(12, State::Open);
        request.description = "## Rendered heading\n\n**Description body**".into();
        detail.set_description(request);
        manager.key(KeyCode::Char('/').into());
        assert!(!manager.key(KeyCode::Esc.into()));
        let detail_rows = draw(&mut manager);
        assert!(detail_rows
            .iter()
            .any(|line| line.contains("Rendered heading")));
        assert!(!detail_rows
            .iter()
            .any(|line| line.contains("## Rendered heading")));
    }

    #[test]
    fn goto_prioritizes_the_exact_number_and_navigates_up_from_the_prompt() {
        let root = tempfile::tempdir().unwrap();
        let mut manager = branch_manager(root.path());
        manager.recent = Load::Ready(vec![item(123, State::Open), item(12, State::Open)]);
        manager.key(KeyCode::Char('g').into());
        manager.paste("#12");
        let mut terminal = Terminal::new(TestBackend::new(56, 20)).unwrap();
        let mut draw = |manager: &mut Manager| {
            terminal
                .draw(|frame| manager.render(frame, frame.area()))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .chunks(56)
                .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
                .collect::<Vec<_>>()
        };
        let rows = draw(&mut manager);
        assert!(rows.iter().any(|line| line.contains("▸ !12 ")));
        manager.key(KeyCode::Up.into());
        let rows = draw(&mut manager);
        let row = rows
            .iter()
            .position(|line| line.contains("▸ !123 "))
            .unwrap();
        manager.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 3,
            row: row as u16,
            modifiers: crossterm::event::KeyModifiers::NONE,
        });
        assert!(matches!(&manager.overlay, Some(Overlay::Detail(detail)) if detail.number == 123));
    }

    #[test]
    fn list_navigation_goto_and_escape_keep_the_two_scopes_separate() {
        let root = tempfile::tempdir().unwrap();
        let repo = Repo {
            path: root.path().to_owned(),
        };
        let (wake, _rx) = mpsc::sync_channel(1);
        let mut manager = Manager::new(&repo, "origin", "", &Config::default(), wake);
        manager.branch = "topic".into();
        manager.associated = Load::Ready(vec![item(12, State::Open)]);
        manager.recent = Load::Ready(vec![
            item(14, State::Closed),
            item(13, State::Merged),
            item(12, State::Open),
        ]);
        let mut terminal = Terminal::new(TestBackend::new(72, 24)).unwrap();
        let mut draw = |manager: &mut Manager| -> String {
            terminal.draw(|f| manager.render(f, f.area())).unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect()
        };
        let list = draw(&mut manager);
        for label in ["× Closed !14", "✓ Merged !13", "● Open   !12"] {
            assert!(list.contains(label), "{label}");
        }
        manager.key(KeyCode::Char('j').into());
        manager.key(KeyCode::Char('d').into());
        assert!(!manager.has_overlay());
        manager.key(KeyCode::Char('D').into());
        assert!(draw(&mut manager).contains("Loading MR diff"));
        assert!(!manager.key(KeyCode::Esc.into()));
        assert_eq!(manager.selected(), Some(13));
        manager.key(KeyCode::Enter.into());
        assert!(draw(&mut manager).contains("MR 13"));
        assert!(!manager.key(KeyCode::Esc.into()));
        manager.key(KeyCode::Char('k').into());
        assert_eq!(manager.selected(), Some(14));
        manager.key(KeyCode::Tab.into());
        let branch = draw(&mut manager);
        assert!(branch.contains("!12") && !branch.contains("!14"));

        manager.key(KeyCode::Char('g').into());
        manager.key(KeyCode::Char('0').into());
        manager.key(KeyCode::Enter.into());
        assert!(draw(&mut manager).contains("positive number"));
        manager.key(KeyCode::Backspace.into());
        manager.paste("!789");
        manager.key(KeyCode::Enter.into());
        let Some(Overlay::Detail(detail)) = &mut manager.overlay else {
            panic!("goto must open a detail even outside the list");
        };
        assert_eq!(detail.number, 789);
        detail.set_description(item(detail.number, State::Merged));
        let top = draw(&mut manager);
        assert!(top.contains("@alex · topic → main") && !top.contains("Last paragraph"));
        manager.key(KeyCode::End.into());
        assert!(draw(&mut manager).contains("Last paragraph"));
        manager.key(KeyEvent::new(
            KeyCode::Char('d'),
            crossterm::event::KeyModifiers::SHIFT,
        ));
        assert!(draw(&mut manager).contains("Loading MR diff"));
        assert!(!manager.key(KeyCode::Esc.into()));
        assert!(draw(&mut manager).contains("MR 789"));
        assert!(!manager.key(KeyCode::Esc.into()));
        assert_eq!(manager.selected(), Some(12));
        assert!(manager.key(KeyCode::Esc.into()));
    }
}
