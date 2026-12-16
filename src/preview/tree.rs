//! Compact tree for the review popup. Row numbers change when filtering or
//! folding; leaves always point back to the original popup file index.
use super::{ChangeKind, Request, ReviewFile};
use crate::theme::NAVIGATION;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListState},
    Frame,
};
use std::collections::{HashMap, HashSet};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Folder(usize),
    File(usize),
}

struct Row {
    item: Item,
    name: String,
    depth: usize,
}

// Keep first-appearance order within each directory. An arena avoids recursive
// traversal (and recursive drops) for deeply nested paths supplied by a forge.
fn rows(files: &[ReviewFile]) -> Vec<Row> {
    let mut children = vec![Vec::new()];
    let mut folders = HashMap::new();
    let mut names = vec![String::new()];
    for (index, file) in files.iter().enumerate() {
        let mut parent = 0;
        if let Some((directory, _)) = file.path().rsplit_once('/') {
            for part in directory.split('/') {
                parent = *folders.entry((parent, part)).or_insert_with(|| {
                    let id = children.len();
                    children[parent].push(Item::Folder(id));
                    children.push(Vec::new());
                    names.push(part.replace(char::is_control, " "));
                    id
                });
            }
        }
        children[parent].push(Item::File(index));
    }
    let mut result = Vec::new();
    let mut pending = vec![(Item::Folder(0), 0)];
    while let Some((item, depth)) = pending.pop() {
        match item {
            Item::Folder(mut id) => {
                let mut name = std::mem::take(&mut names[id]);
                while let [Item::Folder(child)] = children[id].as_slice() {
                    if id == 0 {
                        break;
                    }
                    id = *child;
                    name.push('/');
                    name.push_str(&names[id]);
                }
                let indent = if id == 0 { 0 } else { depth + 1 };
                pending.extend(children[id].iter().rev().map(|&child| (child, indent)));
                if id != 0 {
                    result.push(Row { item, name, depth });
                }
            }
            Item::File(index) => {
                let path = files[index].path();
                let name = path
                    .rsplit('/')
                    .next()
                    .unwrap_or(path)
                    .replace(char::is_control, " ");
                result.push(Row { item, name, depth });
            }
        }
    }
    result
}

pub(super) struct FileTree {
    files: Vec<ReviewFile>,
    rows: Vec<Row>,
    ordinals: Vec<usize>,
    visible: Vec<usize>,
    matches: usize,
    collapsed: HashSet<usize>,
    state: ListState,
    active: usize,
    query: String,
    editing: bool,
    area: Rect,
    labels: Option<List<'static>>,
}

impl FileTree {
    pub fn new(files: Vec<ReviewFile>, active: usize) -> Self {
        let rows = rows(&files);
        // Staged and unstaged files can be interleaved after directory grouping.
        let mut ordinals = vec![0; files.len()];
        let mut ordinal = 0;
        for row in &rows {
            if let Item::File(index) = row.item {
                ordinal += 1;
                ordinals[index] = ordinal;
            }
        }
        let mut tree = Self {
            rows,
            ordinals,
            files,
            visible: Vec::new(),
            matches: 0,
            collapsed: HashSet::new(),
            state: ListState::default(),
            active,
            query: String::new(),
            editing: false,
            area: Rect::default(),
            labels: None,
        };
        tree.rebuild(Item::File(active));
        tree
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn request(&self) -> Option<Request> {
        self.files.get(self.active).map(|file| file.request.clone())
    }

    pub fn title(&self) -> String {
        if self.query.is_empty() {
            format!(
                "Files {}/{}",
                self.ordinals.get(self.active).copied().unwrap_or(0),
                self.files.len()
            )
        } else {
            format!("Files · {} of {}", self.matches, self.files.len())
        }
    }

    pub fn hint(&self, width: u16) -> &'static str {
        if self.editing {
            "↑↓ pick · Esc clear"
        } else if !self.query.is_empty() {
            "Esc clear · Tab →"
        } else if width >= 32 {
            "j/k move · ←→ fold · Tab diff"
        } else {
            "j/k move · Tab →"
        }
    }

    pub fn end_search(&mut self) {
        self.editing = false;
    }

    fn rebuild(&mut self, preferred: Item) {
        self.visible.clear();
        self.matches = 0;
        self.labels = None;
        let query = self.query.to_lowercase();
        let mut ancestors = Vec::new();
        let mut hidden = None;
        let mut selected = None;
        for (index, row) in self.rows.iter().enumerate() {
            if hidden.is_some_and(|depth| row.depth > depth) {
                if row.item == preferred {
                    selected = self.visible.len().checked_sub(1);
                }
                continue;
            }
            hidden = None;
            ancestors.truncate(row.depth);
            match row.item {
                Item::Folder(_) if query.is_empty() && self.collapsed.contains(&index) => {
                    hidden = Some(row.depth);
                }
                Item::Folder(_) => {
                    // Emit a folder only when a matching descendant is visible.
                    ancestors.push(Some(index));
                    continue;
                }
                Item::File(file) => {
                    if !query.is_empty() {
                        let path = self.files[file].path().to_lowercase();
                        if !query.split_whitespace().all(|token| path.contains(token)) {
                            continue;
                        }
                    }
                    self.matches += 1;
                }
            }
            self.visible
                .extend(ancestors.iter_mut().filter_map(Option::take));
            if row.item == preferred {
                selected = Some(self.visible.len());
            }
            self.visible.push(index);
        }
        // On expanding a folder the header is no longer a stop. Move into
        // that folder, even if its first child is itself a directory.
        let start = selected
            .or_else(|| {
                self.visible
                    .iter()
                    .position(|&i| self.rows[i].item == preferred)
            })
            .unwrap_or(0);
        let cursor = (start..self.visible.len()).find(|&pos| self.selectable(self.visible[pos]));
        self.state.select(cursor);
        self.update_active();
    }

    fn selectable(&self, index: usize) -> bool {
        matches!(self.rows[index].item, Item::File(_))
            || (self.query.is_empty() && self.collapsed.contains(&index))
    }

    fn cursor(&self) -> Option<usize> {
        self.visible.get(self.state.selected()?).copied()
    }

    fn update_active(&mut self) {
        if let Some(index) = self.cursor() {
            if let Item::File(file) = self.rows[index].item {
                self.active = file;
            }
        }
    }

    fn step(&mut self, delta: isize) {
        let Some(mut pos) = self.state.selected() else {
            return;
        };
        let mut remaining = delta.unsigned_abs();
        while remaining > 0 {
            let Some(next) = pos.checked_add_signed(delta.signum()) else {
                break;
            };
            let Some(&row) = self.visible.get(next) else {
                break;
            };
            pos = next;
            if self.selectable(row) {
                self.state.select(Some(pos));
                remaining -= 1;
            }
        }
        self.update_active();
    }

    fn toggle(&mut self, index: usize) {
        if !self.query.is_empty() {
            return;
        }
        let row = &self.rows[index];
        if self.collapsed.remove(&index) {
            let descendants = self.rows[index + 1..]
                .iter()
                .take_while(|child| child.depth > row.depth);
            let active = Item::File(self.active);
            let preferred = if descendants.clone().any(|child| child.item == active) {
                active
            } else {
                row.item
            };
            self.rebuild(preferred);
        } else {
            self.collapsed.insert(index);
            self.rebuild(row.item);
        }
    }

    fn filter(&mut self) {
        self.rebuild(Item::File(self.active));
    }

    pub fn paste(&mut self, value: &str) {
        if self.editing {
            self.query.extend(
                value
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(256usize.saturating_sub(self.query.chars().count())),
            );
            self.filter();
        }
    }

    /// Return false for shortcuts owned by the surrounding review dialog.
    pub fn key(&mut self, key: KeyEvent) -> bool {
        let code = if self.editing {
            key.code
        } else if let Some(code) = crate::keys::navigation_key(key) {
            code
        } else {
            return false;
        };
        match code {
            KeyCode::Esc if self.editing || !self.query.is_empty() => {
                self.query.clear();
                self.editing = false;
                self.filter();
            }
            KeyCode::Char('u') if self.editing && key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.query.clear();
                self.filter();
            }
            KeyCode::Char(ch) if self.editing => {
                if !ch.is_control() && self.query.chars().count() < 256 {
                    self.query.push(ch);
                }
                self.filter();
            }
            KeyCode::Backspace if self.editing => {
                self.query.pop();
                self.filter();
            }
            KeyCode::Char('/') => self.editing = true,
            KeyCode::Down => self.step(1),
            KeyCode::Up => self.step(-1),
            KeyCode::PageDown => self.step(self.area.height.saturating_sub(1).max(1) as isize),
            KeyCode::PageUp => self.step(-(self.area.height.saturating_sub(1).max(1) as isize)),
            KeyCode::Home => self.step(isize::MIN),
            KeyCode::End => self.step(isize::MAX),
            KeyCode::Left => {
                if let Some(index) = self.cursor() {
                    let depth = self.rows[index].depth;
                    if let Some(parent) = (0..index).rev().find(|&i| self.rows[i].depth < depth) {
                        self.toggle(parent);
                    }
                }
            }
            KeyCode::Right | KeyCode::Enter => {
                if let Some(index) = self.cursor() {
                    if matches!(self.rows[index].item, Item::Folder(_)) {
                        self.toggle(index);
                    } else {
                        self.editing = false;
                        return false;
                    }
                }
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.editing = false;
                return false;
            }
            _ => return false,
        }
        true
    }

    pub fn mouse(&mut self, mouse: MouseEvent) {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if mouse.row == self.area.y => {
                self.editing = true
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let pos = self.state.offset() + usize::from(mouse.row - self.area.y - 1);
                if let Some(&index) = self.visible.get(pos) {
                    self.editing = false;
                    match self.rows[index].item {
                        Item::Folder(_) => self.toggle(index),
                        Item::File(_) => {
                            self.state.select(Some(pos));
                            self.update_active();
                        }
                    }
                }
            }
            MouseEventKind::ScrollDown => self.step(1),
            MouseEventKind::ScrollUp => self.step(-1),
            _ => (),
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        if area.width != self.area.width {
            self.labels = None;
        }
        self.area = area;
        if area.is_empty() {
            return;
        }
        let muted = Style::new().fg(Color::Gray);
        let search = if self.query.is_empty() && !self.editing {
            Line::styled(" /  Search files", muted)
        } else {
            let cursor = if self.editing { "▏" } else { "" };
            let query = shorten(&self.query, usize::from(area.width.saturating_sub(4)));
            Line::styled(format!(" / {query}{cursor}"), Style::new().fg(Color::Blue))
        };
        frame.render_widget(search, Rect { height: 1, ..area });
        let body = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
        if self.visible.is_empty() {
            frame.render_widget(Line::styled(" No matching files", muted), body);
            return;
        }
        let labels = self.labels.get_or_insert_with(|| {
            let lines = self.visible.iter().map(|&index| {
                let row = &self.rows[index];
                let folded = self.query.is_empty() && self.collapsed.contains(&index);
                label(row, &self.files, folded, usize::from(area.width))
            });
            List::new(lines)
                .highlight_style(NAVIGATION)
                .scroll_padding(1)
        });
        frame.render_stateful_widget(&*labels, body, &mut self.state);
    }
}

fn label(row: &Row, files: &[ReviewFile], folded: bool, width: usize) -> Line<'static> {
    let indent = 1 + row.depth.min(5) * if width < 40 { 1 } else { 2 };
    let mut spans = vec![Span::raw(" ".repeat(indent))];
    // Reserve a quiet cell between the statistics and the pane border.
    let available = width.saturating_sub(indent + 1);
    let Item::File(index) = row.item else {
        let chevron = if folded { "▸ " } else { "▾ " };
        spans.push(Span::styled(chevron, Style::new().fg(Color::Blue)));
        let path = shorten(&row.name, available.saturating_sub(2));
        let name = if let Some((parents, leaf)) = path.rsplit_once('/') {
            spans.push(Span::styled(
                format!("{parents}/"),
                Style::new().fg(Color::Gray),
            ));
            leaf
        } else {
            &path
        };
        spans.push(Span::styled(
            name.to_owned(),
            Style::new().add_modifier(Modifier::BOLD),
        ));
        return Line::from(spans);
    };
    let file = &files[index];
    let (icon, color) = match file.request {
        Request::Working {
            kind: ChangeKind::Staged,
            ..
        } => ("[S]", Color::Green),
        Request::Working {
            kind: ChangeKind::Unstaged,
            ..
        } => ("[U]", Color::Yellow),
        Request::Working {
            kind: ChangeKind::Untracked,
            ..
        } => ("[?]", Color::Cyan),
        _ => file_icon(&row.name),
    };
    let columns = available.saturating_sub(icon.width() + 1);
    let filename = |width| shorten_filename(&row.name, width);
    spans.push(Span::styled(format!("{icon} "), Style::new().fg(color)));
    let (add, del) = file
        .counts
        .map_or_else(Default::default, |(added, deleted)| {
            (
                if added > 0 {
                    format!("+{added}")
                } else {
                    String::new()
                },
                if deleted > 0 {
                    format!(" -{deleted}")
                } else {
                    String::new()
                },
            )
        });
    let stats = add.len() + del.len();
    if stats > 0 && columns > stats + row.name.width().min(19) {
        let name = filename(columns - stats - 1);
        let padding = (columns - stats).saturating_sub(name.width());
        spans.push(Span::raw(name));
        spans.push(Span::raw(" ".repeat(padding)));
        spans.push(Span::styled(add, Style::new().fg(Color::Green)));
        spans.push(Span::styled(del, Style::new().fg(Color::Red)));
    } else {
        spans.push(Span::raw(filename(columns)));
    }
    Line::from(spans)
}

fn file_icon(name: &str) -> (&'static str, Color) {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "java" | "kt" => ("♨", Color::LightMagenta),
        "md" | "mdx" => ("M↓", Color::LightBlue),
        "json" | "jsonl" => ("{}", Color::Yellow),
        "js" | "jsx" => ("JS", Color::Yellow),
        "ts" | "tsx" => ("TS", Color::LightBlue),
        "py" => ("Py", Color::Cyan),
        "rs" => ("Rs", Color::LightMagenta),
        "xml" | "html" | "vue" => ("<>", Color::Green),
        "yaml" | "yml" | "toml" | "properties" => ("≡", Color::Magenta),
        _ => ("·", Color::Gray),
    }
}

fn shorten_filename(name: &str, width: usize) -> String {
    // Long class names often share the entire visible prefix as well as a
    // suffix like IntegrationTest.java. Keep the next word in view too.
    if name.width() > width && width >= 14 {
        if let Some((split, _)) = name
            .char_indices()
            .skip(1)
            .find(|(_, ch)| ch.is_uppercase())
        {
            let (first, rest) = name.split_at(split);
            if first.width() >= 8 && rest.width() >= 10 && rest.width() < width {
                return shorten_with_suffix(name, width, rest.width());
            }
        }
    }
    shorten(name, width)
}

fn shorten(text: &str, width: usize) -> String {
    shorten_with_suffix(text, width, width * 3 / 5)
}

fn shorten_with_suffix(text: &str, width: usize, suffix: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut remaining = width - 1;
    let mut left = 0;
    let mut right = text.len();
    for (i, c) in text.grapheme_indices(true) {
        let cells = c.width();
        if cells + suffix > remaining {
            break;
        }
        remaining -= cells;
        left = i + c.len();
    }
    for (i, c) in text.grapheme_indices(true).rev() {
        let cells = c.width();
        if cells > remaining {
            break;
        }
        remaining -= cells;
        right = i;
    }
    format!("{}…{}", &text[..left], &text[right..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn file(path: &str) -> ReviewFile {
        ReviewFile {
            request: Request::Branch {
                base: "main".into(),
                path: path.into(),
            },
            counts: Some((12, 3)),
        }
    }

    #[test]
    fn grouped_navigation_tracks_original_requests_through_search_and_folds() {
        let mut tree = FileTree::new(
            vec![
                file("app/src/main/java/One.java"),
                file("web/src/index.ts"),
                file("app/src/main/java/Two.java"),
                file("app/src/test/java/TwoTest.java"),
            ],
            0,
        );
        tree.key(KeyCode::Char('j').into());
        assert_eq!(tree.active(), 2);
        assert_eq!(tree.title(), "Files 2/4");
        tree.key(KeyCode::Left.into());
        assert_eq!(tree.rows[tree.cursor().unwrap()].name, "main/java");
        tree.key(KeyCode::Right.into());
        assert_eq!(tree.active(), 2);
        tree.key(KeyCode::Left.into());
        tree.key(KeyCode::Down.into());
        assert_eq!(tree.active(), 3);
        tree.key(KeyCode::Char('/').into());
        tree.paste("MAIN two");
        assert_eq!(tree.active(), 2);
        assert_eq!(tree.title(), "Files · 1 of 4");
        tree.key(KeyCode::Char('q').into());
        assert!(tree.visible.is_empty());
        tree.key(KeyCode::Backspace.into());
        tree.key(KeyCode::Esc.into());
        assert_eq!(tree.rows[tree.cursor().unwrap()].name, "main/java");
        tree.key(KeyCode::Enter.into());
        assert_eq!(tree.active(), 2);
        tree.key(KeyCode::End.into());
        assert_eq!(tree.active(), 1);
    }

    #[test]
    fn rendered_rows_align_stats_and_map_clicks_after_directory_collapse() {
        let mut tree = FileTree::new(
            vec![
                file("src/lib/目录/NotificationSseEventTest.java"),
                file("src/lib/目录/Other.java"),
                file("README.md"),
            ],
            0,
        );
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).unwrap();
        let mut draw = |tree: &mut FileTree| {
            terminal.draw(|f| tree.render(f, f.area())).unwrap();
            terminal.backend().buffer().clone()
        };
        let click = |row| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 3,
            row,
            modifiers: KeyModifiers::NONE,
        };
        let buf = draw(&mut tree);
        assert_eq!(buf[(1, 1)].symbol(), "▾");
        for y in [2, 3, 4] {
            assert_eq!(buf[(33, y)].symbol(), "+");
            assert_eq!(buf[(33, y)].fg, Color::Green);
            assert_eq!(buf[(37, y)].fg, Color::Red);
        }
        tree.mouse(click(1));
        assert_eq!(draw(&mut tree)[(1, 1)].symbol(), "▸");
        tree.mouse(click(2));
        assert_eq!(tree.files[tree.active()].path(), "README.md");
        tree.mouse(click(1));
        assert_eq!(tree.active(), 0);
    }

    #[test]
    fn clipped_labels_keep_graphemes_and_distinguish_similar_classes() {
        let name = "用户👩‍💻通知NotificationServiceTest.java";
        for width in 0..45 {
            let label = shorten_filename(name, width);
            assert!(label.width() <= width);
            assert!(!label.contains('👩') || label.contains("👩‍💻"));
        }
        let hub = shorten_filename("NotificationSseHubEventTest.java", 23);
        let connection = shorten_filename("NotificationSseConnectionTest.java", 23);
        assert_ne!(hub, connection);
        assert!(hub.ends_with("Test.java"));
    }
}
