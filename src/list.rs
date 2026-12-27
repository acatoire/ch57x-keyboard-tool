//! `list` command: show the connected keyboards and what is needed to target one.

use std::time::Duration;

use anyhow::{Context as _, Result};
use itertools::Itertools as _;
use rusb::{Context, Device, Direction, TransferType, UsbContext as _};
use serde::Serialize;

use crate::config::KeyboardModel;
use crate::find_interface_and_endpoint;
use crate::options::ListCommand;

const STRING_TIMEOUT: Duration = Duration::from_millis(200);

#[derive(Serialize, Clone)]
pub struct ListedDevice {
    pub bus: u8,
    pub address: u8,
    /// Physical port path (`<bus>-<port>.<port>...`): stays the same when the
    /// device is replugged into the same port, unlike `address`.
    pub port_path: Option<String>,
    pub vendor_id: String,
    pub product_id: String,
    /// Models this VID:PID may be. Empty for a device the tool does not know.
    pub models: Vec<ListedModel>,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial_number: Option<String>,
    /// Why string descriptors could not be read, if they could not.
    pub open_error: Option<String>,
    pub interfaces: Vec<ListedInterface>,
}

#[derive(Serialize, Clone)]
pub struct ListedModel {
    pub model: String,
    pub endpoint: String,
    /// Interface the tool would claim to program this model, if one matches.
    pub interface: Option<u8>,
}

#[derive(Serialize, Clone)]
pub struct ListedInterface {
    pub number: u8,
    pub alternate_setting: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub endpoints: Vec<ListedEndpoint>,
}

#[derive(Serialize, Clone)]
pub struct ListedEndpoint {
    pub address: String,
    pub direction: &'static str,
    pub transfer_type: &'static str,
    pub max_packet_size: u16,
}

pub fn run(command: &ListCommand) -> Result<()> {
    let devices = list_devices(command.all)?;
    let hubs = crate::hubs::list_hubs()?;

    if command.json {
        let out = serde_json::json!({ "keyboards": devices, "hubs": hubs });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    print!("{}", full_text(&devices, &hubs, command.advanced));
    Ok(())
}

/// Keyboards, then the hubs section: the whole text of `list`.
pub fn full_text(devices: &[ListedDevice], hubs: &[crate::hubs::ListedHub], advanced: bool) -> String {
    let mut out = keyboards_text(devices, advanced);
    out += "\n── USB hubs ──\n\n";
    out += &crate::hubs::hubs_text(hubs, advanced);
    if !advanced {
        out += "\nMore detail (interfaces, endpoints, port counters): --advanced\n";
    }
    out
}

/// The keyboards: one line each, or every detail with `advanced`.
pub fn keyboards_text(devices: &[ListedDevice], advanced: bool) -> String {
    if advanced { list_text(devices) } else { simple_text(devices) }
}

/// One line per keyboard: what is needed to pick it and program it.
fn simple_text(devices: &[ListedDevice]) -> String {
    if devices.is_empty() {
        return "No ch57x keyboard found. Check the cable carries data, and on macOS that the accessory was allowed.\n".to_string();
    }
    let mut out = String::new();
    for d in devices {
        let models = if d.models.is_empty() { "unsupported".to_string() } else { d.models.iter().map(|m| m.model.as_str()).join("/") };
        out += &format!(
            "{}:{}  {:<9} port {:<9} address {:<6} {}\n",
            d.vendor_id.trim_start_matches("0x"),
            d.product_id.trim_start_matches("0x"),
            models,
            d.port_path.as_deref().unwrap_or("-"),
            format!("{}:{}", d.bus, d.address),
            d.serial_number.as_deref().map_or("no serial".to_string(), |s| format!("serial {s}")),
        );
    }
    out
}

/// Every detail of each keyboard (`list --advanced`).
pub fn list_text(devices: &[ListedDevice]) -> String {
    let mut out = String::new();
    if devices.is_empty() {
        out += "No ch57x keyboard found.\n";
        out += "Check the cable carries data, and on macOS that the accessory was allowed.\n";
        out += "Use --all to list every USB device.\n";
        return out;
    }

    for device in devices {
        out += &device_text(device);
        out += "\n";
    }

    // Identical pads without a serial number can only be told apart by address.
    let ambiguous = devices
        .iter()
        .filter(|d| !d.models.is_empty())
        .into_group_map_by(|d| (d.vendor_id.clone(), d.product_id.clone()))
        .into_iter()
        .filter(|(_, group)| group.len() > 1)
        .collect_vec();
    for ((vid, pid), group) in ambiguous {
        out += &format!(
            "{} devices are {}:{}: pass --address <bus>:<address> to upload to one of them ({}).\n",
            group.len(),
            vid.trim_start_matches("0x"),
            pid.trim_start_matches("0x"),
            group.iter().map(|d| format!("{}:{}", d.bus, d.address)).join(", "),
        );
        out += "The address changes when a device is replugged; the port path does not.\n";
    }
    out
}

pub fn list_devices(all: bool) -> Result<Vec<ListedDevice>> {
    let options = vec![
        #[cfg(windows)] rusb::UsbOption::use_usbdk(),
    ];
    let usb_context = rusb::Context::with_options(&options)?;

    let mut listed = vec![];
    for device in usb_context.devices().context("get USB device list")?.iter() {
        let desc = device.device_descriptor().context("get USB device info")?;
        let (vid, pid) = (desc.vendor_id(), desc.product_id());
        let models = KeyboardModel::from_vid_pid(vid, pid);
        if !all && models.is_empty() && !KeyboardModel::is_known_vendor(vid) {
            continue;
        }

        let (manufacturer, product, serial_number, open_error) = read_strings(&device, &desc);

        let models = models
            .iter()
            .map(|info| ListedModel {
                model: info.model.to_string(),
                endpoint: format!("0x{:02x}", info.preferred_endpoint),
                interface: find_interface_and_endpoint(&device, None, info.preferred_endpoint)
                    .ok()
                    .map(|(iface, _)| iface),
            })
            .collect();

        listed.push(ListedDevice {
            bus: device.bus_number(),
            address: device.address(),
            port_path: port_path(&device),
            vendor_id: format!("0x{vid:04x}"),
            product_id: format!("0x{pid:04x}"),
            models,
            manufacturer,
            product,
            serial_number,
            open_error,
            interfaces: interfaces(&device),
        });
    }

    listed.sort_by_key(|d| (d.bus, d.address));
    Ok(listed)
}

fn port_path(device: &Device<Context>) -> Option<String> {
    let ports = device.port_numbers().ok()?;
    if ports.is_empty() {
        return None;
    }
    Some(format!("{}-{}", device.bus_number(), ports.iter().join(".")))
}

type Strings = (Option<String>, Option<String>, Option<String>, Option<String>);

fn read_strings(device: &Device<Context>, desc: &rusb::DeviceDescriptor) -> Strings {
    let handle = match device.open() {
        Ok(handle) => handle,
        Err(err) => return (None, None, None, Some(err.to_string())),
    };
    let language = match handle.read_languages(STRING_TIMEOUT) {
        Ok(languages) => languages.first().copied(),
        Err(err) => return (None, None, None, Some(err.to_string())),
    };
    let Some(language) = language else {
        return (None, None, None, None);
    };
    let read = |index: Option<u8>| {
        index
            .and_then(|i| handle.read_string_descriptor(language, i, STRING_TIMEOUT).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    (
        read(desc.manufacturer_string_index()),
        read(desc.product_string_index()),
        read(desc.serial_number_string_index()),
        None,
    )
}

fn interfaces(device: &Device<Context>) -> Vec<ListedInterface> {
    let Ok(config) = device.config_descriptor(0) else {
        return vec![];
    };
    config
        .interfaces()
        .flat_map(|iface| iface.descriptors().collect_vec())
        .map(|desc| ListedInterface {
            number: desc.interface_number(),
            alternate_setting: desc.setting_number(),
            class: desc.class_code(),
            subclass: desc.sub_class_code(),
            protocol: desc.protocol_code(),
            // rusb 0.9 builds a slice from a null pointer when an interface has no
            // endpoint (hubs, audio control...), which aborts debug builds.
            endpoints: (desc.num_endpoints() > 0)
                .then(|| desc.endpoint_descriptors())
                .into_iter()
                .flatten()
                .map(|ep| ListedEndpoint {
                    address: format!("0x{:02x}", ep.address()),
                    direction: match ep.direction() {
                        Direction::In => "in",
                        Direction::Out => "out",
                    },
                    transfer_type: match ep.transfer_type() {
                        TransferType::Control => "control",
                        TransferType::Isochronous => "isochronous",
                        TransferType::Bulk => "bulk",
                        TransferType::Interrupt => "interrupt",
                    },
                    max_packet_size: ep.max_packet_size(),
                })
                .collect(),
        })
        .collect()
}

fn class_name(class: u8, subclass: u8, protocol: u8) -> String {
    match (class, subclass, protocol) {
        (0x03, 0x01, 0x01) => "HID keyboard (boot)".to_string(),
        (0x03, 0x01, 0x02) => "HID mouse (boot)".to_string(),
        (0x03, _, _) => "HID".to_string(),
        (0x09, _, _) => "hub".to_string(),
        _ => format!("class 0x{class:02x}"),
    }
}

fn device_text(d: &ListedDevice) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let models = if d.models.is_empty() {
        "unsupported".to_string()
    } else {
        d.models.iter().map(|m| m.model.as_str()).join(" or ")
    };
    let _ = writeln!(
            out,
        "{}:{}  Bus {:03} Address {:03}  model: {}",
        d.vendor_id.trim_start_matches("0x"),
        d.product_id.trim_start_matches("0x"),
        d.bus,
        d.address,
        models,
    );
    let _ = writeln!(out, "  --address:     {}:{}", d.bus, d.address);
    let _ = writeln!(out, "  port path:     {}", d.port_path.as_deref().unwrap_or("-"));
    match &d.open_error {
        Some(err) => {
            let _ = writeln!(out, "  strings:       not readable ({err})");
        }
        None => {
            let _ = writeln!(out, "  manufacturer:  {}", d.manufacturer.as_deref().unwrap_or("-"));
            let _ = writeln!(out, "  product:       {}", d.product.as_deref().unwrap_or("-"));
            let _ = writeln!(out, "  serial number: {}", d.serial_number.as_deref().unwrap_or("none"));
        }
    }
    for iface in &d.interfaces {
        let endpoints = iface
            .endpoints
            .iter()
            .map(|ep| format!("{} {} {}B", ep.address, ep.direction, ep.max_packet_size))
            .join(", ");
        let alt = match iface.alternate_setting {
            0 => String::new(),
            n => format!(" alt {n}"),
        };
        let _ = writeln!(
            out,
            "  interface #{}{}:  {}  [{}]",
            iface.number,
            alt,
            class_name(iface.class, iface.subclass, iface.protocol),
            endpoints,
        );
    }
    for m in &d.models {
        if m.model == KeyboardModel::Tezuo.to_string() {
            let _ = writeln!(out, "  {}: programs through HID feature reports, can be read back", m.model);
            continue;
        }
        match m.interface {
            Some(iface) => { let _ = writeln!(out, "  {}: programs through interface #{}, endpoint {}", m.model, iface, m.endpoint); }
            None => { let _ = writeln!(out, "  {}: no HID interface with endpoint {} found", m.model, m.endpoint); }
        }
    }
    out
}
