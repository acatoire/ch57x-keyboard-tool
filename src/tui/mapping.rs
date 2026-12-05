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
    text.parse::<Macro>().map(|_| ()).map_err(|e| e.to_string())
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
    fn reports_wrong_layout() {
        let mut config = EditableConfig::parse(SAMPLE).unwrap();
        config.columns = 4;
        assert!(config.validate().is_err());
    }
}
