//! Parse once while building the diff, not once per viewport or theme change.
//! Only bundled grammars are used; paths are labels, never files to open.
use ratatui::style::Color;
use std::{collections::BTreeMap, path::Path, sync::LazyLock};
use two_face::re_exports::syntect::{
    easy::ScopeRangeIterator,
    parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet},
};

// Independent budgets keep a large deletion from starving the new side. Lines
// outside the budget retain ordinary diff styling, including inline emphasis.
const MAX_LINES: usize = 512;
const MAX_BYTES: usize = 32 * 1024;
const MAX_LINE_BYTES: usize = 1024;
const MAX_SCOPE_DEPTH: usize = 128;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_no_newlines);

// These are semantic foregrounds resolved by Theme::apply, not terminal colors.
static ROLES: LazyLock<Vec<(Scope, Color)>> = LazyLock::new(|| {
    [
        ("comment", Color::Gray),
        ("string", Color::Green),
        ("constant", Color::LightMagenta),
        ("keyword", Color::Magenta),
        ("storage", Color::Magenta),
        ("entity.name.function", Color::LightBlue),
        ("variable.function", Color::LightBlue),
        ("support.function", Color::LightBlue),
        ("entity.name", Color::Yellow),
        ("support.type", Color::Yellow),
        ("entity.other.attribute-name", Color::Cyan),
        ("variable.language", Color::Cyan),
    ]
    .map(|(name, color)| (Scope::new(name).expect("valid syntax scope"), color))
    .into()
});

fn syntax_for_path(path: &str) -> Option<&'static SyntaxReference> {
    let path = Path::new(path);
    let name = path.file_name()?.to_str()?;
    SYNTAXES
        .find_syntax_by_extension(name)
        .or_else(|| SYNTAXES.find_syntax_by_extension(path.extension()?.to_str()?))
        .filter(|syntax| syntax.name != "Plain Text")
}

#[derive(Debug)]
pub(crate) struct Run {
    pub end: usize,
    pub foreground: Color,
}

pub(crate) type Highlights = BTreeMap<usize, Vec<Run>>;

struct Parser {
    syntax: &'static SyntaxReference,
    state: ParseState,
    stack: ScopeStack,
    next: usize,
}

impl Parser {
    fn new(syntax: &'static SyntaxReference) -> Self {
        Self {
            syntax,
            state: ParseState::new(syntax),
            stack: ScopeStack::new(),
            next: 0,
        }
    }

    fn parse(&mut self, number: usize, text: &str) -> Option<Vec<Run>> {
        // A hunk gap or skipped line breaks multiline string/comment state.
        if self.next != 0 && number != self.next {
            *self = Self::new(self.syntax);
        }
        let ops = self.state.parse_line(text, &SYNTAXES).ok()?;
        let mut runs: Vec<Run> = Vec::new();
        for (range, op) in ScopeRangeIterator::new(&ops, text) {
            self.stack.apply(op).ok()?;
            if self.stack.as_slice().len() > MAX_SCOPE_DEPTH {
                return None;
            }
            if range.is_empty() {
                continue;
            }
            let foreground = self
                .stack
                .as_slice()
                .iter()
                .rev()
                .find_map(|&scope| {
                    ROLES
                        .iter()
                        .find_map(|&(prefix, color)| prefix.is_prefix_of(scope).then_some(color))
                })
                .unwrap_or(Color::Reset);
            if let Some(last) = runs.last_mut().filter(|run| run.foreground == foreground) {
                last.end = range.end;
            } else {
                runs.push(Run {
                    end: range.end,
                    foreground,
                });
            }
        }
        self.next = number + 1;
        Some(runs)
    }
}

pub(crate) struct Highlighter {
    parser: Option<Parser>,
    bytes: usize,
    count: usize,
    pub lines: Highlights,
}

impl Highlighter {
    pub fn new(path: &str) -> Self {
        Self {
            parser: syntax_for_path(path).map(Parser::new),
            bytes: 0,
            count: 0,
            lines: Highlights::new(),
        }
    }

    pub fn push(&mut self, number: usize, text: &str) {
        let Some(parser) = &mut self.parser else {
            return;
        };
        if text.len() > MAX_LINE_BYTES {
            return;
        }
        self.count += 1;
        self.bytes += text.len();
        if self.bytes > MAX_BYTES || self.count > MAX_LINES {
            self.parser = None;
            return;
        }
        match parser.parse(number, text) {
            Some(runs) => {
                self.lines.insert(number, runs);
            }
            None => self.parser = None,
        }
    }

    pub fn context<'a>(path: &str, lines: impl Iterator<Item = &'a str>) -> Highlights {
        let mut highlighter = Self::new(path);
        for (i, line) in lines.take(MAX_LINES).enumerate() {
            if highlighter.parser.is_none() {
                break;
            }
            highlighter.push(i + 1, line);
        }
        highlighter.lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_for_path_uses_only_the_filename_and_bundled_grammars() {
        for path in [
            "src/中文.RS",
            "a b/file.py",
            "app.ts",
            "Cargo.toml",
            "dir/Dockerfile",
        ] {
            assert!(syntax_for_path(path).is_some(), "{path}");
        }
        for path in ["", "notes.txt", "dir.rs/unknown", "$(echo x.rs).unknown"] {
            assert!(syntax_for_path(path).is_none(), "{path}");
        }
    }

    #[test]
    fn highlighter_keeps_multiline_state_only_across_contiguous_lines() {
        let mut syntax = Highlighter::new("lib.rs");
        syntax.push(50, "/*");
        syntax.push(51, "let x = 2;");
        syntax.push(100, "let x = 2;");
        syntax.push(101, "/*");
        syntax.push(102, &"x".repeat(MAX_LINE_BYTES + 1));
        syntax.push(103, "let x = 2;");
        assert_eq!(syntax.lines[&51][0].foreground, Color::Gray);
        assert_eq!(syntax.lines[&100][0].foreground, Color::Magenta);
        assert!(!syntax.lines.contains_key(&102));
        assert_eq!(syntax.lines[&103][0].foreground, Color::Magenta);
    }

    #[test]
    fn highlight_budgets_bound_both_short_and_long_inputs() {
        let mut syntax = Highlighter::new("lib.rs");
        for i in 1..=MAX_LINES * 2 {
            syntax.push(i, "");
        }
        assert_eq!(syntax.lines.len(), MAX_LINES);
        let line = " ".repeat(MAX_LINE_BYTES);
        let lines = Highlighter::context("lib.rs", std::iter::repeat(line.as_str()));
        assert_eq!(lines.len(), MAX_BYTES / MAX_LINE_BYTES);
    }
}
