// SPDX-License-Identifier: GPL-3.0-or-later
//! Wi-Fi helpers: `wpa_supplicant` configuration, secret masking and parsers
//! for `iw scan`, `iw link` and `wpa_cli status` output.

/// One visible network from `iw dev <iface> scan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal_dbm: Option<i32>,
    pub frequency_mhz: Option<u32>,
    pub security: Vec<String>,
}

/// Escape a value for a quoted `wpa_supplicant` field.
pub fn escape_wpa(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Reject values that cannot be represented safely on a single config line.
/// Newlines would inject directives and NUL cannot be stored in the file.
pub fn validate_value(value: &str) -> Result<(), &'static str> {
    if value.contains('\n') || value.contains('\r') {
        return Err("el valor no puede contener saltos de línea");
    }
    if value.contains('\0') {
        return Err("el valor no puede contener NUL");
    }
    Ok(())
}

/// Build the `/run/tiny-net/<if>.conf` content for `ssid`/`psk`.
pub fn wpa_config(ssid: &str, password: Option<&str>) -> String {
    let mut out =
        String::from("ctrl_interface=/run/wpa_supplicant\nupdate_config=1\n\nnetwork={\n");
    out.push_str(&format!("\tssid=\"{}\"\n", escape_wpa(ssid)));
    match password {
        Some(password) if !password.is_empty() => {
            out.push_str(&format!("\tpsk=\"{}\"\n", escape_wpa(password)));
        }
        _ => out.push_str("\tkey_mgmt=NONE\n"),
    }
    out.push_str("}\n");
    out
}

/// Mask every `psk=...` value so logs never contain the passphrase.
pub fn mask_psk(text: &str) -> String {
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(body) => (body, "\n"),
            None => (line, ""),
        };
        match body.find("psk=") {
            Some(index) => {
                let prefix = &body[..index + 4];
                let value = &body[index + 4..];
                out.push_str(prefix);
                if value.starts_with('"') {
                    let masked = match value[1..].find('"') {
                        Some(end) => &value[end + 2..],
                        None => "",
                    };
                    out.push_str("\"***\"");
                    out.push_str(masked);
                } else {
                    let end = value.find(char::is_whitespace).unwrap_or(value.len());
                    out.push_str("***");
                    out.push_str(&value[end..]);
                }
                out.push_str(newline);
            }
            None => {
                out.push_str(body);
                out.push_str(newline);
            }
        }
    }
    out
}

/// Parse the text output of `iw dev <iface> scan`.
pub fn parse_iw_scan(text: &str) -> Vec<WifiNetwork> {
    let mut networks = Vec::new();
    let mut current: Option<WifiNetwork> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("BSS ") {
            if let Some(network) = current.take() {
                networks.push(network);
            }
            current = Some(WifiNetwork {
                ssid: String::new(),
                signal_dbm: None,
                frequency_mhz: None,
                security: Vec::new(),
            });
            continue;
        }
        let Some(network) = current.as_mut() else {
            continue;
        };
        if let Some(value) = trimmed.strip_prefix("SSID:") {
            network.ssid = value.trim().to_string();
        } else if let Some(value) = trimmed.strip_prefix("signal:") {
            network.signal_dbm = value
                .split_whitespace()
                .next()
                .and_then(|token| token.parse::<f64>().ok())
                .map(|signal| signal as i32);
        } else if let Some(value) = trimmed.strip_prefix("freq:") {
            network.frequency_mhz = value
                .split_whitespace()
                .next()
                .and_then(|token| token.parse::<f32>().ok())
                .map(|freq| freq as u32);
        } else if trimmed.starts_with("RSN:") {
            if !network.security.iter().any(|item| item == "WPA2") {
                network.security.push("WPA2".into());
            }
        } else if trimmed.starts_with("WPA:") {
            if !network.security.iter().any(|item| item == "WPA") {
                network.security.push("WPA".into());
            }
        }
    }
    if let Some(network) = current {
        networks.push(network);
    }
    networks.retain(|network| !network.ssid.is_empty());
    networks.sort_by(|left, right| {
        right
            .signal_dbm
            .unwrap_or(-999)
            .cmp(&left.signal_dbm.unwrap_or(-999))
            .then_with(|| left.ssid.cmp(&right.ssid))
    });
    networks
}

/// Does `wpa_cli status` report a completed association?
pub fn wpa_status_completed(text: &str) -> bool {
    text.lines().any(|line| {
        line.trim()
            .eq_ignore_ascii_case("wpa_state=COMPLETED")
    })
}

/// Does `iw dev <iface> link` report an association?
pub fn iw_link_connected(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        line.starts_with("Connected to") || line.starts_with("SSID:")
    })
}

/// Extract the SSID from `iw dev <iface> link` output.
pub fn iw_link_ssid(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("SSID:"))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Extract the SSID from `wpa_cli status` output.
pub fn wpa_status_ssid(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("ssid="))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_and_validation() {
        assert_eq!(escape_wpa("a\\b\"c"), "a\\\\b\\\"c");
        assert!(validate_value("normal ssid").is_ok());
        assert!(validate_value("bad\nssid").is_err());
        assert!(validate_value("bad\rssid").is_err());
        assert!(validate_value("bad\0ssid").is_err());
    }

    #[test]
    fn config_escapes_and_supports_open_networks() {
        let text = wpa_config("my\"net", Some("p\\ass"));
        assert!(text.contains("ssid=\"my\\\"net\""));
        assert!(text.contains("psk=\"p\\\\ass\""));
        let open = wpa_config("open", None);
        assert!(open.contains("key_mgmt=NONE"));
        assert!(!open.contains("psk="));
    }

    #[test]
    fn psk_is_masked_in_logs() {
        let text = "network={\n\tssid=\"cafe\"\n\tpsk=\"hunter2\"\n}\n";
        let masked = mask_psk(text);
        assert!(!masked.contains("hunter2"));
        assert!(masked.contains("psk=\"***\""));
        assert!(masked.contains("ssid=\"cafe\""));
        assert_eq!(mask_psk("psk=plain trailing"), "psk=*** trailing");
        assert_eq!(mask_psk("no secret here"), "no secret here");
    }

    #[test]
    fn scan_parser_reads_real_output() {
        let text = "\
BSS 00:11:22:33:44:55(on wlan0)
\tfreq: 2412
\tsignal: -42.00 dBm
\tSSID: CafeGuest
\tRSN:
\t\t* Version: 1
BSS 66:77:88:99:aa:bb(on wlan0)
\tfreq: 5180
\tsignal: -71.50 dBm
\tSSID: Office-5G
";
        let networks = parse_iw_scan(text);
        assert_eq!(networks.len(), 2);
        assert_eq!(networks[0].ssid, "CafeGuest");
        assert_eq!(networks[0].signal_dbm, Some(-42));
        assert_eq!(networks[0].frequency_mhz, Some(2412));
        assert_eq!(networks[0].security, vec!["WPA2"]);
        assert_eq!(networks[1].ssid, "Office-5G");
    }

    #[test]
    fn scan_parser_skips_hidden_and_sorts_by_signal() {
        let text = "\
BSS aa
\tSSID:
\tSSID: weak
\tsignal: -80 dBm
BSS bb
\tSSID: strong
\tsignal: -40 dBm
";
        let networks = parse_iw_scan(text);
        assert_eq!(networks.len(), 2);
        assert_eq!(networks[0].ssid, "strong");
        assert_eq!(networks[1].ssid, "weak");
    }

    #[test]
    fn association_parsers() {
        assert!(wpa_status_completed("bssid=aa\nssid=cafe\nwpa_state=COMPLETED\n"));
        assert!(!wpa_status_completed("wpa_state=SCANNING\n"));
        assert_eq!(
            wpa_status_ssid("bssid=aa\nssid=cafe\nwpa_state=COMPLETED\n").as_deref(),
            Some("cafe")
        );
        assert!(iw_link_connected("Connected to 00:11:22:33:44:55\nSSID: cafe\n"));
        assert!(!iw_link_connected("Not connected.\n"));
        assert_eq!(
            iw_link_ssid("Connected to aa\n\tSSID: cafe\n").as_deref(),
            Some("cafe")
        );
    }
}
