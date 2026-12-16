//! Shared key interpretation. The focused view owns actions and their precedence.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Use for navigation commands only. Editors receive the original key event.
pub(crate) fn navigation_key(key: KeyEvent) -> Option<KeyCode> {
    if matches!(key.code, KeyCode::BackTab | KeyCode::Tab) && key.modifiers == KeyModifiers::SHIFT {
        return Some(KeyCode::BackTab);
    }
    if !key.modifiers.is_empty() {
        return None;
    }
    Some(match key.code {
        KeyCode::Char('j') => KeyCode::Down,
        KeyCode::Char('k') => KeyCode::Up,
        code => code,
    })
}

pub(crate) fn parse_binding(binding: &str) -> Option<(KeyCode, KeyModifiers)> {
    let mut modifiers = KeyModifiers::NONE;
    let mut code = None;
    for token in binding.to_ascii_lowercase().split('+') {
        let modifier = match token {
            "ctrl" | "control" => KeyModifiers::CONTROL,
            "alt" => KeyModifiers::ALT,
            "shift" => KeyModifiers::SHIFT,
            "cmd" | "super" => KeyModifiers::SUPER,
            _ if code.is_some() => return None,
            _ => {
                code = Some(match token {
                    "enter" => KeyCode::Enter,
                    "space" => KeyCode::Char(' '),
                    _ if token.len() == 1 => KeyCode::Char(token.chars().next()?),
                    _ => KeyCode::F(token.strip_prefix('f')?.parse().ok()?),
                });
                continue;
            }
        };
        if modifiers.contains(modifier) {
            return None;
        }
        modifiers.insert(modifier);
    }
    Some((code?, modifiers))
}

/// Compare one complete binding, including modifiers. Some terminals encode
/// Shift+D as a bare capital D rather than reporting a separate Shift flag.
pub fn key_matches(event: KeyEvent, binding: &str) -> bool {
    let mut modifiers = event.modifiers;
    let code = match event.code {
        KeyCode::Char(ch) => {
            if ch.is_ascii_uppercase() && modifiers.is_empty() {
                modifiers = KeyModifiers::SHIFT;
            }
            KeyCode::Char(ch.to_ascii_lowercase())
        }
        code => code,
    };
    parse_binding(binding) == Some((code, modifiers))
}
