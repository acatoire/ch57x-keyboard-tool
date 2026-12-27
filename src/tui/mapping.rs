//! Mapping file as the interface edits it: every action kept as the text the user
//! typed, so a half-written action can be stored, shown and fixed. Validation goes
//! through the same `Config` parser as `validate` and `upload`.

use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;

use crate::config::Config;
use crate::keyboard::Macro;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct EditableConfig {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "default_orientation")]
    pub orientation: String,
    pub rows: u8,
    pub columns: u8,
    pub knobs: u8,
    pub layers: Vec<EditableLayer>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct EditableLayer {
    pub buttons: Vec<Vec<Option<String>>>,
    #[serde(default)]
    pub knobs: Vec<EditableKnob>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct EditableKnob {
    #[serde(default)]
    pub ccw: Option<String>,
    #[serde(default)]
    pub press: Option<String>,
    #[serde(default)]
    pub cw: Option<String>,
}

fn default_orientation() -> String {
    "normal".to_string()
}

/// The three actions of a knob, in display order.
pub const KNOB_PARTS: [&str; 3] = ["ccw", "press", "cw"];

impl EditableConfig {
    /// An empty mapping: every button and knob action unset.
    pub fn new(model: Option<String>, rows: u8, columns: u8, knobs: u8, layers: u8) -> Self {
        let layer = EditableLayer {
            buttons: vec![vec![None; columns as usize]; rows as usize],
            knobs: vec![EditableKnob::default(); knobs as usize],
        };
        Self {
            model,
            orientation: default_orientation(),
            rows,
            columns,
            knobs,
            layers: vec![layer; layers.max(1) as usize],
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        Ok(serde_yaml::from_str(text)?)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        std::fs::write(path, self.to_yaml()).with_context(|| format!("write {}", path.display()))
    }

    /// Parses the mapping the way `upload` would. Errors name the faulty layer or action.
    pub fn to_config(&self) -> Result<Config> {
        let config: Config = serde_yaml::from_str(&self.to_yaml()).context("parse mapping")?;
        Ok(config)
    }

    /// Full validation: parse plus the layout checks `upload` runs before writing.
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.layers.is_empty(), "the mapping has no layer");
        let _ = self.to_config()?.render()?;
        Ok(())
    }

    /// YAML in the style of `example-mapping.yaml`: one flow list per button row.
    pub fn to_yaml(&self) -> String {
        let mut out = String::new();
        if let Some(model) = &self.model {
            out += &format!("model: {model}\n");
        }
        out += &format!("orientation: {}\n", self.orientation);
        out += &format!("rows: {}\ncolumns: {}\nknobs: {}\n\nlayers:\n", self.rows, self.columns, self.knobs);
        for layer in &self.layers {
            out += "  - buttons:\n";
            for row in &layer.buttons {
                let cells: Vec<String> = row.iter().map(|cell| quote(cell.as_deref())).collect();
                out += &format!("      - [{}]\n", cells.join(", "));
            }
            if layer.knobs.is_empty() {
                out += "    knobs: []\n";
            } else {
                out += "    knobs:\n";
                for knob in &layer.knobs {
                    out += &format!("      - ccw: {}\n", quote(knob.ccw.as_deref()));
                    out += &format!("        press: {}\n", quote(knob.press.as_deref()));
                    out += &format!("        cw: {}\n", quote(knob.cw.as_deref()));
                }
            }
        }
        out
    }
}

impl EditableLayer {
    /// Rows of the editing grid: one per button row, then one per knob (ccw, press, cw).
    pub fn grid_rows(&self) -> usize {
        self.buttons.len() + self.knobs.len()
    }

    pub fn grid_row_len(&self, row: usize) -> usize {
        if row < self.buttons.len() {
            self.buttons[row].len()
        } else {
            KNOB_PARTS.len()
        }
    }

    pub fn cell(&self, row: usize, col: usize) -> Option<&str> {
        self.cell_ref(row, col).and_then(|c| c.as_deref())
    }

    pub fn set_cell(&mut self, row: usize, col: usize, value: Option<String>) {
        let value = value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        if let Some(cell) = self.cell_mut(row, col) {
            *cell = value;
        }
    }

    fn cell_ref(&self, row: usize, col: usize) -> Option<&Option<String>> {
        if row < self.buttons.len() {
            return self.buttons[row].get(col);
        }
        let knob = self.knobs.get(row - self.buttons.len())?;
        match col {
            0 => Some(&knob.ccw),
            1 => Some(&knob.press),
            2 => Some(&knob.cw),
            _ => None,
        }
    }

    fn cell_mut(&mut self, row: usize, col: usize) -> Option<&mut Option<String>> {
        if row < self.buttons.len() {
            return self.buttons[row].get_mut(col);
        }
        let n = self.buttons.len();
        let knob = self.knobs.get_mut(row - n)?;
        match col {
            0 => Some(&mut knob.ccw),
            1 => Some(&mut knob.press),
            2 => Some(&mut knob.cw),
            _ => None,
        }
    }
}

/// Checks one action as typed in a cell. Empty means "no action".
pub fn check_action(text: &str) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    if text.parse::<Macro>().is_ok() {
        return Ok(());
    }
    Err(match key_name_for(text) {
        Some(name) => format!("`{text}` is not a key name: the key is `{name}`"),
        None => format!("`{text}` is not a key or action name (names: Home › 3 Show keys)"),
    })
}

/// Key name for what people naturally type: a symbol (`-`, `+`, `=`), optionally
/// after modifiers (`ctrl-+`), or a common short name (`esc`, `del`).
/// Names are QWERTY key positions: on AZERTY, `minus` types `)`.
/// What a typed cell is stored as, with the computer's layout known: a character
/// becomes the key that types it there (`a` → `q` on AZERTY, `ctrl-a` → `ctrl-q`),
/// `+` `-` `*` the keypad keys, and the usual aliases their names. `None` when the text
/// is stored as typed.
pub fn key_name_typed(text: &str, layout: &super::layout::KeyLayout) -> Option<String> {
    let text = text.trim();
    let keypad = |c: char| match c {
        '+' => Some("numpadplus".to_string()),
        '-' => Some("numpadminus".to_string()),
        '*' => Some("numpadasterisk".to_string()),
        _ => None,
    };
    let one = |s: &str| {
        let mut chars = s.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        }
    };
    let (mods, last) = if let Some(prefix) = text.strip_suffix("--") {
        (Some(prefix), "-")
    } else {
        match text.rsplit_once('-') {
            Some((m, l)) if !m.is_empty() && !l.is_empty() => (Some(m), l),
            _ => (None, text),
        }
    };
    let name = match one(last) {
        Some(c) => keypad(c).or_else(|| layout.position_for(c)),
        None => None,
    };
    let name = match (mods, name) {
        (Some(mods), Some(key)) => format!("{}-{key}", mods.to_ascii_lowercase()),
        (None, Some(key)) => key,
        _ => return key_name_for(text),
    };
    (name != text && name.parse::<Macro>().is_ok()).then_some(name)
}

pub fn key_name_for(text: &str) -> Option<String> {
    let text = text.trim();
    let symbol = |s: &str| -> Option<&'static str> {
        Some(match s {
            // `+`, `-` and `*` go to the numeric keypad: those keys type the same
            // character on every layout, where `minus` / `shift-equal` are key
            // positions that type `)` / `_` on a French Mac.
            "-" => "numpadminus",
            "+" => "numpadplus",
            "*" => "numpadasterisk",
            "_" => "shift-minus",
            "=" => "equal",
            "[" => "leftbracket",
            "]" => "rightbracket",
            "\\" => "backslash",
            ";" => "semicolon",
            "'" => "quote",
            "`" => "grave",
            "," => "comma",
            "." => "dot",
            "/" => "slash",
            "?" => "shift-slash",
            "!" => "shift-1",
            " " | "spacebar" => "space",
            "esc" => "escape",
            "del" => "delete",
            "return" => "enter",
            "pgup" => "pageup",
            "pgdn" | "pgdown" => "pagedown",
            "vol+" | "volume+" => "volumeup",
            "vol-" | "volume-" => "volumedown",
            _ => return None,
        })
    };
    let lower = text.to_ascii_lowercase();
    let name = match symbol(&lower) {
        Some(name) => name.to_string(),
        None => {
            // `ctrl-+`: modifiers, then a symbol after the last separator.
            let (mods, last) = if let Some(prefix) = lower.strip_suffix("--") {
                (prefix.to_string(), "-")
            } else {
                let (mods, last) = lower.rsplit_once('-')?;
                (mods.to_string(), last)
            };
            if mods.is_empty() {
                return None;
            }
            format!("{mods}-{}", symbol(last)?)
        }
    };
    name.parse::<Macro>().is_ok().then_some(name)
}

impl EditableConfig {
    /// Replaces symbols typed as is (`+`, `-`) by their key names, in every cell.
    /// Returns what was changed, as (typed, key name).
    pub fn convert_symbols(&mut self) -> Vec<(String, String)> {
        let mut changed = vec![];
        for layer in &mut self.layers {
            for row in 0..layer.grid_rows() {
                for col in 0..layer.grid_row_len(row) {
                    let Some(text) = layer.cell(row, col).map(str::to_string) else { continue };
                    if check_action(&text).is_ok() {
                        continue;
                    }
                    if let Some(name) = key_name_for(&text) {
                        layer.set_cell(row, col, Some(name.clone()));
                        changed.push((text, name));
                    }
                }
            }
        }
        changed
    }

    /// Cells (layer, row, col) whose action differs from `other`, the mapping last
    /// sent to the pad. A cell missing on one side counts as empty there, so a change of
    /// layout or of layer count shows up as the cells it adds or drops.
    pub fn diff_cells(&self, other: &EditableConfig) -> Vec<(usize, usize, usize)> {
        let mut out = vec![];
        let empty = EditableLayer { buttons: vec![], knobs: vec![] };
        for l in 0..self.layers.len().max(other.layers.len()) {
            let a = self.layers.get(l).unwrap_or(&empty);
            let b = other.layers.get(l).unwrap_or(&empty);
            for row in 0..a.grid_rows().max(b.grid_rows()) {
                let len = |layer: &EditableLayer| if row < layer.grid_rows() { layer.grid_row_len(row) } else { 0 };
                for col in 0..len(a).max(len(b)) {
                    let in_a = if col < len(a) { a.cell(row, col) } else { None };
                    let in_b = if col < len(b) { b.cell(row, col) } else { None };
                    if in_a != in_b {
                        out.push((l, row, col));
                    }
                }
            }
        }
        out
    }

    /// First action that does not parse, as "Layer 1 · knob 1 ccw: `+` is not...".
    pub fn first_invalid(&self) -> Option<String> {
        for (l, layer) in self.layers.iter().enumerate() {
            for row in 0..layer.grid_rows() {
                for col in 0..layer.grid_row_len(row) {
                    if let Some(Err(err)) = layer.cell(row, col).map(check_action) {
                        let place = if row < layer.buttons.len() {
                            format!("button row {} col {}", row + 1, col + 1)
                        } else {
                            format!("knob {} {}", row - layer.buttons.len() + 1, KNOB_PARTS.get(col).unwrap_or(&"?"))
                        };
                        return Some(format!("Layer {} · {place}: {err}", l + 1));
                    }
                }
            }
        }
        None
    }
}

fn quote(value: Option<&str>) -> String {
    match value {
        None => "null".to_string(),
        Some(v) => format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
model: ch57x-2
orientation: normal
rows: 1
columns: 3
knobs: 1
layers:
  - buttons:
      - ["b", "ctrl-c", null]
    knobs:
      - ccw: "volumedown"
        press: "mute"
        cw: "volumeup"
"#;

    #[test]
    fn round_trips_through_yaml() {
        let config = EditableConfig::parse(SAMPLE).unwrap();
        assert_eq!(config.layers[0].buttons[0], vec![Some("b".into()), Some("ctrl-c".into()), None]);
        let again = EditableConfig::parse(&config.to_yaml()).unwrap();
        assert_eq!(config, again);
        config.validate().unwrap();
    }

    #[test]
    fn new_config_has_the_requested_shape_and_validates() {
        let config = EditableConfig::new(Some("ch57x-2".into()), 1, 3, 1, 3);
        assert_eq!(config.layers.len(), 3);
        assert_eq!(config.layers[0].grid_rows(), 2);
        assert_eq!(config.layers[0].grid_row_len(0), 3);
        assert_eq!(config.layers[0].grid_row_len(1), 3);
        config.validate().unwrap();
    }

    #[test]
    fn edits_buttons_and_knob_parts() {
        let mut config = EditableConfig::parse(SAMPLE).unwrap();
        let layer = &mut config.layers[0];
        layer.set_cell(0, 2, Some(" d ".into()));
        layer.set_cell(1, 1, Some("play".into()));
        layer.set_cell(0, 0, Some("   ".into()));
        assert_eq!(layer.cell(0, 2), Some("d"));
        assert_eq!(layer.knobs[0].press.as_deref(), Some("play"));
        // Blank text clears the action.
        assert_eq!(layer.cell(0, 0), None);
    }

    #[test]
    fn quotes_survive_yaml() {
        let mut config = EditableConfig::new(None, 1, 1, 0, 1);
        config.layers[0].set_cell(0, 0, Some(r#"shift-"quoted"\"#.into()));
        let again = EditableConfig::parse(&config.to_yaml()).unwrap();
        assert_eq!(again.layers[0].cell(0, 0), Some(r#"shift-"quoted"\"#));
    }

    #[test]
    fn reports_bad_actions() {
        assert!(check_action("ctrl-a").is_ok());
        assert!(check_action("").is_ok());
        assert!(check_action("notakey").is_err());

        let mut config = EditableConfig::parse(SAMPLE).unwrap();
        config.layers[0].set_cell(0, 0, Some("notakey".into()));
        assert!(config.validate().is_err());
    }

    #[test]
    fn stores_typed_characters_as_the_keys_that_type_them() {
        use super::super::layout::{KeyLayout, Lang, System};
        let az_mac = KeyLayout { lang: Lang::Azerty, system: System::Mac };
        let us = KeyLayout { lang: Lang::Qwerty, system: System::Pc };
        assert_eq!(key_name_typed("a", &az_mac).as_deref(), Some("q"));
        assert_eq!(key_name_typed("cmd-a", &az_mac).as_deref(), Some("cmd-q"));
        assert_eq!(key_name_typed("1", &az_mac).as_deref(), Some("shift-1"));
        assert_eq!(key_name_typed("+", &az_mac).as_deref(), Some("numpadplus"));
        assert_eq!(key_name_typed("cmd--", &az_mac).as_deref(), Some("cmd-numpadminus"));
        assert_eq!(key_name_typed("a", &us), None, "already its own key");
        assert_eq!(key_name_typed("ctrl-!", &us).as_deref(), Some("ctrl-shift-1"));
        assert_eq!(key_name_typed("volumeup", &az_mac), None);
        assert_eq!(key_name_typed("esc", &az_mac).as_deref(), Some("escape"));
    }

    #[test]
    fn suggests_key_names_for_symbols() {
        // Red if `+` / `-` go back to the QWERTY positions (`shift-equal`, `minus`).
        assert_eq!(key_name_for("+").as_deref(), Some("numpadplus"));
        assert_eq!(key_name_for("-").as_deref(), Some("numpadminus"));
        assert_eq!(key_name_for("ctrl-+").as_deref(), Some("ctrl-numpadplus"));
        assert_eq!(key_name_for("cmd--").as_deref(), Some("cmd-numpadminus"));
        assert_eq!(key_name_for("ESC").as_deref(), Some("escape"));
        assert_eq!(key_name_for("-g"), None);
        assert_eq!(key_name_for("b"), None, "already a key name: nothing to suggest");
        assert!(check_action("+").unwrap_err().contains("numpadplus"));
    }

    #[test]
    fn converts_symbols_in_a_loaded_file() {
        let mut config = EditableConfig::new(None, 1, 3, 1, 1);
        config.layers[0].set_cell(1, 0, Some("+".into()));
        config.layers[0].set_cell(1, 2, Some("-".into()));
        config.layers[0].set_cell(0, 0, Some("-g".into()));
        let changed = config.convert_symbols();
        assert_eq!(changed, vec![("+".to_string(), "numpadplus".to_string()), ("-".to_string(), "numpadminus".to_string())]);
        assert_eq!(config.layers[0].knobs[0].cw.as_deref(), Some("numpadminus"));
        assert_eq!(config.layers[0].cell(0, 0), Some("-g"), "no guess for what has no key name");
    }

    #[test]
    fn lists_the_cells_that_differ_from_what_was_uploaded() {
        let mut uploaded = EditableConfig::new(None, 1, 3, 1, 1);
        uploaded.layers[0].set_cell(0, 0, Some("a".into()));
        let mut current = uploaded.clone();
        assert!(current.diff_cells(&uploaded).is_empty());
        current.layers[0].set_cell(0, 2, Some("c".into()));
        current.layers[0].set_cell(1, 1, Some("mute".into()));
        assert_eq!(current.diff_cells(&uploaded), vec![(0, 0, 2), (0, 1, 1)]);
        // An added layer counts by its filled cells only.
        let mut more = uploaded.clone();
        more.layers.push(EditableLayer { buttons: vec![vec![Some("x".into()), None, None]], knobs: vec![] });
        assert_eq!(more.diff_cells(&uploaded), vec![(1, 0, 0)]);
    }

    #[test]
    fn names_the_first_invalid_cell() {
        let mut config = EditableConfig::new(None, 1, 3, 1, 1);
        assert_eq!(config.first_invalid(), None);
        config.layers[0].set_cell(1, 0, Some("+".into()));
        let message = config.first_invalid().unwrap();
        assert!(message.starts_with("Layer 1 · knob 1 ccw: `+`"), "{message}");
    }

    #[test]
    fn reports_wrong_layout() {
        let mut config = EditableConfig::parse(SAMPLE).unwrap();
        config.columns = 4;
        assert!(config.validate().is_err());
    }

    #[test]
    fn button_behaviors_can_be_typed_saved_and_shown() {
        use super::super::layout::{KeyLayout, Lang, System};
        let layout = KeyLayout { lang: Lang::Azerty, system: System::Mac };
        for action in ["taphold(enter; cmd-c; 400)", "double(a; b)", "repeat(down; 60; 10)", "taphold(enter; once(backspace); 500)"] {
            assert_eq!(check_action(action), Ok(()));
            assert_eq!(key_name_typed(action, &layout), None, "stored as typed");
            assert_eq!(layout.display(action), action);
            let mut config = EditableConfig::new(Some("tezuo".into()), 1, 1, 0, 1);
            config.layers[0].set_cell(0, 0, Some(action.into()));
            assert!(config.validate().is_ok(), "{action}");
            let mut other = config.clone();
            other.model = Some("ch57x-2".into());
            assert!(other.validate().is_err(), "{action}");
        }
    }
}
