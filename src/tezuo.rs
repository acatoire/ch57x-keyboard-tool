//! TEZUO one-key button (`1209:55b3`, "USB Key Control"), a CH552 board that has
//! nothing in common with the ch57x protocols.
//!
//! It is programmed with 16-byte HID feature reports (report ID 0) on its vendor
//! interface, and unlike the ch57x pads it can be read back. Each request is
//! `magic[3] command sequence 0 offset payload[8] crc8`; the reply, read from the same
//! report, repeats the command, sequence and offset with an error code in place of the 0.
//! The 60-byte configuration is written by BEGIN, WRITE × 8 and COMMIT.
//!
//! Protocol taken from the vendor's own web configurator (https://tezuo.com.cn/key/).
//! That page polls the button while it is open: a sequence number in 64..=95 (the range
//! of the vendor's desktop application) makes it pause for about a second.

use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use hidapi::{HidApi, HidDevice};
use log::debug;
use strum::IntoEnumIterator as _;

use crate::config::{FlatLayer, KeyboardModel};
use crate::keyboard::{
    Accord, Code, KeyboardEvent, Macro, MacroOptions, MediaCode, Modifiers, MouseAction,
    MouseButtons, MouseEvent, WellKnownCode,
};

pub const VENDOR_ID: u16 = 0x1209;
pub const PRODUCT_ID: u16 = 0x55b3;
const USAGE_PAGE: u16 = 0xff00;

const FRAME_LEN: usize = 16;
const CONFIG_LEN: usize = 60;
const MACRO_LEN: usize = 32;

const MAGIC_ONE_KEY: [u8; 3] = [84, 50, 2];
const MAGIC_TEN_KEYS: [u8; 3] = [84, 78, 3];

const CMD_INFO: u8 = 1;
const CMD_READ: u8 = 2;
const CMD_BEGIN: u8 = 3;
const CMD_WRITE: u8 = 4;
const CMD_COMMIT: u8 = 5;
const CMD_STATUS: u8 = 7;

const KIND_NONE: u8 = 0;
const KIND_KEYBOARD: u8 = 1;
const KIND_MOUSE: u8 = 2;
const KIND_WHEEL: u8 = 3;
const KIND_MOVE: u8 = 4;
const KIND_MEDIA: u8 = 6;
const KIND_MACRO: u8 = 8;

const BEHAVIOR_HOLD: u8 = 0;
const BEHAVIOR_ONCE: u8 = 1;

/// Key codes the firmware accepts: `a` to `f24`.
const KEYS: std::ops::RangeInclusive<u8> = 4..=115;

type Wire = [u8; CONFIG_LEN];

// ---------- configuration bytes ----------
//
// 0       behavior (3 bits), debounce / 5 ms (5 bits, 0 = default)
// 1..9    primary action, 9..17 secondary action: kind, then 7 bytes
// 17..23  repeat, hold and double-click timings
// 23, 24  macro format, number of steps; 25..57 macro steps
// 57..60  lamp

/// The only button of a rendered config, or why it does not fit this model.
fn single_button(layers: &[FlatLayer]) -> Result<&Macro> {
    let [layer] = layers else { bail!("the tezuo button has a single layer") };
    ensure!(layer.knobs.is_empty(), "the tezuo button has no knob");
    let [button] = layer.buttons.as_slice() else { bail!("the tezuo button has a single key: use rows: 1, columns: 1") };
    button.as_ref().ok_or_else(|| anyhow!("no action is set for the button"))
}

/// Checks a config without a device.
pub fn validate(layers: &[FlatLayer]) -> Result<()> {
    encode(single_button(layers)?, &[0; CONFIG_LEN]).map(|_| ())
}

fn key_code(accord: &Accord) -> Result<u8> {
    match accord.code {
        None => Ok(0),
        Some(code) => {
            ensure!(KEYS.contains(&code.value()), "key {code} is not supported by this keyboard model");
            Ok(code.value())
        }
    }
}

/// Whether an action holds modifiers alone, which older firmwares refuse.
fn needs_pure_modifiers(action: &Macro) -> bool {
    matches!(action, Macro::Keyboard(KeyboardEvent(_, accords)) if accords.iter().any(|a| a.code.is_none()))
}

/// The configuration that runs `action`, keeping the timings and lamp of `current`.
fn encode(action: &Macro, current: &Wire) -> Result<Wire> {
    let mut wire = *current;
    let mut behavior = BEHAVIOR_HOLD;
    wire[1..17].fill(0);
    wire[23..57].fill(0);

    match action {
        Macro::Keyboard(KeyboardEvent(_, accords)) if accords.len() == 1 => {
            let accord = &accords[0];
            wire[1..4].copy_from_slice(&[KIND_KEYBOARD, key_code(accord)?, accord.modifiers.as_u8()]);
        }
        Macro::Keyboard(KeyboardEvent(options, accords)) => {
            let mut steps = vec![];
            for (i, accord) in accords.iter().enumerate() {
                match options.delay {
                    delay if i == 0 || delay == 0 => {}
                    delay @ 1..=255 => steps.extend([1, delay as u8]),
                    delay => {
                        ensure!(delay <= 60000, "the delay is limited to 60000 ms");
                        steps.push(2);
                        steps.extend(delay.to_le_bytes());
                    }
                }
                let key = key_code(accord)?;
                match accord.modifiers.as_u8() {
                    0 => steps.push(key),
                    modifiers => steps.extend([key | 0x80, modifiers]),
                }
            }
            ensure!(steps.len() <= MACRO_LEN, "macro sequence is too long: {} bytes, the button holds {MACRO_LEN}", steps.len());
            behavior = BEHAVIOR_ONCE;
            wire[1] = KIND_MACRO;
            wire[23] = 1;
            wire[24] = accords.len() as u8;
            wire[25..25 + steps.len()].copy_from_slice(&steps);
        }
        Macro::Media(code) => {
            wire[1] = KIND_MEDIA;
            wire[2..4].copy_from_slice(&(*code as u16).to_le_bytes());
        }
        Macro::Mouse(MouseEvent(_, Some(_))) => bail!("mouse actions with a modifier are not supported by this keyboard model"),
        Macro::Mouse(MouseEvent(MouseAction::Drag(..), None)) => bail!("drag is not supported by this keyboard model"),
        Macro::Mouse(MouseEvent(MouseAction::Click(buttons), None)) => {
            ensure!(!buttons.is_empty(), "buttons must be given for click macro");
            wire[1..3].copy_from_slice(&[KIND_MOUSE, buttons.as_u8()]);
        }
        Macro::Mouse(MouseEvent(MouseAction::Wheel(delta), None)) => {
            ensure!(*delta != i8::MIN, "wheel is limited to -127..127");
            wire[1..3].copy_from_slice(&[KIND_WHEEL, *delta as u8]);
        }
        Macro::Mouse(MouseEvent(MouseAction::Move(dx, dy), None)) => {
            ensure!(*dx != i8::MIN && *dy != i8::MIN, "move is limited to -127..127");
            wire[1..4].copy_from_slice(&[KIND_MOVE, *dx as u8, *dy as u8]);
        }
    }
    wire[0] = (wire[0] & !7) | behavior;
    Ok(wire)
}

fn accord(key: u8, modifiers: u8) -> Accord {
    let code = (key != 0).then(|| WellKnownCode::iter().find(|c| *c as u8 == key).map_or(Code::Custom(key), Code::WellKnown));
    Accord::new(Modifiers::from_u8(modifiers), code)
}

/// The action in a configuration, if a mapping file can express it: `encode` must give
/// the same bytes back, so anything else set from the vendor's page is never lost silently.
fn decode(wire: &Wire) -> Option<Macro> {
    let action = match wire[1] {
        KIND_KEYBOARD => Macro::Keyboard(KeyboardEvent(MacroOptions::default(), vec![accord(wire[2], wire[3])])),
        KIND_MEDIA => {
            let usage = u16::from_le_bytes([wire[2], wire[3]]);
            Macro::Media(MediaCode::iter().find(|c| *c as u16 == usage)?)
        }
        KIND_MOUSE => Macro::Mouse(MouseEvent(MouseAction::Click(MouseButtons::try_from_u8(wire[2])?), None)),
        KIND_WHEEL => Macro::Mouse(MouseEvent(MouseAction::Wheel(wire[2] as i8), None)),
        KIND_MOVE => Macro::Mouse(MouseEvent(MouseAction::Move(wire[2] as i8, wire[3] as i8), None)),
        KIND_MACRO => decode_macro(wire[24], &wire[25..57])?,
        _ => return None,
    };
    (encode(&action, wire).ok()? == *wire).then_some(action)
}

fn decode_macro(count: u8, steps: &[u8]) -> Option<Macro> {
    let mut bytes = steps.iter().copied();
    let mut delay = 0;
    let mut accords = vec![];
    for _ in 0..count {
        let mut token = bytes.next()?;
        if token == 1 || token == 2 {
            let low = bytes.next()?;
            let high = if token == 2 { bytes.next()? } else { 0 };
            delay = u16::from_le_bytes([low, high]);
            token = bytes.next()?;
        }
        accords.push(if token & 0x80 != 0 { accord(token & 0x7f, bytes.next()?) } else { accord(token, 0) });
    }
    Some(Macro::Keyboard(KeyboardEvent(MacroOptions { delay }, accords)))
}

/// A mapping file for this configuration, with its raw bytes in a comment.
fn mapping_text(wire: &Wire) -> String {
    let raw: String = wire.iter().map(|b| format!("{b:02x}")).collect();
    let mut out = format!("# Read from a tezuo button. Raw configuration:\n# {raw}\n");
    let value = match decode(wire) {
        // `Display` writes a click as `left`, which would be read back as an arrow key.
        Some(Macro::Mouse(MouseEvent(MouseAction::Click(buttons), None))) => {
            format!("\"click({})\"", itertools::Itertools::join(&mut buttons.iter(), "+"))
        }
        Some(action) => format!("\"{action}\""),
        None if wire[1] == KIND_NONE => "~".to_string(),
        None => {
            out += "# It uses settings a mapping file cannot express (tap/hold, repeat, chords…):\n";
            out += "# the button below is left empty. See it on https://tezuo.com.cn/key/\n";
            "~".to_string()
        }
    };
    out += &format!(
        "model: {}\norientation: normal\nrows: 1\ncolumns: 1\nknobs: 0\nlayers:\n  - buttons:\n      - [{value}]\n    knobs: []\n",
        KeyboardModel::Tezuo,
    );
    out
}

// ---------- frames ----------

fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ byte, |c, _| if c & 0x80 != 0 { (c << 1) ^ 7 } else { c << 1 })
    })
}

fn request(command: u8, sequence: u8, offset: u8, payload: &[u8]) -> [u8; FRAME_LEN] {
    let mut frame = [0; FRAME_LEN];
    frame[..3].copy_from_slice(&MAGIC_ONE_KEY);
    frame[3..7].copy_from_slice(&[command, sequence, 0, offset]);
    frame[7..7 + payload.len()].copy_from_slice(payload);
    frame[15] = crc8(&frame[..15]);
    frame
}

// ---------- device ----------

/// The feature report of the button. A trait so that tests can stand in for the device.
trait Link {
    fn set(&self, frame: &[u8; FRAME_LEN]) -> Result<()>;
    fn get(&self) -> Result<[u8; FRAME_LEN]>;
    fn sleep(&self, ms: u64);
}

struct Usb(HidDevice);

impl Link for Usb {
    fn set(&self, frame: &[u8; FRAME_LEN]) -> Result<()> {
        let mut report = [0; FRAME_LEN + 1];
        report[1..].copy_from_slice(frame);
        self.0.send_feature_report(&report).context("send HID feature report")
    }

    fn get(&self) -> Result<[u8; FRAME_LEN]> {
        let mut report = [0; FRAME_LEN + 1];
        let len = self.0.get_feature_report(&mut report).context("get HID feature report")?;
        ensure!(len == report.len(), "unexpected HID feature report length: {len}");
        Ok(report[1..].try_into().expect("16 bytes"))
    }

    fn sleep(&self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

struct Button<L: Link> {
    link: L,
    sequence: u8,
}

impl<L: Link> Button<L> {
    fn new(link: L) -> Self {
        Self { link, sequence: 64 }
    }

    /// The report as it stands: the reply to the last request, ours or another program's.
    fn frame(&self) -> Result<[u8; FRAME_LEN]> {
        let mut attempt = 0;
        let frame = loop {
            match self.link.get() {
                Ok(frame) => break frame,
                // Transfers stall now and then when another program talks to the button.
                Err(err) if attempt < 5 => debug!("retry after: {err:#}"),
                Err(err) => return Err(err),
            }
            attempt += 1;
            self.link.sleep(30);
        };
        debug!("got: {frame:02x?}");
        ensure!(crc8(&frame[..15]) == frame[15], "invalid checksum in the button's reply");
        ensure!(frame[..3] != MAGIC_TEN_KEYS, "the ten-key TEZUO board is not supported, only the one-key button");
        ensure!(frame[..3] == MAGIC_ONE_KEY, "this device does not answer like a TEZUO button");
        Ok(frame)
    }

    fn send(&mut self, command: u8, offset: u8, payload: &[u8]) -> Result<()> {
        self.sequence = if self.sequence >= 95 { 64 } else { self.sequence + 1 };
        let frame = request(command, self.sequence, offset, payload);
        debug!("send: {frame:02x?}");
        self.link.set(&frame)
    }

    /// Our reply, or `None` if it does not come (another program's request replaced it).
    fn reply(&self, command: u8, offset: u8, polls: u32) -> Result<Option<[u8; 8]>> {
        for _ in 0..polls {
            self.link.sleep(2);
            let frame = self.frame()?;
            if frame[3] == command && frame[4] == self.sequence {
                ensure!(frame[5] == 0, "the button refused command {command} (code {})", frame[5]);
                ensure!(frame[6] == offset, "the button answered for another offset");
                return Ok(Some(frame[7..15].try_into().expect("8 bytes")));
            }
        }
        Ok(None)
    }

    /// A request that changes nothing: sent again until its reply gets through.
    fn ask(&mut self, command: u8, offset: u8) -> Result<[u8; 8]> {
        debug_assert!([CMD_INFO, CMD_READ, CMD_STATUS].contains(&command));
        for _ in 0..25 {
            if let Err(err) = self.send(command, offset, &[]) {
                debug!("retry after: {err:#}");
                self.link.sleep(20);
                continue;
            }
            if let Some(reply) = self.reply(command, offset, 30)? {
                return Ok(reply);
            }
        }
        bail!("the button does not answer: close any other program that uses it (such as the vendor's web page)")
    }

    /// A request of the write sequence: sent once.
    fn write(&mut self, command: u8, offset: u8, payload: &[u8]) -> Result<()> {
        self.send(command, offset, payload)?;
        self.reply(command, offset, 700)?.ok_or_else(|| anyhow!("no acknowledgement for command {command}, offset {offset}"))?;
        Ok(())
    }

    fn check_info(&mut self) -> Result<()> {
        let info = self.ask(CMD_INFO, 0)?;
        ensure!(
            info[0] == 2 && (3..=5).contains(&info[1]) && info[2] == 1 && info[3] as usize == CONFIG_LEN && info[7] == 1,
            "unknown TEZUO firmware or configuration format: {info:02x?}"
        );
        Ok(())
    }

    fn read_once(&mut self) -> Result<Wire> {
        let mut wire = [0; CONFIG_LEN];
        for (i, chunk) in wire.chunks_mut(8).enumerate() {
            let reply = self.ask(CMD_READ, i as u8 * 8)?;
            chunk.copy_from_slice(&reply[..chunk.len()]);
        }
        Ok(wire)
    }

    fn read(&mut self) -> Result<Wire> {
        self.check_info()?;
        let wire = self.read_once()?;
        ensure!(wire == self.read_once()?, "two reads of the button's configuration differ");
        Ok(wire)
    }

    /// Waits until no other program talks to the button: our reply must stay in place
    /// longer than the polling period of the vendor's page.
    fn wait_until_alone(&mut self) -> Result<()> {
        for _ in 0..15 {
            self.ask(CMD_INFO, 0)?;
            self.link.sleep(180);
            let frame = self.frame()?;
            if frame[3] == CMD_INFO && frame[4] == self.sequence {
                return Ok(());
            }
        }
        bail!("another program is using the button (such as the vendor's web page): close it and try again. Nothing was written")
    }

    /// Whether the button is released, with nothing running and no fault.
    fn is_idle(&mut self) -> Result<bool> {
        let status = self.ask(CMD_STATUS, 0)?;
        let (pressed, armed, host_active) = (status[0] & 1 != 0, status[0] & 2 != 0, status[0] & 4 != 0);
        Ok(!pressed && armed && !host_active && status[4] == 0 && status[7] == 0)
    }

    /// Writes `action`. `backup` gets the current configuration first: nothing is
    /// written if it fails.
    fn program(&mut self, action: &Macro, backup: impl FnOnce(&Wire) -> Result<PathBuf>) -> Result<PathBuf> {
        let current = self.read()?;
        let wire = encode(action, &current)?;
        if needs_pure_modifiers(action) {
            let extra = self.ask(CMD_INFO, 1)?;
            ensure!(extra[..2] == *b"PM" && extra[2] >= 1, "this button's firmware cannot send modifiers without a key");
        }
        let saved = backup(&current).context("save the button's current configuration; nothing was written")?;

        self.wait_until_alone()?;
        ensure!(self.is_idle()?, "release the button and try again. Nothing was written");
        self.write_wire(&wire)
            .with_context(|| format!("the write did not complete, run `read` to see what the button holds; its previous configuration is in {}", saved.display()))?;
        Ok(saved)
    }

    fn write_wire(&mut self, wire: &Wire) -> Result<()> {
        self.write(CMD_BEGIN, 0, &[])?;
        for (i, chunk) in wire.chunks(8).enumerate() {
            self.write(CMD_WRITE, i as u8 * 8, chunk)?;
        }
        self.write(CMD_COMMIT, 0, &[1])?;
        ensure!(self.read()? == *wire, "the configuration read back is not the one sent");
        for _ in 0..50 {
            if self.ask(CMD_STATUS, 0)?[3] == 1 {
                return Ok(());
            }
            self.link.sleep(20);
        }
        bail!("the button did not confirm that the configuration is saved")
    }
}

/// Opens the vendor interface of the button. HID gives no USB address on macOS, and these
/// buttons may share a serial number, so only one may be plugged in.
fn open() -> Result<Button<Usb>> {
    let api = HidApi::new().context("start HID access")?;
    let mut paths: Vec<CString> = api
        .device_list()
        .filter(|d| d.vendor_id() == VENDOR_ID && d.product_id() == PRODUCT_ID && d.usage_page() == USAGE_PAGE)
        .map(|d| d.path().to_owned())
        .collect();
    paths.sort();
    paths.dedup();
    match paths.as_slice() {
        [] => bail!("TEZUO button not found"),
        [path] => Ok(Button::new(Usb(api.open_path(path).context("open the button's HID interface")?))),
        _ => bail!("several TEZUO buttons are plugged in: keep only the one to program"),
    }
}

/// The button's mapping, as a mapping file.
pub fn read() -> Result<String> {
    Ok(mapping_text(&open()?.read()?))
}

/// Programs the button. Returns the file its previous configuration was saved to.
pub fn upload(layers: &[FlatLayer]) -> Result<PathBuf> {
    open()?.program(single_button(layers)?, |wire| save_backup(&std::env::temp_dir(), wire))
}

fn save_backup(dir: &Path, wire: &Wire) -> Result<PathBuf> {
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let path = dir.join(format!("tezuo-before-{time}.yaml"));
    std::fs::write(&path, mapping_text(wire)).with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::config::Config;

    /// Read from a real button (firmware 2.4) as it came: `enter`, held.
    const FACTORY: &str = "00012800000000000000000000000000007800f461090000000000000000000000000000000000000000000000000000000000000000000000504001";

    fn factory() -> Wire {
        let bytes: Vec<u8> = (0..CONFIG_LEN).map(|i| u8::from_str_radix(&FACTORY[i * 2..i * 2 + 2], 16).unwrap()).collect();
        bytes.try_into().unwrap()
    }

    fn encoded(action: &str) -> Result<Wire> {
        encode(&action.parse().unwrap(), &factory())
    }

    #[test]
    fn frames_match_a_real_reply() {
        // INFO reply of the real button: `0204013c7f0f3401`.
        let frame = request(CMD_INFO, 97, 0, &[0x02, 0x04, 0x01, 0x3c, 0x7f, 0x0f, 0x34, 0x01]);
        assert_eq!(frame[..7], [84, 50, 2, 1, 97, 0, 0]);
        assert_eq!(crc8(b"123456789"), 0xf4, "CRC-8 with polynomial 7");
        assert_eq!(crc8(&frame), 0, "a frame followed by its checksum");
    }

    #[test]
    fn encodes_the_factory_action_to_the_factory_bytes() {
        assert_eq!(encoded("enter").unwrap(), factory());
    }

    #[test]
    fn encodes_each_kind_of_action_and_keeps_timings() {
        for (action, bytes) in [
            ("f13", vec![1, 104]),
            ("ctrl-shift-a", vec![1, 4, 3]),
            ("cmd", vec![1, 0, 8]),
            ("mute", vec![6, 0xe2]),
            ("webpageback", vec![6, 0x24, 0x02]),
            ("click(left+middle)", vec![2, 5]),
            ("wheel(-2)", vec![3, 254]),
            ("move(5,-5)", vec![4, 5, 251]),
        ] {
            let wire = encoded(action).unwrap();
            assert_eq!(wire[0], BEHAVIOR_HOLD, "{action}");
            assert_eq!(wire[1..1 + bytes.len()], bytes, "{action}");
            assert!(wire[1 + bytes.len()..17].iter().all(|b| *b == 0), "{action}");
            assert_eq!(wire[17..], factory()[17..], "{action}");
        }
    }

    #[test]
    fn encodes_sequences_as_macros() {
        let wire = encoded("{delay(300)}cmd-c,a").unwrap();
        assert_eq!(wire[0..3], [BEHAVIOR_ONCE, KIND_MACRO, 0]);
        assert_eq!(wire[23..32], [1, 2, 0x86, 8, 2, 0x2c, 0x01, 4, 0]);
        assert_eq!(encoded("{delay(50)}a,b").unwrap()[25..29], [4, 1, 50, 5]);
    }

    #[test]
    fn refuses_what_the_button_cannot_do() {
        for action in ["drag(left,1,1)", "ctrl-click", "wheel(-128)", "<200>"] {
            assert!(encoded(action).is_err(), "{action}");
        }
        assert!(encoded(&vec!["a"; 32].join(",")).is_ok());
        assert!(encoded(&vec!["a"; 33].join(",")).is_err());
    }

    #[test]
    fn a_configuration_read_back_gives_the_same_mapping() {
        for action in ["enter", "ctrl-shift-a", "cmd", "numpadequal", "volumeup", "click(left+right)", "wheel(-2)", "move(5,-5)", "h,e,l,l,o", "{delay(300)}cmd-c,a"] {
            let wire = encoded(action).unwrap();
            assert_eq!(decode(&wire), Some(action.parse().unwrap()), "{action}");
            let config: Config = serde_yaml::from_str(&mapping_text(&wire)).unwrap();
            assert_eq!(config.model, Some(KeyboardModel::Tezuo));
            let layers = config.render().unwrap();
            assert_eq!(single_button(&layers).unwrap(), &action.parse().unwrap(), "{action}");
        }
    }

    #[test]
    fn settings_a_mapping_cannot_express_are_reported() {
        let mut tap_hold = factory();
        tap_hold[0] = 4;
        tap_hold[9..11].copy_from_slice(&[KIND_KEYBOARD, 25]);
        assert_eq!(decode(&tap_hold), None);
        let text = mapping_text(&tap_hold);
        assert!(text.contains("cannot express"), "{text}");
        assert!(text.contains("# 0401280000"), "the raw bytes are kept: {text}");
        serde_yaml::from_str::<Config>(&text).unwrap();
    }

    #[test]
    fn only_a_single_key_mapping_fits() {
        let config = |text: &str| serde_yaml::from_str::<Config>(text).unwrap().render().unwrap();
        let head = "model: tezuo\norientation: normal\nrows: 1\nknobs: 0\n";
        assert!(validate(&config(&format!("{head}columns: 1\nlayers: [{{buttons: [[a]], knobs: []}}]"))).is_ok());
        assert!(validate(&config(&format!("{head}columns: 2\nlayers: [{{buttons: [[a, b]], knobs: []}}]"))).is_err());
        assert!(validate(&config(&format!("{head}columns: 1\nlayers: [{{buttons: [[a]], knobs: []}}, {{buttons: [[b]], knobs: []}}]"))).is_err());
    }

    /// Behaves like the button, as far as this module needs.
    struct Fake {
        report: Cell<[u8; FRAME_LEN]>,
        saved: Cell<Wire>,
        draft: RefCell<Option<Wire>>,
        commands: RefCell<Vec<u8>>,
        pressed: bool,
        /// Another program polls the button and replaces our replies while we wait.
        contended: bool,
        /// Drops one byte of what is written.
        faulty: bool,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                report: Cell::new(request(CMD_INFO, 1, 0, &[])),
                saved: Cell::new(factory()),
                draft: RefCell::new(None),
                commands: RefCell::new(vec![]),
                pressed: false,
                contended: false,
                faulty: false,
            }
        }

        fn wrote(&self) -> bool {
            self.commands.borrow().iter().any(|c| [CMD_BEGIN, CMD_WRITE, CMD_COMMIT].contains(c))
        }
    }

    impl Link for Fake {
        fn set(&self, frame: &[u8; FRAME_LEN]) -> Result<()> {
            assert_eq!(crc8(&frame[..15]), frame[15]);
            let (command, offset) = (frame[3], frame[6] as usize);
            self.commands.borrow_mut().push(command);
            let mut payload = [0; 8];
            match command {
                CMD_INFO => payload = [0x02, 0x04, 0x01, 0x3c, 0x7f, 0x0f, 0x34, 0x01],
                CMD_READ => {
                    let saved = self.saved.get();
                    let end = CONFIG_LEN.min(offset + 8);
                    payload[..end - offset].copy_from_slice(&saved[offset..end]);
                }
                CMD_BEGIN => *self.draft.borrow_mut() = Some([0; CONFIG_LEN]),
                CMD_WRITE => {
                    let end = CONFIG_LEN.min(offset + 8);
                    self.draft.borrow_mut().as_mut().expect("BEGIN first")[offset..end].copy_from_slice(&frame[7..7 + end - offset]);
                }
                CMD_COMMIT => {
                    assert_eq!(frame[7], 1);
                    let mut wire = self.draft.borrow_mut().take().expect("BEGIN first");
                    if self.faulty {
                        wire[2] = 0x04;
                    }
                    self.saved.set(wire);
                }
                CMD_STATUS => payload = [2 | self.pressed as u8, 0, 0, 1, 0, 0, 0, 0],
                other => panic!("unexpected command {other}"),
            }
            self.report.set(request(command, frame[4], frame[6], &payload));
            Ok(())
        }

        fn get(&self) -> Result<[u8; FRAME_LEN]> {
            Ok(self.report.get())
        }

        fn sleep(&self, ms: u64) {
            if self.contended && ms >= 100 {
                self.report.set(request(CMD_STATUS, 120, 0, &[2, 0, 0, 1, 0, 0, 0, 0]));
            }
        }
    }

    fn backup(_: &Wire) -> Result<PathBuf> {
        Ok("backup.yaml".into())
    }

    #[test]
    fn programs_the_button_after_saving_what_it_held() {
        let mut button = Button::new(Fake::new());
        let mut before = None;
        button.program(&"f13".parse().unwrap(), |wire| { before = Some(*wire); backup(wire) }).unwrap();
        assert_eq!(before, Some(factory()));
        assert_eq!(button.link.saved.get(), encoded("f13").unwrap());
    }

    #[test]
    fn writes_nothing_when_it_cannot_do_it_safely() {
        let action: Macro = "f13".parse().unwrap();

        let mut button = Button::new(Fake::new());
        assert!(button.program(&action, |_| bail!("disk full")).is_err());
        assert!(!button.link.wrote(), "without a backup");

        let mut button = Button::new(Fake { pressed: true, ..Fake::new() });
        assert!(button.program(&action, backup).is_err());
        assert!(!button.link.wrote(), "while the button is pressed");

        let mut button = Button::new(Fake { contended: true, ..Fake::new() });
        assert!(button.program(&action, backup).unwrap_err().to_string().contains("another program"));
        assert!(!button.link.wrote(), "while another program uses the button");

        let mut button = Button::new(Fake::new());
        assert!(button.program(&"cmd".parse().unwrap(), backup).unwrap_err().to_string().contains("modifiers"));
        assert!(!button.link.wrote(), "when the firmware cannot run the action");
    }

    #[test]
    fn a_write_that_reads_back_differently_is_an_error() {
        let mut button = Button::new(Fake { faulty: true, ..Fake::new() });
        let err = format!("{:#}", button.program(&"f13".parse().unwrap(), backup).unwrap_err());
        assert!(err.contains("backup.yaml") && err.contains("read back"), "{err}");
    }
}
