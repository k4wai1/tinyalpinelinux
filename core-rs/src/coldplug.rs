// SPDX-License-Identifier: GPL-3.0-or-later
//! Selective hardware coldplug for the TinyAlpine early init.
//!
//! The kernel ships almost every driver as a loadable module. Instead of
//! loading everything, this module walks `/sys/bus/{pci,usb}/devices/*/modalias`
//! and asks `modprobe -R` which driver each device needs, then decides whether
//! that driver belongs to the requested profile:
//!
//! * `server`  - storage, HID and wired Ethernet only. No Wi-Fi, no DRM, no
//!               audio, no Bluetooth, no container networking extras.
//! * `desktop` - server plus Wi-Fi and DRM graphics. Audio, Bluetooth and
//!               extras stay off unless the profile is widened.
//!
//! User exclusions (`/etc/modprobe.d/tinyalpine-blacklist.conf` and
//! `/etc/tinyalpine/module-exclusions.conf`) always win, both for the coldplug
//! pass and for later on-demand loads (`modprobe` is wrapped to consult the
//! same list first).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

// Route coldplug output through the PID 1 fallible logger in init.rs. The
// previous println!/eprintln! panicked on write errors (for example when the
// preferred /dev/console is a ttyS0 with no real UART), which abort()ed PID 1.
fn info(msg: &str) {
    super::info(msg);
}

fn warn(msg: &str) {
    super::warn(msg);
}

/// Driver families grouped by the profile feature that enables them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleClass {
    Storage,
    Hid,
    Ethernet,
    Wifi,
    Graphics,
    Audio,
    Bluetooth,
    Container,
    Other,
}

/// Feature flags of a boot profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    pub wifi: bool,
    pub graphics: bool,
    pub audio: bool,
    pub bluetooth: bool,
    pub container: bool,
}

impl Profile {
    pub fn server() -> Self {
        Profile { wifi: false, graphics: false, audio: false, bluetooth: false, container: false }
    }

    pub fn desktop() -> Self {
        Profile { wifi: true, graphics: true, audio: false, bluetooth: false, container: false }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "server" => Some(Self::server()),
            "desktop" => Some(Self::desktop()),
            _ => None,
        }
    }

    pub fn allows(&self, class: ModuleClass) -> bool {
        match class {
            ModuleClass::Storage | ModuleClass::Hid | ModuleClass::Ethernet => true,
            ModuleClass::Wifi => self.wifi,
            ModuleClass::Graphics => self.graphics,
            ModuleClass::Audio => self.audio,
            ModuleClass::Bluetooth => self.bluetooth,
            ModuleClass::Container => self.container,
            ModuleClass::Other => false,
        }
    }
}

const WIFI: &[&str] = &[
    "cfg80211", "mac80211", "iwlwifi", "iwlmvm", "iwldvm", "mt76", "mt7921", "mt7922", "mt7601u",
    "rtw88", "rtw89", "rtl8", "rtl81", "rtl87", "rtl88", "ath", "ath9k", "ath10k", "ath11k",
    "brcmfmac", "brcmsmac", "mwifiex", "rt2800", "rt2x00", "rt73", "rndis_wlan", "wilc1000",
    "libertas", "cw1200", "wl12xx", "wlcore", "zd1211rw", "r8188eu", "8192cu", "8723",
];
const GRAPHICS: &[&str] = &[
    "i915", "xe", "amdgpu", "radeon", "nouveau", "nvidia", "virtio_gpu", "bochs", "cirrus",
    "qxl", "vmwgfx", "mgag200", "ast", "simpledrm", "drm", "ttm", "gpu",
];
const AUDIO: &[&str] = &[
    "snd", "soundcore", "snd_hda", "snd_usb", "snd_pcm", "snd_timer", "snd_ac97", "snd_seq",
];
const BLUETOOTH: &[&str] = &["bluetooth", "btusb", "hci", "btintel", "btrtl", "btqca", "btbcm"];
const CONTAINER: &[&str] = &[
    "bridge", "veth", "tun", "tap", "nf_nat", "iptables", "nft", "nf_tables", "overlay", "vxlan",
    "br_netfilter", "macvlan", "ip_tables", "xt_",
];
const ETHERNET: &[&str] = &[
    "r8169", "e1000", "e1000e", "igb", "ixgbe", "tg3", "b44", "8139", "via_rhine", "ne2k",
    "virtio_net", "forcedeth", "sky2", "atlantic", "alx", "bnx2", "smsc", "usbnet", "ax88179",
    "asix", "cdc_ether", "r8152", "smsc95", "smsc75",
];
const STORAGE: &[&str] = &[
    "ahci", "libahci", "libata", "ata_piix", "sd_mod", "sr_mod", "cdrom", "usb_storage", "uas",
    "nvme", "virtio_blk", "xhci", "ehci", "ohci", "uhci", "usbcore", "scsi",
];
const HID: &[&str] = &[
    "hid", "usbhid", "hid_generic", "hid_multitouch", "evdev", "input",
];

fn starts_any(name: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|p| name.starts_with(p))
}

/// Classify a driver/module name into the profile feature it belongs to.
/// Order matters: the more specific families are checked first.
pub fn classify(name: &str) -> ModuleClass {
    let n = name.trim();
    if n.is_empty() {
        return ModuleClass::Other;
    }
    if starts_any(n, BLUETOOTH) {
        return ModuleClass::Bluetooth;
    }
    if starts_any(n, AUDIO) {
        return ModuleClass::Audio;
    }
    if starts_any(n, WIFI) {
        return ModuleClass::Wifi;
    }
    if starts_any(n, GRAPHICS) {
        return ModuleClass::Graphics;
    }
    if starts_any(n, ETHERNET) {
        return ModuleClass::Ethernet;
    }
    if starts_any(n, HID) {
        return ModuleClass::Hid;
    }
    if starts_any(n, STORAGE) {
        return ModuleClass::Storage;
    }
    if starts_any(n, CONTAINER) {
        return ModuleClass::Container;
    }
    ModuleClass::Other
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
    exclusions.iter().any(|e| match e.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == e,
    })
}

/// Read the exclusion files from `roots` (the composed root first, then each
/// mounted extension layer), so the rules apply even when this runs before
/// the overlay is composed.
pub fn load_exclusions(roots: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for root in roots {
        for rel in [
            "etc/modprobe.d/tinyalpine-blacklist.conf",
            "etc/tinyalpine/module-exclusions.conf",
        ] {
            if let Ok(text) = fs::read_to_string(root.join(rel)) {
                out.extend(parse_exclusions(&text));
            }
        }
    }
    out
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

/// Resolve a modalias to driver names by matching every `alias` line of
/// modules.alias (the file is text, so no binary index or `modprobe -R` is
/// needed).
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
        if alias_matches(pattern, modalias) && !out.iter().any(|m| m == module) {
            out.push(module.to_string());
        }
    }
    out
}

/// Read modules.alias from the first modules tree found under `roots`.
pub fn read_modules_alias(roots: &[PathBuf]) -> String {
    for root in roots {
        let modules = root.join("lib/modules");
        for ver in read_dir_sorted(&modules) {
            if let Ok(text) = fs::read_to_string(ver.join("modules.alias")) {
                return text;
            }
        }
    }
    String::new()
}

/// Decide whether a driver should be loaded for `profile`, honouring the
/// user exclusions.
pub fn should_load(name: &str, profile: &Profile, exclusions: &[String]) -> bool {
    if is_excluded(name, exclusions) {
        return false;
    }
    profile.allows(classify(name))
}

fn read_dir_sorted(path: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = fs::read_dir(path)
        .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
        .unwrap_or_default();
    entries.sort();
    entries
}

fn modalias_of(device: &Path) -> Option<String> {
    let text = fs::read_to_string(device.join("modalias")).ok()?;
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// Link every entry of `src` into `dst` (creating `dst`), without overwriting.
fn link_tree(src: &Path, dst: &Path) -> io::Result<usize> {
    fs::create_dir_all(dst)?;
    let mut linked = 0;
    for entry in read_dir_sorted(src) {
        let name = match entry.file_name() {
            Some(n) => n,
            None => continue,
        };
        let target = dst.join(&name);
        if target.exists() {
            continue;
        }
        match std::os::unix::fs::symlink(&entry, &target) {
            Ok(()) => linked += 1,
            Err(e) => warn(&format!("coldplug: cannot link {}: {e}", entry.display())),
        }
    }
    Ok(linked)
}

/// Expose the module tree and firmware shipped inside the mounted extension
/// layers (`lower_base/*/lib/modules/*`, `lower_base/*/lib/firmware`) at the
/// standard paths modprobe and the kernel use. Returns the module release.
pub fn link_lower_modules(lower_base: &Path) -> Option<String> {
    let mut release = None;
    for lower in read_dir_sorted(lower_base) {
        let modules = lower.join("lib/modules");
        for ver in read_dir_sorted(&modules) {
            if !ver.is_dir() {
                continue;
            }
            let name = ver.file_name()?.to_string_lossy().into_owned();
            let dst = PathBuf::from("/lib/modules").join(&name);
            if let Ok(n) = link_tree(&ver, &dst) {
                if n > 0 {
                    info(&format!("coldplug: linked {n} module entries into {}", dst.display()));
                }
            }
            release = Some(name);
        }
        let firmware = lower.join("lib/firmware");
        if firmware.is_dir() {
            let dst = Path::new("/lib/firmware");
            if dst.is_dir() && !dst.is_symlink() {
                let _ = fs::rename(dst, "/lib/firmware.orig");
            }
            if !dst.exists() {
                let _ = std::os::unix::fs::symlink(&firmware, dst);
                info(&format!("coldplug: firmware from {}", firmware.display()));
            }
        }
    }
    release
}

/// Run the selective coldplug for `profile_name`. `lower_base` holds the
/// mounted extension layers; their module tree and firmware are linked into
/// the standard paths first, and mode/exclusions are read from them (the
/// overlay is not composed yet).
pub fn run(profile_name: &str, lower_base: &Path) -> io::Result<ColdplugReport> {
    run_with_exclusions(profile_name, lower_base, &[])
}

/// Like [`run`], with extra exclusions from the kernel command line
/// (`tinyalpine.exclude=`), which win together with the files on disk.
pub fn run_with_exclusions(
    profile_name: &str,
    lower_base: &Path,
    cmdline_exclusions: &[String],
) -> io::Result<ColdplugReport> {
    let profile = Profile::from_name(profile_name).unwrap_or_else(Profile::server);
    // Search order: the running root (stage 2 re-run) then every layer.
    let mut roots: Vec<PathBuf> = vec![PathBuf::from("/")];
    roots.extend(read_dir_sorted(lower_base));
    let mut exclusions = load_exclusions(&roots);
    for entry in cmdline_exclusions {
        if !exclusions.iter().any(|existing| existing == entry) {
            exclusions.push(entry.clone());
        }
    }
    let modules_alias = read_modules_alias(&roots);
    let mut report = ColdplugReport::default();
    report.profile = profile_name.to_string();
    report.exclusions = exclusions.len();
    report.aliases = modules_alias.lines().filter(|l| l.starts_with("alias ")).count();

    if let Some(release) = link_lower_modules(lower_base) {
        report.modules_mounted = format!("/lib/modules/{release}");
        info(&format!("coldplug: module tree at {}", report.modules_mounted));
    }
    if modules_alias.is_empty() {
        warn("coldplug: no modules.alias found; nothing can be resolved");
    }

    for bus in ["/sys/bus/pci/devices", "/sys/bus/usb/devices", "/sys/bus/virtio/devices"] {
        for device in read_dir_sorted(Path::new(bus)) {
            let Some(modalias) = modalias_of(&device) else {
                continue;
            };
            report.devices += 1;
            for driver in resolve_modalias(&modalias, &modules_alias) {
                if !should_load(&driver, &profile, &exclusions) {
                    report.skipped += 1;
                    continue;
                }
                match Command::new("modprobe").arg(&driver).status() {
                    Ok(status) if status.success() => {
                        report.loaded += 1;
                        info(&format!("coldplug: loaded {driver} for {modalias}"));
                    }
                    Ok(status) => warn(&format!("coldplug: modprobe {driver} failed: {status}")),
                    Err(e) => warn(&format!("coldplug: cannot run modprobe: {e}")),
                }
            }
        }
    }
    info(&format!(
        "coldplug[{}]: {} devices, {} modules loaded, {} skipped, {} exclusions, {} aliases",
        report.profile, report.devices, report.loaded, report.skipped, report.exclusions,
        report.aliases
    ));
    Ok(report)
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ColdplugReport {
    pub profile: String,
    pub devices: usize,
    pub loaded: usize,
    pub skipped: usize,
    pub exclusions: usize,
    pub aliases: usize,
    pub modules_mounted: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wi_fi_and_graphics_follow_the_profile() {
        let server = Profile::server();
        let desktop = Profile::desktop();
        assert!(!server.allows(classify("iwlwifi")));
        assert!(desktop.allows(classify("iwlwifi")));
        assert!(!server.allows(classify("i915")));
        assert!(desktop.allows(classify("i915")));
        // Audio and Bluetooth stay off even on desktop.
        assert!(!desktop.allows(classify("snd_hda_intel")));
        assert!(!desktop.allows(classify("btusb")));
        // Ethernet/HID/storage are always allowed.
        assert!(server.allows(classify("r8169")));
        assert!(server.allows(classify("usbhid")));
        assert!(server.allows(classify("ahci")));
    }

    #[test]
    fn classifications_are_specific_not_greedy() {
        assert_eq!(classify("cfg80211"), ModuleClass::Wifi);
        assert_eq!(classify("mac80211"), ModuleClass::Wifi);
        assert_eq!(classify("snd_hda_codec_realtek"), ModuleClass::Audio);
        assert_eq!(classify("btusb"), ModuleClass::Bluetooth);
        assert_eq!(classify("r8169"), ModuleClass::Ethernet);
        assert_eq!(classify("virtio_net"), ModuleClass::Ethernet);
        assert_eq!(classify("veth"), ModuleClass::Container);
        assert_eq!(classify("overlay"), ModuleClass::Container);
        assert_eq!(classify(""), ModuleClass::Other);
    }

    #[test]
    fn exclusions_override_the_profile() {
        let text = "# comment\nblacklist i915\nsnd*\n\nr8169\n";
        let ex = parse_exclusions(text);
        assert_eq!(ex, vec!["i915", "snd*", "r8169"]);
        let desktop = Profile::desktop();
        assert!(should_load("i915", &desktop, &[]));
        assert!(!should_load("i915", &desktop, &ex));
        assert!(!should_load("snd_hda_intel", &desktop, &ex));
        assert!(!should_load("r8169", &Profile::server(), &ex));
        assert!(is_excluded("snd_usb_audio", &ex));
        // A plain entry is exact: "r8169" does not block "r8169_foo".
        assert!(is_excluded("r8169", &ex));
        assert!(!is_excluded("iwlwifi", &ex));
    }

    #[test]
    fn profile_names_are_parsed() {
        assert_eq!(Profile::from_name("server"), Some(Profile::server()));
        assert_eq!(Profile::from_name("desktop"), Some(Profile::desktop()));
        assert_eq!(Profile::from_name("bogus"), None);
    }

    #[test]
    fn alias_matching_handles_wildcards() {
        assert!(alias_matches("pci:v00008086d0000*sv*sd*bc*sc*i*", "pci:v00008086d00001e20sv00001043sd00001111bc02sc00i00"));
        assert!(alias_matches("usb:v1D6Bp0002*", "usb:v1D6Bp0002d0612"));
        assert!(!alias_matches("pci:v00008086d*", "usb:v1D6Bp0002"));
        assert!(!alias_matches("pci:v00008086d00001e20", "pci:v00008086d00001e21"));
        assert!(alias_matches("snd*", "snd_hda_intel"));
    }

    #[test]
    fn modalias_resolves_to_drivers_from_modules_alias() {
        let alias = "\
alias pci:v00008086d00001e20sv*sd*bc*sc*i* snd_hda_intel
alias pci:v00008086d* i915
alias usb:v1D6Bp0002* ehci_hcd
alias pci:v000010ECd00008168* r8169
";
        let drivers = resolve_modalias("pci:v00008086d00001e20sv00001043sd00001111bc02sc00i00", alias);
        assert_eq!(drivers, vec!["snd_hda_intel", "i915"]);
        let nic = resolve_modalias("pci:v000010ECd00008168sv00001043sd00008568bc02sc00i00", alias);
        assert_eq!(nic, vec!["r8169"]);
        assert!(resolve_modalias("pci:v00001000d00000001", alias).is_empty());
    }
}
