use super::{markdown, summary, Client, Load, ACCENT, MUTED, REVIEW_KEY};
use crate::{
    forge::{self, Request, RequestCommits},
    theme::{shortcut_hint, NAVIGATION},
};
use crossterm::event::KeyCode;
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Clear, Paragraph, Wrap},
    Frame,
};

struct Description {
    request: Request,
    preview: Text<'static>,
}

struct Tab<T> {
    load: Load<T>,
    offset: u16,
    limit: u16,
    size: Option<(u16, u16)>,
}

impl<T> Tab<T> {
    fn new(load: Load<T>) -> Self {
        Self {
            load,
            offset: 0,
            limit: 0,
            size: None,
        }
    }

    fn poll(&mut self) -> bool {
        let changed = self.load.poll();
        if changed {
            self.size = None;
        }
        changed
    }

    fn scroll(&mut self, code: KeyCode) {
        self.offset = match code {
            KeyCode::Down => self.offset.saturating_add(1),
            KeyCode::Up => self.offset.saturating_sub(1),
            KeyCode::PageDown => self.offset.saturating_add(self.size.map_or(1, |(_, h)| h)),
            KeyCode::PageUp => self.offset.saturating_sub(self.size.map_or(1, |(_, h)| h)),
            KeyCode::Home => 0,
            KeyCode::End => self.limit,
            _ => self.offset,
        }
        .min(self.limit);
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, content: impl FnOnce(&T) -> Text<'_>) {
        if area.is_empty() {
            return;
        }
        let text = match &self.load {
            Load::Idle | Load::Loading(_) => Text::raw("Loading…"),
            Load::Failed(error) => Text::styled(error.as_str(), Style::new().fg(Color::Yellow)),
            Load::Ready(data) => content(data),
        };
        let paragraph = Paragraph::new(text).wrap(Wrap { trim: false });
        let size = (area.width, area.height);
        if self.size != Some(size) {
            self.limit = paragraph
                .line_count(area.width)
                .saturating_sub(usize::from(area.height))
                .min(usize::from(u16::MAX)) as u16;
            self.size = Some(size);
        }
        self.offset = self.offset.min(self.limit);
        frame.render_widget(paragraph.scroll((self.offset, 0)), area);
    }
}

pub(super) struct Detail {
    pub(super) number: u64,
    description: Tab<Description>,
    commits: Tab<Text<'static>>,
    show_commits: bool,
    tabs: [Rect; 2],
}

impl Detail {
    pub(super) fn new(client: &Client, number: u64) -> Self {
        Self {
            number,
            description: Tab::new(load_description(client, number)),
            commits: Tab::new(Load::Idle),
            show_commits: false,
            tabs: [Rect::default(); 2],
        }
    }

    pub(super) fn request(&self) -> Option<&Request> {
        match &self.description.load {
            Load::Ready(description) => Some(&description.request),
            _ => None,
        }
    }

    pub(super) fn poll(&mut self) -> bool {
        self.description.poll() | self.commits.poll()
    }

    fn select(&mut self, commits: bool, client: &Client) {
        self.show_commits = commits;
        if commits && matches!(self.commits.load, Load::Idle) {
            self.commits = Tab::new(load_commits(client, self.number));
        }
    }

    pub(super) fn click(&mut self, column: u16, row: u16, client: &Client) {
        if let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.contains((column, row).into()))
        {
            self.select(index == 1, client);
        }
    }

    pub(super) fn key(&mut self, code: KeyCode, client: &Client) {
        match code {
            KeyCode::Tab | KeyCode::BackTab => self.select(!self.show_commits, client),
            KeyCode::Char('r') => {
                if self.show_commits {
                    if !matches!(self.commits.load, Load::Loading(_)) {
                        self.commits = Tab::new(load_commits(client, self.number));
                    }
                } else if !matches!(self.description.load, Load::Loading(_)) {
                    self.description = Tab::new(load_description(client, self.number));
                    // A refreshed request can have a new head. Reload commits on
                    // the next visit, dropping any reply for the previous head.
                    self.commits = Tab::new(Load::Idle);
                }
            }
            _ if self.show_commits => self.commits.scroll(code),
            _ => self.description.scroll(code),
        }
    }

    pub(super) fn render(&mut self, frame: &mut Frame, area: Rect, nerd_font: bool) {
        let bounds = super::super::dialog_area(area, 94, area.height.saturating_sub(2));
        let block = Block::bordered()
            .title(format!("MR {}", self.number))
            .title_bottom(shortcut_hint(
                &[
                    "Tab preview",
                    "Esc back",
                    &format!("{REVIEW_KEY} diff"),
                    "j/k scroll",
                    "g goto",
                    "/ search",
                    "r refresh",
                ],
                bounds.width.saturating_sub(2),
            ))
            .border_style(ACCENT);
        let inner = block.inner(bounds);
        frame.render_widget(Clear, bounds);
        frame.render_widget(block, bounds);
        let [tabs, content] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
        self.tabs = [Rect::default(); 2];
        let mut x = tabs.x;
        for (index, label) in [" Description ", " Commits "].into_iter().enumerate() {
            let tab = Rect::new(
                x,
                tabs.y,
                (label.len() as u16).min(tabs.right() - x),
                tabs.height,
            );
            self.tabs[index] = tab;
            let style = if (index == 1) == self.show_commits {
                NAVIGATION
            } else {
                MUTED
            };
            frame.render_widget(Line::styled(label, style), tab);
            x = tab.right();
        }
        if self.show_commits {
            self.commits.render(frame, content, borrow_text);
        } else {
            self.description.render(frame, content, |description| {
                let request = &description.request;
                let mut text = Text::from(vec![
                    summary(request, nerd_font),
                    Line::styled(
                        format!(
                            "@{} · {} → {}",
                            request.author, request.source, request.target
                        ),
                        MUTED,
                    ),
                    Line::styled(request.url.as_str(), Style::new().fg(Color::Blue)),
                    Line::default(),
                ]);
                text.extend(borrow_text(&description.preview));
                text
            });
        }
    }
}

fn load_description(client: &Client, number: u64) -> Load<Description> {
    client.query(move |c| forge::get(&c.repo, &c.remote, &c.hosts, number).map(describe))
}

fn describe(request: Request) -> Description {
    let mut preview = markdown::preview(&request.description);
    if preview.lines.is_empty() {
        preview.push_line(Line::styled("No description", MUTED));
    }
    Description { request, preview }
}

fn load_commits(client: &Client, number: u64) -> Load<Text<'static>> {
    client.query(move |c| {
        let commits = forge::commits(&c.repo, &c.remote, &c.hosts, number)?;
        Ok(commit_preview(commits))
    })
}

fn commit_preview(commits: RequestCommits) -> Text<'static> {
    let mut text = Text::default();
    for commit in commits.entries {
        if !text.lines.is_empty() {
            text.push_line(Line::default());
        }
        let short_sha = commit.sha.get(..8).unwrap_or(&commit.sha).to_owned();
        text.push_line(Line::styled(short_sha, MUTED.add_modifier(Modifier::BOLD)));
        text.extend(markdown::preview(&commit.message));
    }
    if commits.limited {
        text.push_line(Line::default());
        text.push_line(Line::styled(
            "Commit preview reached the size or count limit",
            MUTED,
        ));
    } else if text.lines.is_empty() {
        text.push_line(Line::styled("No commits", MUTED));
    }
    text
}

fn borrow_text<'a>(text: &'a Text<'_>) -> Text<'a> {
    Text::from(
        text.lines
            .iter()
            .map(|line| {
                Line::from(
                    line.spans
                        .iter()
                        .map(|span| Span::styled(span.content.as_ref(), span.style))
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
impl Detail {
    pub(super) fn set_description(&mut self, request: Request) {
        self.description = Tab::new(Load::Ready(describe(request)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{forge::RequestCommit, git::Repo};
    use ratatui::{backend::TestBackend, Terminal};
    use std::{collections::HashMap, sync::mpsc};

    #[test]
    fn commit_tab_loads_on_first_visit_and_keeps_its_preview_when_switching() {
        let root = tempfile::tempdir().unwrap();
        let client = Client {
            repo: Repo {
                path: root.path().into(),
            },
            remote: "origin".into(),
            hosts: HashMap::new(),
            wake: mpsc::sync_channel(1).0,
        };
        let mut detail = Detail::new(&client, 12);
        assert!(matches!(detail.commits.load, Load::Idle));
        detail.key(KeyCode::Tab, &client);
        assert!(matches!(detail.commits.load, Load::Loading(_)));
        detail.commits = Tab::new(Load::Ready(commit_preview(RequestCommits {
            entries: vec![RequestCommit {
                sha: "abcdef0123456789".into(),
                message: "Fix queue\n\n- [x] Preserve order\n- [ ] Check client".into(),
            }],
            limited: false,
        })));
        let mut terminal = Terminal::new(TestBackend::new(52, 15)).unwrap();
        let mut draw = |detail: &mut Detail| {
            terminal
                .draw(|frame| detail.render(frame, frame.area(), false))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        let preview = draw(&mut detail);
        assert!(preview.contains("abcdef01") && preview.contains("• [x] Preserve order"));
        detail.key(KeyCode::Tab, &client);
        assert!(!draw(&mut detail).contains("Preserve order"));
        let commits = detail.tabs[1];
        detail.click(commits.x, commits.y, &client);
        assert!(draw(&mut detail).contains("Preserve order"));
    }
}
