//! Test area of the editor: turns what the terminal receives into the tool's action
//! names, so a key press can be matched against the cells of the mapping.
//!
//! A terminal only sees part of what a keyboard sends: media keys (volume, play...)
//! never reach it, and it reports the character the OS layout produced, not the key
//! position (`q` in a mapping types `a` on AZERTY).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use super::layout::KeyLayout;

/// A key press as an action name (`b`, `ctrl-c`, `shift-f4`, `enter`). A character
/// becomes the key that types it on `layout` (`a` on AZERTY → `q`).
pub fn key_action(key: KeyEvent, layout: &KeyLayout) -> Option<String> {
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
        KeyCode::Char(c) if layout.position_for(c).is_some() => {
            let position = layout.position_for(c).unwrap_or_default();
            match position.strip_prefix("shift-") {
                Some(key) => {
                    modifiers.push("shift");
                    key.to_string()
                }
                None => position,
            }
        }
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
/// A keypad key becomes the key that types the same character on `layout`.
pub fn normalize(action: &str, layout: &KeyLayout) -> String {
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
    // A keypad key reaches the terminal as the character it types.
    let typed = match key.as_str() {
        "numpadplus" => Some('+'),
        "numpadminus" => Some('-'),
        "numpadasterisk" => Some('*'),
        "numpadslash" => Some('/'),
        "numpaddot" => Some('.'),
        "numpadequal" => Some('='),
        k => k.strip_prefix("numpad").and_then(|d| d.parse::<u8>().ok()).filter(|d| *d < 10).map(|d| (b'0' + d) as char),
    };
    let key = match typed.and_then(|c| layout.position_for(c)) {
        Some(position) => match position.strip_prefix("shift-") {
            Some(rest) => {
                parts.push("shift".to_string());
                rest.to_string()
            }
            None => position,
        },
        None if key == "numpadenter" => "enter".to_string(),
        None => key,
    };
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
    MEDIA.contains(&normalize(action, &KeyLayout::default()).as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::layout::{Lang, System};

    const US: KeyLayout = KeyLayout { lang: Lang::Qwerty, system: System::Pc };
    const AZ_MAC: KeyLayout = KeyLayout { lang: Lang::Azerty, system: System::Mac };

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn names_key_presses_like_the_mapping_does() {
        assert_eq!(key_action(key(KeyCode::Char('b'), KeyModifiers::NONE), &US).unwrap(), "b");
        assert_eq!(key_action(key(KeyCode::Char('c'), KeyModifiers::CONTROL), &US).unwrap(), "ctrl-c");
        assert_eq!(key_action(key(KeyCode::Char('B'), KeyModifiers::SHIFT), &US).unwrap(), "shift-b");
        assert_eq!(key_action(key(KeyCode::Char(' '), KeyModifiers::NONE), &US).unwrap(), "space");
        assert_eq!(key_action(key(KeyCode::F(4), KeyModifiers::ALT), &US).unwrap(), "alt-f4");
        assert_eq!(key_action(key(KeyCode::Enter, KeyModifiers::NONE), &US).unwrap(), "enter");
    }

    #[test]
    fn matches_whatever_order_and_alias_the_mapping_uses() {
        assert_eq!(normalize("Shift-Ctrl-A", &US), normalize("ctrl-shift-a", &US));
        assert_eq!(normalize("opt-tab", &US), "alt-tab");
        assert_eq!(normalize("cmd-c", &US), normalize("win-c", &US));
        assert_eq!(normalize("ctrl-a,ctrl-b", &US), "ctrl-a");
        // The keypad arrives as the characters it types.
        let plus = KeyEvent::new(KeyCode::Char('+'), KeyModifiers::SHIFT);
        assert_eq!(normalize(&key_action(plus, &US).unwrap(), &US), normalize("numpadplus", &US));
        assert_eq!(normalize(&key_action(key(KeyCode::Char('-'), KeyModifiers::NONE), &US).unwrap(), &US), normalize("numpadminus", &US));
        assert_eq!(normalize("numpad7", &US), "7");
        assert_eq!(normalize(&key_action(key(KeyCode::Char('c'), KeyModifiers::CONTROL), &US).unwrap(), &US), normalize("ctrl-c", &US));
    }

    #[test]
    fn reads_what_arrives_with_the_chosen_layout() {
        // On a French Mac, pressing the pad's `q` key types `a`: it matches the cell `q`.
        assert_eq!(key_action(key(KeyCode::Char('a'), KeyModifiers::NONE), &AZ_MAC).unwrap(), "q");
        assert_eq!(key_action(key(KeyCode::Char('a'), KeyModifiers::SUPER), &AZ_MAC).unwrap(), "win-q");
        assert_eq!(key_action(key(KeyCode::Char('1'), KeyModifiers::SHIFT), &AZ_MAC).unwrap(), "shift-1");
        // `numpadplus` types `+`, which a French Mac types with shift and `slash`.
        let plus = key_action(key(KeyCode::Char('+'), KeyModifiers::SHIFT), &AZ_MAC).unwrap();
        assert_eq!(normalize(&plus, &AZ_MAC), normalize("numpadplus", &AZ_MAC));
        assert_eq!(normalize("numpadplus", &AZ_MAC), "shift-slash");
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
