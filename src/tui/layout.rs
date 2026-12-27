//! The computer's keyboard layout (QWERTY or AZERTY) and system (PC or Mac).
//!
//! The pad sends key positions, named after a US QWERTY keyboard (`q`, `minus`,
//! `shift-1`). The computer turns a position into a character with its own layout: on a
//! French AZERTY, the `q` position types `a`, and on a French Mac `minus` types `)`.
//! With the layout known, the editor takes the character you want, stores the position
//! that types it, and shows each cell as the character it will type.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Qwerty,
    Azerty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Pc,
    Mac,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyLayout {
    pub lang: Lang,
    pub system: System,
}

const FILE: &str = ".layout";

/// Characters of the number row and of the punctuation keys, per layout:
/// (position, character typed alone, character typed with shift).
/// Letters are handled apart: identical except the AZERTY swaps.
const QWERTY: &[(&str, char, char)] = &[
    ("grave", '`', '~'),
    ("1", '1', '!'),
    ("2", '2', '@'),
    ("3", '3', '#'),
    ("4", '4', '$'),
    ("5", '5', '%'),
    ("6", '6', '^'),
    ("7", '7', '&'),
    ("8", '8', '*'),
    ("9", '9', '('),
    ("0", '0', ')'),
    ("minus", '-', '_'),
    ("equal", '=', '+'),
    ("leftbracket", '[', '{'),
    ("rightbracket", ']', '}'),
    ("backslash", '\\', '|'),
    ("semicolon", ';', ':'),
    ("quote", '\'', '"'),
    ("comma", ',', '<'),
    ("dot", '.', '>'),
    ("slash", '/', '?'),
];

/// French AZERTY, Windows and Linux.
const AZERTY_PC: &[(&str, char, char)] = &[
    ("1", '&', '1'),
    ("2", 'é', '2'),
    ("3", '"', '3'),
    ("4", '\'', '4'),
    ("5", '(', '5'),
    ("6", '-', '6'),
    ("7", 'è', '7'),
    ("8", '_', '8'),
    ("9", 'ç', '9'),
    ("0", 'à', '0'),
    ("minus", ')', '°'),
    ("equal", '=', '+'),
    ("rightbracket", '$', '£'),
    ("quote", 'ù', '%'),
    ("backslash", '*', 'µ'),
    ("m", ',', '?'),
    ("comma", ';', '.'),
    ("dot", ':', '/'),
    ("slash", '!', '§'),
];

/// French AZERTY on a Mac.
const AZERTY_MAC: &[(&str, char, char)] = &[
    ("1", '&', '1'),
    ("2", 'é', '2'),
    ("3", '"', '3'),
    ("4", '\'', '4'),
    ("5", '(', '5'),
    ("6", '§', '6'),
    ("7", 'è', '7'),
    ("8", '!', '8'),
    ("9", 'ç', '9'),
    ("0", 'à', '0'),
    ("minus", ')', '°'),
    ("equal", '-', '_'),
    ("rightbracket", '$', '*'),
    ("quote", 'ù', '%'),
    ("backslash", '`', '£'),
    ("m", ',', '?'),
    ("comma", ';', '.'),
    ("dot", ':', '/'),
    ("slash", '=', '+'),
];

impl Default for KeyLayout {
    fn default() -> Self {
        KeyLayout { lang: Lang::Qwerty, system: if cfg!(target_os = "macos") { System::Mac } else { System::Pc } }
    }
}

impl KeyLayout {
    pub fn label(&self) -> String {
        let lang = match self.lang {
            Lang::Qwerty => "QWERTY",
            Lang::Azerty => "AZERTY",
        };
        let system = match self.system {
            System::Pc => "PC",
            System::Mac => "Mac",
        };
        format!("{lang} · {system}")
    }

    /// QWERTY PC → QWERTY Mac → AZERTY PC → AZERTY Mac → …
    pub fn next(self) -> Self {
        match (self.lang, self.system) {
            (Lang::Qwerty, System::Pc) => KeyLayout { lang: Lang::Qwerty, system: System::Mac },
            (Lang::Qwerty, System::Mac) => KeyLayout { lang: Lang::Azerty, system: System::Pc },
            (Lang::Azerty, System::Pc) => KeyLayout { lang: Lang::Azerty, system: System::Mac },
            (Lang::Azerty, System::Mac) => KeyLayout { lang: Lang::Qwerty, system: System::Pc },
        }
    }

    /// The layout saved in `dir`, else the one guessed from this computer.
    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(FILE)).ok().and_then(|text| Self::parse(&text)).unwrap_or_else(Self::detect)
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let lang = if self.lang == Lang::Azerty { "azerty" } else { "qwerty" };
        let system = if self.system == System::Mac { "mac" } else { "pc" };
        std::fs::write(dir.join(FILE), format!("{lang} {system}\n"))
    }

    fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let lang = match words.next()? {
            "azerty" => Lang::Azerty,
            "qwerty" => Lang::Qwerty,
            _ => return None,
        };
        let system = match words.next()? {
            "mac" => System::Mac,
            "pc" => System::Pc,
            _ => return None,
        };
        Some(KeyLayout { lang, system })
    }

    /// macOS: the current input source says French or not. Elsewhere: QWERTY.
    fn detect() -> Self {
        if cfg!(test) {
            // Unit tests must not depend on the machine they run on.
            return KeyLayout { lang: Lang::Qwerty, system: System::Pc };
        }
        let mut layout = Self::default();
        if cfg!(target_os = "macos") {
            let source = std::process::Command::new("defaults")
                .args(["read", "com.apple.HIToolbox", "AppleCurrentKeyboardLayoutInputSourceID"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .unwrap_or_default();
            if source.contains("French") || source.contains("Belgian") {
                layout.lang = Lang::Azerty;
            }
        }
        layout
    }

    fn table(&self) -> &'static [(&'static str, char, char)] {
        match (self.lang, self.system) {
            (Lang::Qwerty, _) => QWERTY,
            (Lang::Azerty, System::Pc) => AZERTY_PC,
            (Lang::Azerty, System::Mac) => AZERTY_MAC,
        }
    }

    /// Position (QWERTY name) of a letter key that types `lower` on this layout.
    fn letter_position(&self, lower: char) -> Option<char> {
        if !lower.is_ascii_lowercase() {
            return None;
        }
        Some(match (self.lang, lower) {
            (Lang::Azerty, 'a') => 'q',
            (Lang::Azerty, 'q') => 'a',
            (Lang::Azerty, 'z') => 'w',
            (Lang::Azerty, 'w') => 'z',
            (Lang::Azerty, 'm') => return None, // on the `semicolon` position, below
            (_, c) => c,
        })
    }

    /// The key that types `c` here: `q` for `a` on AZERTY, `shift-1` for `1`.
    pub fn position_for(&self, c: char) -> Option<String> {
        if self.lang == Lang::Azerty && c.eq_ignore_ascii_case(&'m') {
            return Some(if c == 'M' { "shift-semicolon".into() } else { "semicolon".into() });
        }
        if let Some(p) = self.letter_position(c) {
            return Some(p.to_string());
        }
        if c.is_ascii_uppercase() {
            return self.letter_position(c.to_ascii_lowercase()).map(|p| format!("shift-{p}"));
        }
        if c == ' ' {
            return Some("space".into());
        }
        for &(position, alone, shifted) in self.table() {
            if c == alone {
                return Some(position.to_string());
            }
            if c == shifted {
                return Some(format!("shift-{position}"));
            }
        }
        None
    }

    /// What a position types here: `a` for `q` on AZERTY, `1` for `shift-1`.
    pub fn char_for(&self, position: &str) -> Option<char> {
        let (shift, key) = match position.strip_prefix("shift-") {
            Some(key) => (true, key),
            None => (false, position),
        };
        if self.lang == Lang::Azerty && key == "semicolon" {
            return Some(if shift { 'M' } else { 'm' });
        }
        if let Some(&(_, alone, shifted)) = self.table().iter().find(|(p, _, _)| *p == key) {
            return Some(if shift { shifted } else { alone });
        }
        let mut chars = key.chars();
        if let (Some(c), None) = (chars.next(), chars.clone().next())
            && c.is_ascii_lowercase()
        {
            let typed = match (self.lang, c) {
                (Lang::Azerty, 'q') => 'a',
                (Lang::Azerty, 'a') => 'q',
                (Lang::Azerty, 'w') => 'z',
                (Lang::Azerty, 'z') => 'w',
                (_, c) => c,
            };
            return Some(if shift { typed.to_ascii_uppercase() } else { typed });
        }
        if key == "space" {
            return (!shift).then_some(' ');
        }
        None
    }

    /// An action as shown in the grid: `ctrl-q` reads `ctrl-a` on AZERTY, and on a Mac
    /// `win` / `alt` read `cmd` / `opt`. Anything else is shown as is.
    pub fn display(&self, action: &str) -> String {
        if action.contains([',', '(']) {
            return action.to_string();
        }
        let lower = action.to_ascii_lowercase();
        let mut parts: Vec<&str> = lower.split('-').collect();
        if parts.len() > 1 && parts.last() == Some(&"") {
            return action.to_string();
        }
        let key = parts.pop().unwrap_or_default();
        let shift = parts.contains(&"shift");
        let shown = self.char_for(&if shift { format!("shift-{key}") } else { key.to_string() });
        let mut mods: Vec<String> = parts
            .iter()
            .filter(|m| !(shown.is_some() && **m == "shift"))
            .map(|m| match (self.system, *m) {
                (System::Mac, "win" | "cmd") => "cmd".to_string(),
                (System::Mac, "alt" | "opt") => "opt".to_string(),
                (_, m) => m.to_string(),
            })
            .collect();
        mods.push(match shown {
            Some(' ') => "space".to_string(),
            Some(c) => c.to_string(),
            None => key.to_string(),
        });
        mods.join("-")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AZ_MAC: KeyLayout = KeyLayout { lang: Lang::Azerty, system: System::Mac };
    const AZ_PC: KeyLayout = KeyLayout { lang: Lang::Azerty, system: System::Pc };
    const US: KeyLayout = KeyLayout { lang: Lang::Qwerty, system: System::Pc };

    #[test]
    fn finds_the_key_that_types_a_character() {
        assert_eq!(US.position_for('a').as_deref(), Some("a"));
        assert_eq!(US.position_for('!').as_deref(), Some("shift-1"));
        assert_eq!(AZ_PC.position_for('a').as_deref(), Some("q"));
        assert_eq!(AZ_PC.position_for('m').as_deref(), Some("semicolon"));
        assert_eq!(AZ_PC.position_for('1').as_deref(), Some("shift-1"));
        assert_eq!(AZ_PC.position_for('-').as_deref(), Some("6"));
        assert_eq!(AZ_MAC.position_for('-').as_deref(), Some("equal"));
        assert_eq!(AZ_MAC.position_for('=').as_deref(), Some("slash"));
        assert_eq!(AZ_MAC.position_for('A').as_deref(), Some("shift-q"));
    }

    #[test]
    fn every_character_goes_back_to_itself() {
        for layout in [US, AZ_PC, AZ_MAC] {
            for &(position, alone, shifted) in layout.table() {
                assert_eq!(layout.char_for(position), Some(alone), "{layout:?} {position}");
                assert_eq!(layout.position_for(alone).as_deref(), Some(position), "{layout:?} {alone}");
                assert_eq!(layout.char_for(&format!("shift-{position}")), Some(shifted));
            }
            for c in 'a'..='z' {
                assert_eq!(layout.char_for(&layout.position_for(c).unwrap()), Some(c), "{layout:?} {c}");
            }
        }
    }

    #[test]
    fn shows_cells_as_the_characters_they_type() {
        assert_eq!(AZ_MAC.display("q"), "a");
        assert_eq!(AZ_MAC.display("win-q"), "cmd-a");
        assert_eq!(AZ_MAC.display("shift-1"), "1");
        assert_eq!(AZ_MAC.display("minus"), ")");
        assert_eq!(AZ_PC.display("alt-f4"), "alt-f4");
        assert_eq!(US.display("ctrl-shift-1"), "ctrl-!");
        assert_eq!(US.display("numpadplus"), "numpadplus");
        assert_eq!(US.display("volumeup"), "volumeup");
    }

    #[test]
    fn saves_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("ch57x-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        AZ_MAC.save(&dir).unwrap();
        assert_eq!(KeyLayout::load(&dir), AZ_MAC);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
