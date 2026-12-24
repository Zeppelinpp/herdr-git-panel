use super::{ACCENT, MUTED};
use crate::{
    editor::{render_input, textarea},
    forge::Request,
    theme::{shortcut_hint, NAVIGATION},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use fuzzy_matcher::{skim::SkimMatcherV2, FuzzyMatcher};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols::border,
    text::{Line, Span},
    widgets::{Block, Clear, List, ListDirection, ListState},
    Frame,
};
use tui_textarea::TextArea;
use unicode_segmentation::UnicodeSegmentation;

const MAX_QUERY: usize = 256;
const MATCH: Style = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Jump,
    Search,
}

struct Hit {
    number: u64,
    score: i64,
    label: Line<'static>,
    context: Line<'static>,
}

pub(super) struct Picker {
    mode: Mode,
    candidates: Vec<Request>,
    loading: bool,
    input: TextArea<'static>,
    hits: Vec<Hit>,
    matched: usize,
    list: ListState,
    list_area: Rect,
}

impl Picker {
    pub(super) fn new(mode: Mode) -> Self {
        let mut input = textarea("");
        input.set_placeholder_text(match mode {
            Mode::Jump => "Number, title, author or branch",
            Mode::Search => "Title or description",
        });
        Self {
            mode,
            candidates: Vec::new(),
            loading: false,
            input,
            hits: Vec::new(),
            matched: 0,
            list: ListState::default(),
            list_area: Rect::default(),
        }
    }

    pub(super) fn update(&mut self, candidates: Vec<Request>, loading: bool) {
        let selected = self.confirm(self.list.selected());
        self.candidates = candidates;
        self.loading = loading;
        self.filter(selected);
    }

    fn filter(&mut self, keep: Option<u64>) {
        let query = self.input.lines()[0].trim();
        let number = self.number_query();
        let matcher = SkimMatcherV2::default().ignore_case().element_limit(16_384);
        self.hits = if matches!(number, Some(Err(_))) {
            Vec::new()
        } else {
            self.candidates
                .iter()
                .filter_map(|request| {
                    match_request(
                        &matcher,
                        request,
                        query,
                        self.mode,
                        number.and_then(Result::ok),
                    )
                })
                .collect()
        };
        self.hits.sort_by_key(|hit| std::cmp::Reverse(hit.score));
        self.matched = self.hits.len();
        if let Some(Ok(number)) = number {
            if !self.hits.iter().any(|hit| hit.number == number) {
                self.hits.insert(
                    0,
                    Hit {
                        number,
                        score: i64::MAX,
                        label: Line::styled(format!("Open request {number} by number"), ACCENT),
                        context: Line::styled("Look up this number on the forge", MUTED),
                    },
                );
            }
        }
        let selected =
            keep.and_then(|number| self.hits.iter().position(|hit| hit.number == number));
        self.list = ListState::default()
            .with_selected((!self.hits.is_empty()).then_some(selected.unwrap_or(0)));
    }

    fn number_query(&self) -> Option<Result<u64, ()>> {
        let digits = self.input.lines()[0].trim().trim_start_matches(['!', '#']);
        (self.mode == Mode::Jump
            && !digits.is_empty()
            && digits.bytes().all(|c| c.is_ascii_digit()))
        .then(|| digits.parse().ok().filter(|n| *n > 0).ok_or(()))
    }

    fn confirm(&self, index: Option<usize>) -> Option<u64> {
        self.hits.get(index?).map(|hit| hit.number)
    }

    pub(super) fn paste(&mut self, value: &str) {
        let remaining = MAX_QUERY.saturating_sub(self.input.lines()[0].chars().count());
        let text: String = value
            .chars()
            .filter(|c| !c.is_control() || c.is_whitespace())
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(remaining)
            .collect();
        self.input.insert_str(text);
        self.filter(None);
    }

    pub(super) fn key(&mut self, key: KeyEvent) -> Option<u64> {
        match (key.code, key.modifiers) {
            (KeyCode::Enter, KeyModifiers::NONE) => return self.confirm(self.list.selected()),
            // Best match is adjacent to the prompt, with other candidates above it.
            (KeyCode::Up, KeyModifiers::NONE) | (KeyCode::Char('p'), KeyModifiers::CONTROL) => {
                super::super::move_list(&mut self.list, self.hits.len(), 1);
            }
            (KeyCode::Down, KeyModifiers::NONE) | (KeyCode::Char('n'), KeyModifiers::CONTROL) => {
                super::super::move_list(&mut self.list, self.hits.len(), -1);
            }
            (KeyCode::PageUp, KeyModifiers::NONE) => {
                super::super::move_list(
                    &mut self.list,
                    self.hits.len(),
                    self.list_area.height as isize,
                );
            }
            (KeyCode::PageDown, KeyModifiers::NONE) => {
                super::super::move_list(
                    &mut self.list,
                    self.hits.len(),
                    -(self.list_area.height as isize),
                );
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                self.input.select_all();
                self.input.delete_char();
                self.filter(None);
            }
            (KeyCode::Char(c), KeyModifiers::NONE | KeyModifiers::SHIFT)
                if !c.is_control() && self.input.lines()[0].chars().count() < MAX_QUERY =>
            {
                self.input.insert_char(c);
                self.filter(None);
            }
            (
                KeyCode::Backspace
                | KeyCode::Delete
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Home
                | KeyCode::End,
                KeyModifiers::NONE | KeyModifiers::SHIFT,
            ) if self.input.input(key) => self.filter(None),
            _ => (),
        }
        None
    }

    pub(super) fn mouse(&mut self, mouse: MouseEvent) -> Option<u64> {
        if !self.list_area.contains((mouse.column, mouse.row).into()) {
            return None;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => self.key(KeyCode::Up.into()),
            MouseEventKind::ScrollDown => self.key(KeyCode::Down.into()),
            MouseEventKind::Down(MouseButton::Left) => {
                let index =
                    self.list.offset() + usize::from(self.list_area.bottom() - 1 - mouse.row);
                self.confirm(Some(index))
            }
            _ => None,
        }
    }

    pub(super) fn render(&mut self, frame: &mut Frame, area: Rect) {
        let width = area.width.min(94);
        let height = area.height.min(19);
        let bounds = Rect::new(
            area.x + (area.width - width) / 2,
            area.bottom() - height,
            width,
            height,
        );
        let mut block = Block::bordered()
            .title(match self.mode {
                Mode::Jump => "Go to MR / PR",
                Mode::Search => "Search MR / PR",
            })
            .border_style(ACCENT);
        if width == area.width && bounds.y > area.y {
            block = block.border_set(border::Set {
                top_left: "├",
                top_right: "┤",
                ..border::PLAIN
            });
        }
        let inner = block.inner(bounds);
        frame.render_widget(Clear, bounds);
        frame.render_widget(block, bounds);
        let [list, context, status, prompt] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(u16::from(inner.height >= 4)),
            Constraint::Length(u16::from(inner.height >= 2)),
            Constraint::Length(1),
        ])
        .areas(inner);
        self.list_area = list;
        if self.hits.is_empty() {
            let empty = if matches!(self.number_query(), Some(Err(_))) {
                "Enter a positive number within range"
            } else if self.loading {
                "Loading requests…"
            } else if self.candidates.is_empty() {
                "No requests loaded"
            } else {
                "No matches"
            };
            if list.height > 0 {
                frame.render_widget(
                    Line::styled(empty, MUTED),
                    Rect::new(list.x, list.bottom() - 1, list.width, 1),
                );
            }
        } else {
            frame.render_stateful_widget(
                List::new(self.hits.iter().map(|hit| hit.label.clone()))
                    .direction(ListDirection::BottomToTop)
                    .highlight_symbol("▸ ")
                    .highlight_style(NAVIGATION),
                list,
                &mut self.list,
            );
            if let Some(hit) = self.list.selected().and_then(|index| self.hits.get(index)) {
                frame.render_widget(hit.context.clone(), context);
            }
        }
        let count = format!("{}/{} matches ", self.matched, self.candidates.len());
        let [metrics, hints] =
            Layout::horizontal([Constraint::Length(count.len() as u16), Constraint::Min(0)])
                .areas(status);
        frame.render_widget(Line::styled(count, ACCENT), metrics);
        frame.render_widget(
            Line::styled(
                shortcut_hint(&["↑↓ choose", "Enter open", "Esc back"], hints.width),
                MUTED,
            )
            .right_aligned(),
            hints,
        );
        let [prefix, input] =
            Layout::horizontal([Constraint::Length(2), Constraint::Min(0)]).areas(prompt);
        frame.render_widget(Line::styled("> ", ACCENT), prefix);
        render_input(frame, input, &mut self.input, true);
    }
}

fn match_request(
    matcher: &SkimMatcherV2,
    request: &Request,
    query: &str,
    mode: Mode,
    direct: Option<u64>,
) -> Option<Hit> {
    let exact = direct == Some(request.number);
    let mut score = 0;
    let mut title_indices = Vec::new();
    let mut excerpt = None;
    for term in query.split_whitespace() {
        if exact {
            break;
        }
        if let Some((rank, indices)) = matcher.fuzzy_indices(&request.title, term) {
            score += rank + 10;
            title_indices.extend(indices);
        } else if mode == Mode::Search {
            let (rank, line) = request
                .description
                .lines()
                .filter_map(|line| matcher.fuzzy_match(line, term).map(|rank| (rank, line)))
                .max_by_key(|(rank, _)| *rank)?;
            score += rank;
            if excerpt.is_none() {
                excerpt = Some((line, term));
            }
        } else {
            let no_prefix = term.trim_start_matches(['!', '#']);
            score += [
                request.reference.as_str(),
                &request.author,
                &request.source,
                &request.target,
            ]
            .into_iter()
            .filter_map(|field| matcher.fuzzy_match(field, term))
            .chain(
                (!no_prefix.is_empty())
                    .then(|| {
                        matcher.fuzzy_match(
                            request.reference.trim_start_matches(['!', '#']),
                            no_prefix,
                        )
                    })
                    .flatten(),
            )
            .max()?;
        }
    }
    let mut label = Line::from(vec![Span::styled(
        format!("{} ", request.reference),
        ACCENT,
    )]);
    label
        .spans
        .extend(highlighted(&request.title, &title_indices, usize::MAX));
    let context = if let Some((line, term)) = excerpt {
        let mut spans = vec![Span::styled("Description: ", MUTED)];
        let indices = matcher
            .fuzzy_indices(line, term)
            .map_or_else(Vec::new, |(_, indices)| indices);
        spans.extend(highlighted(line, &indices, 120));
        Line::from(spans)
    } else {
        Line::styled(
            format!(
                "@{} · {} → {}",
                request.author, request.source, request.target
            ),
            MUTED,
        )
    };
    Some(Hit {
        number: request.number,
        score: if exact { i64::MAX } else { score },
        label,
        context,
    })
}

fn highlighted(value: &str, indices: &[usize], limit: usize) -> Vec<Span<'static>> {
    let start = if limit == usize::MAX {
        0
    } else {
        indices.first().copied().unwrap_or(0).saturating_sub(10)
    };
    let mut spans = Vec::new();
    if start > 0 {
        spans.push(Span::styled("…", MUTED));
    }
    let mut offset = 0;
    let mut buffer = String::new();
    let mut style = Style::default();
    for grapheme in value.graphemes(true) {
        let end = offset + grapheme.chars().count();
        if end > start {
            if offset >= start.saturating_add(limit) {
                spans.push(Span::styled(std::mem::take(&mut buffer), style));
                spans.push(Span::styled("…", MUTED));
                break;
            }
            let next_style = if indices.iter().any(|i| (offset..end).contains(i)) {
                MATCH
            } else {
                Style::default()
            };
            if next_style != style && !buffer.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut buffer), style));
            }
            style = next_style;
            buffer.push_str(if grapheme == "\t" { " " } else { grapheme });
        }
        offset = end;
    }
    if !buffer.is_empty() {
        spans.push(Span::styled(buffer, style));
    }
    spans
}
