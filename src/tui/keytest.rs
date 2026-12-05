//! Test area of the editor: turns what the terminal receives into the tool's action
//! names, so a key press can be matched against the cells of the mapping.
//!
//! A terminal only sees part of what a keyboard sends: media keys (volume, play...)
//! never reach it, and it reports the character the OS layout produced, not the key
//! position (`q` in a mapping types `a` on AZERTY).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

/// A key press as an action name (`b`, `ctrl-c`, `shift-f4`, `enter`).
pub fn key_action(key: KeyEvent) -> Option<String> {
    let mut modifiers = vec![];
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        modifiers.push("ctrl");
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        modifiers.push("alt");
    }
    if key.modifiers.contains(KeyModifiers::SUPER) {
        modifiers.push("win");
    }
    let name = match key.code {
        KeyCode::Char(c) => {
            if c.is_ascii_uppercase() {
                modifiers.push("shift");
            } else if key.modifiers.contains(KeyModifiers::SHIFT) && !c.is_ascii_alphanumeric() {
                // Shifted symbol: the terminal already gives the shifted character.
            } else if key.modifiers.contains(KeyModifiers::SHIFT) {
                modifiers.push("shift");
            }
            char_name(c.to_ascii_lowercase())
        }
        KeyCode::BackTab => {
            modifiers.push("shift");
            "tab".to_string()
        }
        other => {
            if key.modifiers.contains(KeyModifiers::SHIFT) {
                modifiers.push("shift");
            }
            match other {
                KeyCode::Enter => "enter".to_string(),
                KeyCode::Tab => "tab".to_string(),
                KeyCode::Backspace => "backspace".to_string(),
                KeyCode::Delete => "delete".to_string(),
                KeyCode::Insert => "insert".to_string(),
                KeyCode::Home => "home".to_string(),
                KeyCode::End => "end".to_string(),
                KeyCode::PageUp => "pageup".to_string(),
                KeyCode::PageDown => "pagedown".to_string(),
                KeyCode::Up => "up".to_string(),
                KeyCode::Down => "down".to_string(),
                KeyCode::Left => "left".to_string(),
                KeyCode::Right => "right".to_string(),
                KeyCode::Esc => "escape".to_string(),
                KeyCode::CapsLock => "capslock".to_string(),
                KeyCode::F(n) => format!("f{n}"),
                _ => return None,
            }
        }
    };
    modifiers.push(&name);
    Some(modifiers.join("-"))
}

/// A mouse click or wheel step as an action name.
pub fn mouse_action(mouse: MouseEvent) -> Option<String> {
    let name = match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => "click",
        MouseEventKind::Down(MouseButton::Right) => "rclick",
        MouseEventKind::Down(MouseButton::Middle) => "mclick",
        MouseEventKind::ScrollUp => "wheelup",
        MouseEventKind::ScrollDown => "wheeldown",
        _ => return None,
    };
    let mut modifiers = vec![];
    if mouse.modifiers.contains(KeyModifiers::CONTROL) {
        modifiers.push("ctrl");
    }
    if mouse.modifiers.contains(KeyModifiers::ALT) {
        modifiers.push("alt");
    }
    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
        modifiers.push("shift");
    }
    modifiers.push(name);
    Some(modifiers.join("-"))
}

fn char_name(c: char) -> String {
    match c {
        ' ' => "space",
        '-' => "minus",
        '=' => "equal",
        '[' => "leftbracket",
        ']' => "rightbracket",
        '\\' => "backslash",
        ';' => "semicolon",
        '\'' => "quote",
        '`' => "grave",
        ',' => "comma",
        '.' => "dot",
        '/' => "slash",
        other => return other.to_string(),
    }
    .to_string()
}

/// Comparable form of an action: lower case, aliases resolved, modifiers sorted.
/// For a sequence (`a,b`) only its first chord counts: that is what arrives first.
pub fn normalize(action: &str) -> String {
    let first = action.trim().to_ascii_lowercase();
    let first = first.split(',').next().unwrap_or_default().trim().to_string();
    let first = match first.as_str() {
        "click(left)" => "click".to_string(),
        "click(right)" => "rclick".to_string(),
        "click(middle)" => "mclick".to_string(),
        "esc" => "escape".to_string(),
        _ => first,
    };
    let mut parts: Vec<String> = first.split('-').map(str::to_string).collect();
    let Some(key) = parts.pop() else { return first };
    let mut modifiers: Vec<String> = parts
        .into_iter()
        .map(|m| match m.as_str() {
            "opt" | "ralt" | "ropt" => "alt".to_string(),
            "cmd" | "rwin" | "rcmd" => "win".to_string(),
            "rctrl" => "ctrl".to_string(),
            "rshift" => "shift".to_string(),
            _ => m,
        })
        .collect();
    modifiers.sort();
    modifiers.dedup();
    modifiers.push(key);
    modifiers.join("-")
}

/// Media actions cannot be seen from a terminal; the test area says so.
pub fn is_media(action: &str) -> bool {
    const MEDIA: &[&str] = &[
        "screenbrightnessup", "screenbrightnessdown", "next", "previous", "prev", "stop", "play", "mute",
        "volumeup", "volumedown", "favorites", "calculator", "screenlock", "webpagehome", "webpageback",
        "webpageforward",
    ];
    MEDIA.contains(&normalize(action).as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn names_key_presses_like_the_mapping_does() {
        assert_eq!(key_action(key(KeyCode::Char('b'), KeyModifiers::NONE)).unwrap(), "b");
        assert_eq!(key_action(key(KeyCode::Char('c'), KeyModifiers::CONTROL)).unwrap(), "ctrl-c");
        assert_eq!(key_action(key(KeyCode::Char('B'), KeyModifiers::SHIFT)).unwrap(), "shift-b");
        assert_eq!(key_action(key(KeyCode::Char(' '), KeyModifiers::NONE)).unwrap(), "space");
        assert_eq!(key_action(key(KeyCode::F(4), KeyModifiers::ALT)).unwrap(), "alt-f4");
        assert_eq!(key_action(key(KeyCode::Enter, KeyModifiers::NONE)).unwrap(), "enter");
    }

    #[test]
    fn matches_whatever_order_and_alias_the_mapping_uses() {
        assert_eq!(normalize("Shift-Ctrl-A"), normalize("ctrl-shift-a"));
        assert_eq!(normalize("opt-tab"), "alt-tab");
        assert_eq!(normalize("cmd-c"), normalize("win-c"));
        assert_eq!(normalize("ctrl-a,ctrl-b"), "ctrl-a");
        assert_eq!(normalize(&key_action(key(KeyCode::Char('c'), KeyModifiers::CONTROL)).unwrap()), normalize("ctrl-c"));
    }

    #[test]
    fn knows_media_keys() {
        assert!(is_media("volumeup"));
        assert!(is_media("Mute"));
        assert!(!is_media("m"));
    }

    #[test]
    fn names_mouse_events() {
        let event = MouseEvent { kind: MouseEventKind::ScrollUp, column: 0, row: 0, modifiers: KeyModifiers::NONE };
        assert_eq!(mouse_action(event).unwrap(), "wheelup");
        let event = MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 0, row: 0, modifiers: KeyModifiers::CONTROL };
        assert_eq!(mouse_action(event).unwrap(), "ctrl-click");
    }
}
