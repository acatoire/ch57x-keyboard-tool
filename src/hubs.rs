//! USB hubs for the `list` command: how each one is powered, what is plugged into its
//! ports, and the per-port error counters the OS keeps (connects, enumeration failures,
//! over-currents). A keyboard that lights up but never shows in `list` usually shows
//! up here first: no connect at all, failed enumerations, or an over-current.

use std::collections::BTreeMap;

use anyhow::{Context as _, Result};
use itertools::Itertools as _;
use rusb::{Speed, UsbContext as _};
use serde::Serialize;

use crate::config::KeyboardModel;

const HUB_CLASS: u8 = 0x09;

#[derive(Serialize)]
pub struct ListedHub {
    pub bus: u8,
    pub address: u8,
    pub port_path: Option<String>,
    pub vendor_id: String,
    pub product_id: String,
    pub product: Option<String>,
    pub speed: String,
    /// Declared by the hub in its configuration: true when it can run from its own supply.
    pub self_powered: Option<bool>,
    /// Current the hub declares it draws from upstream, in mA.
    pub max_power_ma: Option<u16>,
    /// Power budget the OS gives the hub's ports, in mA (macOS: `kUSBHubPowerSupply`).
    pub power_supply_ma: Option<u32>,
    pub ports: Vec<HubPort>,
}

#[derive(Serialize, Default, Clone)]
pub struct HubPort {
    pub number: u8,
    /// Device plugged in now, as `vid:pid name`.
    pub device: Option<String>,
    pub connect_count: Option<u32>,
    pub enumeration_failures: Option<u32>,
    pub address_failures: Option<u32>,
    pub over_currents: Option<u32>,
}

impl HubPort {
    fn has_errors(&self) -> bool {
        self.enumeration_failures.unwrap_or(0) > 0
            || self.address_failures.unwrap_or(0) > 0
            || self.over_currents.unwrap_or(0) > 0
    }
}

/// Every USB hub the system shows, root hubs excepted.
pub fn list_hubs() -> Result<Vec<ListedHub>> {
    let options = vec![
        #[cfg(windows)] rusb::UsbOption::use_usbdk(),
    ];
    let usb_context = rusb::Context::with_options(&options)?;
    let devices = usb_context.devices().context("get USB device list")?;

    // Everything plugged in, by port path, to name what sits on each hub port.
    let mut plugged: BTreeMap<String, String> = BTreeMap::new();
    for device in devices.iter() {
        let (Ok(desc), Some(path)) = (device.device_descriptor(), port_path(&device)) else { continue };
        plugged.insert(path, device_label(&device, &desc));
    }

    let os_ports = os_port_stats();
    let os_supply = os_hub_supply();

    let mut hubs = vec![];
    for device in devices.iter() {
        let Ok(desc) = device.device_descriptor() else { continue };
        if desc.class_code() != HUB_CLASS {
            continue;
        }
        let Some(path) = port_path(&device) else { continue };
        let config = device.config_descriptor(0).ok();

        // Ports: those the OS reports, plus any port with a device on it.
        let mut ports: BTreeMap<u8, HubPort> = os_ports
            .iter()
            .filter_map(|(port_path, stats)| {
                let (parent, number) = split_port_path(port_path)?;
                (parent == path).then(|| (number, HubPort { number, ..stats.clone() }))
            })
            .collect();
        for (child, label) in &plugged {
            if let Some((parent, number)) = split_port_path(child)
                && parent == path
            {
                ports.entry(number).or_insert_with(|| HubPort { number, ..Default::default() }).device = Some(label.clone());
            }
        }

        hubs.push(ListedHub {
            bus: device.bus_number(),
            address: device.address(),
            port_path: Some(path.clone()),
            vendor_id: format!("0x{:04x}", desc.vendor_id()),
            product_id: format!("0x{:04x}", desc.product_id()),
            product: read_product(&device, &desc),
            speed: speed_name(device.speed()).to_string(),
            self_powered: config.as_ref().map(|c| c.self_powered()),
            max_power_ma: config.as_ref().map(|c| c.max_power()),
            power_supply_ma: os_supply.get(&path).copied(),
            ports: ports.into_values().collect(),
        });
    }
    hubs.sort_by(|a, b| a.port_path.cmp(&b.port_path));
    Ok(hubs)
}

pub fn hubs_text(hubs: &[ListedHub], advanced: bool) -> String {
    if hubs.is_empty() {
        return "No USB hub between the computer and the devices.\n".to_string();
    }
    if advanced { advanced_text(hubs) } else { simple_text(hubs) }
}

/// Each hub on one line, then what is plugged in and any port with errors.
fn simple_text(hubs: &[ListedHub]) -> String {
    let mut out = String::new();
    for hub in hubs {
        let power = match hub.self_powered {
            Some(true) => "self-powered",
            Some(false) => "bus-powered",
            None => "",
        };
        out += &format!(
            "{}  port {}  {}\n",
            hub.product.as_deref().unwrap_or("USB hub"),
            hub.port_path.as_deref().unwrap_or("-"),
            power,
        );
        for port in &hub.ports {
            if port.device.is_none() && !port.has_errors() {
                continue;
            }
            let mut errors = vec![];
            for (name, value) in [
                ("enumeration failures", port.enumeration_failures),
                ("address failures", port.address_failures),
                ("over-currents", port.over_currents),
            ] {
                if let Some(n) = value.filter(|&n| n > 0) {
                    errors.push(format!("{n} {name}"));
                }
            }
            let errors = if errors.is_empty() { String::new() } else { format!("  ⚠ {}", errors.join(", ")) };
            out += &format!("  {}: {}{}\n", port.number, port.device.as_deref().unwrap_or("(empty)"), errors);
        }
    }
    if hubs.iter().flat_map(|h| &h.ports).any(HubPort::has_errors) {
        out += "⚠ Suspect the cable, the device's USB connector, or not enough power on that hub.\n";
    }
    out
}

/// Power and every port with its counters (`list --advanced`).
fn advanced_text(hubs: &[ListedHub]) -> String {
    let mut out = String::new();
    for hub in hubs {
        out += &format!(
            "{}:{}  {}  port path {}  {}\n",
            hub.vendor_id.trim_start_matches("0x"),
            hub.product_id.trim_start_matches("0x"),
            hub.product.as_deref().unwrap_or("USB hub"),
            hub.port_path.as_deref().unwrap_or("-"),
            hub.speed,
        );
        let mut power = vec![];
        match hub.self_powered {
            Some(true) => power.push("self-powered (can use its own supply)".to_string()),
            Some(false) => power.push("bus-powered (takes all its power from upstream)".to_string()),
            None => {}
        }
        if let Some(ma) = hub.max_power_ma {
            power.push(format!("draws up to {ma} mA upstream"));
        }
        if let Some(ma) = hub.power_supply_ma {
            power.push(format!("port power budget {ma} mA"));
        }
        if !power.is_empty() {
            out += &format!("  power: {}\n", power.join(", "));
        }
        for port in &hub.ports {
            // Connects always; error counters only when not zero, to keep the line short.
            let mut counters = vec![];
            if let Some(n) = port.connect_count {
                counters.push(format!("connects {n}"));
            }
            for (name, value) in [
                ("enumeration failures", port.enumeration_failures),
                ("address failures", port.address_failures),
                ("over-currents", port.over_currents),
            ] {
                if let Some(n) = value.filter(|&n| n > 0) {
                    counters.push(format!("{name} {n}"));
                }
            }
            if !counters.is_empty() && !port.has_errors() && port.over_currents.is_some() {
                counters.push("no error".to_string());
            }
            let warn = if port.has_errors() { "  ⚠" } else { "" };
            out += &format!(
                "  port {}: {:<34} {}{}\n",
                port.number,
                port.device.as_deref().unwrap_or("(empty)"),
                counters.join(", "),
                warn,
            );
        }
        out += "\n";
    }
    if hubs.iter().flat_map(|h| &h.ports).any(HubPort::has_errors) {
        out += "⚠ A port failed to enumerate a device or cut its power (over-current): suspect the cable,\n";
        out += "  the device's USB connector, or not enough power on that hub (try its own power supply).\n";
    }
    if hubs.iter().flat_map(|h| &h.ports).any(|p| p.connect_count.is_some()) {
        out += "Counters run since the hub was last plugged in or reset. A device that lights up but adds\n";
        out += "no connect never reached USB: suspect power, the cable or the device itself.\n";
    }
    out
}

fn device_label(device: &rusb::Device<rusb::Context>, desc: &rusb::DeviceDescriptor) -> String {
    let (vid, pid) = (desc.vendor_id(), desc.product_id());
    let name = if desc.class_code() == HUB_CLASS {
        "hub".to_string()
    } else if let Some(info) = KeyboardModel::from_vid_pid(vid, pid).first() {
        info.model.to_string()
    } else {
        read_product(device, desc).unwrap_or_default()
    };
    format!("{vid:04x}:{pid:04x} {name}").trim_end().to_string()
}

fn read_product(device: &rusb::Device<rusb::Context>, desc: &rusb::DeviceDescriptor) -> Option<String> {
    let handle = device.open().ok()?;
    let timeout = std::time::Duration::from_millis(200);
    let language = *handle.read_languages(timeout).ok()?.first()?;
    let product = handle.read_product_string(language, desc, timeout).ok()?;
    let product = product.trim().to_string();
    (!product.is_empty()).then_some(product)
}

fn port_path(device: &rusb::Device<rusb::Context>) -> Option<String> {
    let ports = device.port_numbers().ok()?;
    if ports.is_empty() {
        return None;
    }
    Some(format!("{}-{}", device.bus_number(), ports.iter().join(".")))
}

/// `1-1.3` → (`1-1`, 3).
fn split_port_path(path: &str) -> Option<(String, u8)> {
    let (parent, last) = match path.rsplit_once('.') {
        Some((parent, last)) => (parent.to_string(), last),
        None => return None, // `1-2`: plugged into a root port, not a hub
    };
    Some((parent, last.parse().ok()?))
}

fn speed_name(speed: Speed) -> &'static str {
    match speed {
        Speed::Low => "1.5 Mb/s",
        Speed::Full => "12 Mb/s",
        Speed::High => "480 Mb/s",
        Speed::Super => "5 Gb/s",
        Speed::SuperPlus => "10 Gb/s",
        _ => "unknown speed",
    }
}

// --- Per-port counters kept by the OS -------------------------------------------------

/// macOS: an IORegistry location ID (`0x01130000`) as a libusb port path (`1-1.3`):
/// the top byte is the bus, then one nibble per port until a zero.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn location_to_port_path(location: u32) -> Option<String> {
    let bus = location >> 24;
    let ports: Vec<u32> = (0..6).map(|i| (location >> (20 - 4 * i)) & 0xf).take_while(|&n| n != 0).collect();
    if ports.is_empty() {
        return None;
    }
    Some(format!("{bus}-{}", ports.iter().join(".")))
}

#[cfg(target_os = "macos")]
fn ioreg(class: &str) -> String {
    std::process::Command::new("ioreg")
        .args(["-w0", "-l", "-r", "-d1", "-c", class])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Splits `ioreg` output into (location, properties text) per object.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn ioreg_objects(text: &str) -> Vec<(u32, String)> {
    let mut objects = vec![];
    for block in text.split("+-o ").skip(1) {
        let Some(name) = block.split_whitespace().next() else { continue };
        let Some((_, location)) = name.split_once('@') else { continue };
        let Ok(location) = u32::from_str_radix(location, 16) else { continue };
        objects.push((location, block.to_string()));
    }
    objects
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn ioreg_number(block: &str, key: &str) -> Option<u32> {
    let start = block.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = block[start..].trim_start().strip_prefix('=')?.trim_start();
    let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_macos_port_stats(text: &str) -> BTreeMap<String, HubPort> {
    ioreg_objects(text)
        .into_iter()
        .filter_map(|(location, block)| {
            let path = location_to_port_path(location)?;
            Some((
                path,
                HubPort {
                    connect_count: ioreg_number(&block, "kPortStatConnectCount"),
                    enumeration_failures: ioreg_number(&block, "kPortStatEnumerationFailureCount"),
                    address_failures: ioreg_number(&block, "kPortStatAddressFailureCount"),
                    over_currents: ioreg_number(&block, "kPortStatOverCurrentCount"),
                    ..Default::default()
                },
            ))
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn os_port_stats() -> BTreeMap<String, HubPort> {
    parse_macos_port_stats(&ioreg("AppleUSBHubPort"))
}

#[cfg(target_os = "macos")]
fn os_hub_supply() -> BTreeMap<String, u32> {
    ioreg_objects(&ioreg("AppleUSBHub"))
        .into_iter()
        .filter_map(|(location, block)| Some((location_to_port_path(location)?, ioreg_number(&block, "kUSBHubPowerSupply")?)))
        .collect()
}

/// Linux: `/sys/bus/usb/devices/<hub>/<hub>:1.0/<hub>-port<N>/over_current_count`.
#[cfg(target_os = "linux")]
fn os_port_stats() -> BTreeMap<String, HubPort> {
    let mut stats = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir("/sys/bus/usb/devices") else { return stats };
    for entry in entries.flatten() {
        let hub = entry.file_name().to_string_lossy().into_owned();
        if hub.contains(':') || !hub.contains('-') {
            continue; // interfaces and root hubs (`usb1`)
        }
        let Ok(ports) = std::fs::read_dir(entry.path().join(format!("{hub}:1.0"))) else { continue };
        for port in ports.flatten() {
            let name = port.file_name().to_string_lossy().into_owned();
            let Some(number) = name.strip_prefix(&format!("{hub}-port")).and_then(|n| n.parse::<u8>().ok()) else { continue };
            let over_currents = std::fs::read_to_string(port.path().join("over_current_count")).ok().and_then(|s| s.trim().parse().ok());
            stats.insert(format!("{hub}.{number}"), HubPort { over_currents, ..Default::default() });
        }
    }
    stats
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn os_port_stats() -> BTreeMap<String, HubPort> {
    BTreeMap::new()
}

#[cfg(not(target_os = "macos"))]
fn os_hub_supply() -> BTreeMap<String, u32> {
    BTreeMap::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_ids_map_to_port_paths() {
        assert_eq!(location_to_port_path(0x0113_0000).as_deref(), Some("1-1.3"));
        assert_eq!(location_to_port_path(0x0012_1400).as_deref(), Some("0-1.2.1.4"));
        assert_eq!(location_to_port_path(0x0110_0000).as_deref(), Some("1-1"));
        assert_eq!(location_to_port_path(0x0100_0000), None);
    }

    #[test]
    fn splits_port_paths() {
        assert_eq!(split_port_path("1-1.3"), Some(("1-1".to_string(), 3)));
        assert_eq!(split_port_path("0-1.2.1.4"), Some(("0-1.2.1".to_string(), 4)));
        assert_eq!(split_port_path("1-2"), None);
    }

    #[test]
    fn parses_macos_port_statistics() {
        // Trimmed `ioreg -w0 -l -r -d1 -c AppleUSBHubPort` output, macOS 26.
        let text = r#"+-o AppleUSB20HubPort@01130000  <class AppleUSB20HubPort, id 0x100417efc, registered>
    {
      "port-statistics" = {"kPortStatConnectCount"=0,"kPortStatAddressFailureCount"=0,"kPortStatEnumerationFailureCount"=0,"kPortStatOverCurrentCount"=0}
    }

+-o AppleUSB20HubPort@01140000  <class AppleUSB20HubPort, id 0x100417efe, registered>
    {
      "port-statistics" = {"kPortStatConnectCount"=5,"kPortStatAddressFailureCount"=0,"kPortStatEnumerationFailureCount"=2,"kPortStatOverCurrentCount"=1}
    }
"#;
        let stats = parse_macos_port_stats(text);
        assert_eq!(stats["1-1.3"].connect_count, Some(0));
        let port4 = &stats["1-1.4"];
        assert_eq!(port4.connect_count, Some(5));
        assert_eq!(port4.enumeration_failures, Some(2));
        assert_eq!(port4.over_currents, Some(1));
        assert!(port4.has_errors());
        assert!(!stats["1-1.3"].has_errors());
    }

    #[test]
    fn text_flags_ports_with_errors() {
        let hub = ListedHub {
            bus: 1,
            address: 2,
            port_path: Some("1-1".into()),
            vendor_id: "0x05e3".into(),
            product_id: "0x0610".into(),
            product: Some("USB2.1 Hub".into()),
            speed: "480 Mb/s".into(),
            self_powered: Some(false),
            max_power_ma: Some(100),
            power_supply_ma: Some(2200),
            ports: vec![
                HubPort { number: 3, connect_count: Some(0), enumeration_failures: Some(0), over_currents: Some(0), ..Default::default() },
                HubPort { number: 4, device: Some("1189:8890 ch57x-2".into()), connect_count: Some(5), over_currents: Some(1), ..Default::default() },
            ],
        };
        let text = hubs_text(std::slice::from_ref(&hub), true);
        assert!(text.contains("bus-powered"), "{text}");
        assert!(text.contains("port 3: (empty)"), "{text}");
        assert!(text.contains("port 4: 1189:8890 ch57x-2"), "{text}");
        assert!(text.contains("over-currents 1  ⚠"), "{text}");
        assert!(text.contains("not enough power"), "{text}");

        let simple = hubs_text(&[hub], false);
        assert!(simple.contains("USB2.1 Hub  port 1-1  bus-powered"), "{simple}");
        assert!(!simple.contains("(empty)"), "empty ports without errors are left out:\n{simple}");
        assert!(simple.contains("4: 1189:8890 ch57x-2  ⚠ 1 over-currents"), "{simple}");
    }
}
