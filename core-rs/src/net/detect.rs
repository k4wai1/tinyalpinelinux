// SPDX-License-Identifier: GPL-3.0-or-later
//! Interface and PCI/USB device detection.
//!
//! `tiny-net detect` walks `/sys/bus/{pci,usb}/devices/*/modalias`, classifies
//! each device as Ethernet or Wi-Fi and prints the matching interface and
//! driver. The same module keeps the `/sys/class/net` interface listing used by
//! `up`/`status` and the `module-exclusions.conf` rules shared with coldplug.

use std::fs;
use std::path::{Path, PathBuf};

pub const SYS_CLASS_NET: &str = "/sys/class/net";
pub const SYS_BUS_PCI: &str = "/sys/bus/pci/devices";
pub const SYS_BUS_USB: &str = "/sys/bus/usb/devices";

/// Networking class of a PCI/USB device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetKind {
    Ethernet,
    Wifi,
}

impl NetKind {
    pub fn label(self) -> &'static str {
        match self {
            NetKind::Ethernet => "ethernet",
            NetKind::Wifi => "wifi",
        }
    }
}

/// Class of a `/sys/class/net` interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterfaceKind {
    Ethernet,
    Wifi,
    Other,
}

impl InterfaceKind {
    pub fn label(self) -> &'static str {
        match self {
            InterfaceKind::Ethernet => "ethernet",
            InterfaceKind::Wifi => "wifi",
            InterfaceKind::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    pub kind: InterfaceKind,
}

/// One entry of `/sys/class/net`, pre-resolved into the flags we care about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetEntry {
    pub name: String,
    pub has_device: bool,
    pub has_wireless: bool,
}

/// A network-capable PCI/USB device found through its `modalias`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub kind: NetKind,
    pub iface: Option<String>,
    pub modalias: String,
    pub driver: Option<String>,
}

/// Return the two hex digits that follow `key` in a modalias string.
fn modalias_field<'a>(modalias: &'a str, key: &str) -> Option<&'a str> {
    let bytes = modalias.as_bytes();
    let key_bytes = key.as_bytes();
    let mut index = 0;
    while index + key_bytes.len() + 2 <= bytes.len() {
        if &bytes[index..index + key_bytes.len()] == key_bytes {
            let start = index + key_bytes.len();
            let value = &modalias[start..start + 2];
            if value.chars().all(|ch| ch.is_ascii_hexdigit()) {
                return Some(value);
            }
        }
        index += 1;
    }
    None
}

/// Classify a kernel `modalias` as Ethernet or Wi-Fi.
///
/// * PCI class `0x02` (network controller) with subclass `0x00` is Ethernet;
///   subclass `0x80` is wireless.
/// * USB interface class `0xE0` (wireless controller) or `0x02`
///   (communications) is treated as Wi-Fi.
pub fn classify_modalias(modalias: &str) -> Option<NetKind> {
    let modalias = modalias.trim();
    if modalias.starts_with("pci:") {
        let class = modalias_field(modalias, "bc")?;
        if !class.eq_ignore_ascii_case("02") {
            return None;
        }
        let subclass = modalias_field(modalias, "sc").unwrap_or("");
        return match subclass.to_ascii_lowercase().as_str() {
            "00" => Some(NetKind::Ethernet),
            "80" => Some(NetKind::Wifi),
            _ => None,
        };
    }
    if modalias.starts_with("usb:") {
        let class = modalias_field(modalias, "ic").or_else(|| modalias_field(modalias, "dc"));
        if let Some(class) = class {
            if class.eq_ignore_ascii_case("e0") || class.eq_ignore_ascii_case("02") {
                return Some(NetKind::Wifi);
            }
        }
        return None;
    }
    None
}

/// Combine modalias, interface name and driver into a final classification.
/// The interface name (`wlan*`/`wl*`) and the driver name (`eth*`/`en*`) win
/// over the modalias because they describe what the kernel actually bound.
pub fn classify_device(
    modalias: &str,
    iface: Option<&str>,
    driver: Option<&str>,
) -> Option<NetKind> {
    if let Some(name) = iface {
        if name.starts_with("wlan") || name.starts_with("wl") {
            return Some(NetKind::Wifi);
        }
    }
    if let Some(name) = driver {
        if name.starts_with("eth") || name.starts_with("en") {
            return Some(NetKind::Ethernet);
        }
    }
    classify_modalias(modalias)
}

/// Classify an interface using its name plus `/sys/class/net` flags.
pub fn classify_interface(name: &str, has_device: bool, has_wireless: bool) -> InterfaceKind {
    if has_wireless || name.starts_with("wlan") || name.starts_with("wl") {
        InterfaceKind::Wifi
    } else if name.starts_with("eth") || name.starts_with("en") {
        InterfaceKind::Ethernet
    } else if name.starts_with("hwsim") || name.starts_with("sit") || name == "lo" {
        // Virtual/test interfaces, not real network hardware.
        InterfaceKind::Other
    } else if has_device {
        InterfaceKind::Ethernet
    } else {
        InterfaceKind::Other
    }
}

/// Pure detection helper: classify a list of `/sys/class/net` entries.
pub fn detect_interfaces_from_entries(entries: &[NetEntry]) -> Vec<Interface> {
    let mut interfaces: Vec<Interface> = entries
        .iter()
        .filter(|entry| entry.name != "lo")
        .map(|entry| Interface {
            name: entry.name.clone(),
            kind: classify_interface(&entry.name, entry.has_device, entry.has_wireless),
        })
        .collect();
    interfaces.sort_by(|left, right| left.name.cmp(&right.name));
    interfaces
}

pub fn list_interfaces(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// Detect interfaces under a `/sys/class/net`-shaped directory.
pub fn detect_interfaces(root: &Path) -> Vec<Interface> {
    let Ok(read_dir) = fs::read_dir(root) else {
        return Vec::new();
    };
    let entries: Vec<NetEntry> = read_dir
        .filter_map(|entry| entry.ok())
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let base = entry.path();
            NetEntry {
                has_device: base.join("device").exists(),
                has_wireless: base.join("wireless").exists(),
                name,
            }
        })
        .collect();
    detect_interfaces_from_entries(&entries)
}

/// Parse an exclusion file: one module name (or prefix ending in `*`) per
/// line, `#` comments, optional `blacklist <name>` from modprobe.d syntax.
pub fn parse_exclusions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let entry = line.strip_prefix("blacklist ").unwrap_or(line).trim();
        if !entry.is_empty() {
            out.push(entry.to_string());
        }
    }
    out
}

/// Is `name` excluded by any entry? A plain entry matches exactly; an entry
/// ending in `*` matches every module with that prefix.
pub fn is_excluded(name: &str, exclusions: &[String]) -> bool {
    exclusions.iter().any(|entry| match entry.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == entry,
    })
}

/// Read the exclusion list from a single `module-exclusions.conf` path.
pub fn load_exclusions(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .map(|text| parse_exclusions(&text))
        .unwrap_or_default()
}

/// Does `pattern` (modules.alias field 2, `*` wildcard) match `modalias`?
pub fn alias_matches(pattern: &str, modalias: &str) -> bool {
    let mut rest = modalias;
    let mut first = true;
    for part in pattern.split('*') {
        if part.is_empty() {
            continue;
        }
        if first {
            if !rest.starts_with(part) {
                return false;
            }
            rest = &rest[part.len()..];
            first = false;
        } else if let Some(pos) = rest.find(part) {
            rest = &rest[pos + part.len()..];
        } else {
            return false;
        }
    }
    if pattern.ends_with('*') {
        true
    } else {
        rest.is_empty()
    }
}

/// Resolve a modalias to driver names using the text of `modules.alias`.
pub fn resolve_modalias(modalias: &str, modules_alias: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in modules_alias.lines() {
        let mut fields = line.split_whitespace();
        if fields.next() != Some("alias") {
            continue;
        }
        let Some(pattern) = fields.next() else {
            continue;
        };
        let Some(module) = fields.next() else {
            continue;
        };
        if alias_matches(pattern, modalias) && !out.iter().any(|item| item == module) {
            out.push(module.to_string());
        }
    }
    out
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn driver_of(device: &Path) -> Option<String> {
    let link = fs::read_link(device.join("driver")).ok()?;
    link.file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

fn iface_of(device: &Path) -> Option<String> {
    let names = list_interfaces(&device.join("net"));
    names.into_iter().next()
}

fn scan_bus(root: &Path, devices: &mut Vec<Device>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(modalias) = read_trimmed(&path.join("modalias")) else {
            continue;
        };
        let iface = iface_of(&path);
        let driver = driver_of(&path);
        let Some(kind) = classify_device(&modalias, iface.as_deref(), driver.as_deref()) else {
            continue;
        };
        devices.push(Device {
            kind,
            iface,
            modalias,
            driver,
        });
    }
}

/// Scan PCI and USB buses for network-capable devices.
pub fn scan_devices(pci_root: &Path, usb_root: &Path) -> Vec<Device> {
    let mut devices = Vec::new();
    scan_bus(pci_root, &mut devices);
    scan_bus(usb_root, &mut devices);
    let mut unique: Vec<Device> = Vec::new();
    for device in devices {
        match unique.iter_mut().find(|existing| {
            existing.modalias == device.modalias && existing.driver == device.driver
        }) {
            Some(existing) => {
                if existing.iface.is_none() && device.iface.is_some() {
                    *existing = device;
                }
            }
            None => unique.push(device),
        }
    }
    unique.sort_by(|left, right| {
        left.iface
            .cmp(&right.iface)
            .then_with(|| left.modalias.cmp(&right.modalias))
    });
    unique
}

/// Extract `Direct firmware load for <file> failed` messages from `dmesg`.
pub fn parse_firmware_missing(dmesg: &str) -> Vec<String> {
    let marker = "Direct firmware load for ";
    let mut out = Vec::new();
    for line in dmesg.lines() {
        let Some(start) = line.find(marker) else {
            continue;
        };
        let rest = &line[start + marker.len()..];
        let Some(end) = rest.find(" failed") else {
            continue;
        };
        let file = rest[..end].trim();
        if !file.is_empty() && !out.iter().any(|item| item == file) {
            out.push(file.to_string());
        }
    }
    out
}

/// Read `modules.alias` from the first `/lib/modules/*/modules.alias` found.
pub fn read_modules_alias(modules_root: &Path) -> String {
    let mut versions = list_interfaces(modules_root);
    versions.sort();
    for version in versions {
        if let Ok(text) = fs::read_to_string(modules_root.join(version).join("modules.alias")) {
            return text;
        }
    }
    String::new()
}

/// Render the `detect` table (`TIPO IFACE MODALIAS DRIVER`).
pub fn render_device_table(devices: &[Device]) -> String {
    let mut out = format!(
        "{:<10} {:<10} {:<48} {}\n",
        "TIPO", "IFACE", "MODALIAS", "DRIVER"
    );
    for device in devices {
        out.push_str(&format!(
            "{:<10} {:<10} {:<48} {}\n",
            device.kind.label(),
            device.iface.as_deref().unwrap_or("-"),
            device.modalias,
            device.driver.as_deref().unwrap_or("-"),
        ));
    }
    out
}

/// Default roots used by the binary (overridable through env vars).
pub fn default_pci_root() -> PathBuf {
    PathBuf::from(SYS_BUS_PCI)
}

pub fn default_usb_root() -> PathBuf {
    PathBuf::from(SYS_BUS_USB)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pci_modalias_classification() {
        assert_eq!(
            classify_modalias("pci:v00008086d000015B8sv00000000sd00000000bc02sc00i00"),
            Some(NetKind::Ethernet)
        );
        assert_eq!(
            classify_modalias("pci:v00008086d000008B1sv00008086sd00000000bc02sc80i00"),
            Some(NetKind::Wifi)
        );
        assert_eq!(
            classify_modalias("pci:v00008086d00005902sv00000000sd00000000bc03sc00i00"),
            None
        );
        assert_eq!(classify_modalias("pci:v000010DEd00002500sv00000000sd00000000bc03sc00i00"), None);
        assert_eq!(classify_modalias(""), None);
    }

    #[test]
    fn usb_modalias_classification() {
        assert_eq!(
            classify_modalias(
                "usb:v148Fp3070d0101dc00dsc00dp00icFFiscFFipFFin00"
            ),
            None
        );
        assert_eq!(
            classify_modalias(
                "usb:v0BDAp8179d0200dc00dsc00dp00icE0isc01ip01in00"
            ),
            Some(NetKind::Wifi)
        );
        assert_eq!(
            classify_modalias(
                "usb:v12D1p1506d0100dc00dsc00dp00ic02isc0Dip00in00"
            ),
            Some(NetKind::Wifi)
        );
    }

    #[test]
    fn device_classification_prefers_names() {
        assert_eq!(
            classify_device("pci:v00000000bc03sc00i00", Some("wlp2s0"), None),
            Some(NetKind::Wifi)
        );
        assert_eq!(
            classify_device("pci:v00000000bc02sc00i00", Some("eth0"), Some("e1000e")),
            Some(NetKind::Ethernet)
        );
        assert_eq!(
            classify_device("usb:v0000icFF", None, Some("enx001122334455")),
            Some(NetKind::Ethernet)
        );
        assert_eq!(
            classify_device("pci:v00000000bc03sc00i00", None, Some("br0")),
            None
        );
    }

    #[test]
    fn exclusions_support_exact_prefix_and_comments() {
        let text = "# comment\nblacklist iwlwifi\nsnd*\n\nr8169\n";
        let ex = parse_exclusions(text);
        assert_eq!(ex, vec!["iwlwifi", "snd*", "r8169"]);
        assert!(is_excluded("iwlwifi", &ex));
        assert!(is_excluded("snd_usb_audio", &ex));
        assert!(!is_excluded("sn", &ex));
        assert!(is_excluded("r8169", &ex));
        assert!(!is_excluded("iwlwifi2", &ex));
    }

    #[test]
    fn modalias_resolution_uses_alias_patterns() {
        let alias = "alias pci:v00008086d000008B1sv*sd*bc02sc80i* iwlwifi\n\
                     alias pci:v00008086d000015B8sv*sd*bc02sc00i* e1000e\n";
        assert_eq!(
            resolve_modalias("pci:v00008086d000008B1sv00008086sd00000000bc02sc80i00", alias),
            vec!["iwlwifi"]
        );
        assert_eq!(
            resolve_modalias("pci:v00008086d000015B8sv00000000sd00000000bc02sc00i00", alias),
            vec!["e1000e"]
        );
        assert!(resolve_modalias("pci:v00000000bc03sc00i00", alias).is_empty());
        assert!(alias_matches("pci:*bc02sc80*", "pci:v0bc02sc80i"));
    }

    #[test]
    fn firmware_messages_are_deduplicated() {
        let dmesg = "\
[  1.0] iwlwifi 0000:03:00.0: Direct firmware load for iwlwifi-cc-a0-72.ucode failed with error -2
[  1.1] iwlwifi 0000:03:00.0: Direct firmware load for iwlwifi-cc-a0-72.ucode failed with error -2
[  1.2] r8169 0000:02:00.0: Direct firmware load for rtl8168g-3.fw failed with error -2
";
        assert_eq!(
            parse_firmware_missing(dmesg),
            vec!["iwlwifi-cc-a0-72.ucode", "rtl8168g-3.fw"]
        );
    }

    #[test]
    fn device_table_renders_header_and_rows() {
        let devices = vec![
            Device {
                kind: NetKind::Ethernet,
                iface: Some("eth0".into()),
                modalias: "pci:v00008086bc02sc00".into(),
                driver: Some("e1000e".into()),
            },
            Device {
                kind: NetKind::Wifi,
                iface: None,
                modalias: "usb:v0BDAicE0".into(),
                driver: None,
            },
        ];
        let table = render_device_table(&devices);
        let lines: Vec<&str> = table.lines().collect();
        assert!(lines[0].contains("TIPO"));
        assert!(lines[0].contains("MODALIAS"));
        assert!(lines[1].contains("ethernet"));
        assert!(lines[1].contains("eth0"));
        assert!(lines[2].contains("wifi"));
        assert!(lines[2].contains("usb:"));
    }

    #[test]
    fn empty_roots_detect_nothing() {
        assert!(scan_devices(
            Path::new("/nonexistent-tiny-net-pci"),
            Path::new("/nonexistent-tiny-net-usb")
        )
        .is_empty());
        assert!(detect_interfaces(Path::new("/nonexistent-tiny-net-net")).is_empty());
        assert!(list_interfaces(Path::new("/nonexistent-tiny-net-list")).is_empty());
        assert!(read_modules_alias(Path::new("/nonexistent-tiny-net-modules")).is_empty());
    }
}
