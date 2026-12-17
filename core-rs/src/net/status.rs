// SPDX-License-Identifier: GPL-3.0-or-later
//! Status helpers: parse `ip -4 -br addr`, `ip route` and `/etc/resolv.conf`,
//! then render the human table or dependency-free JSON.

/// One interface row of `tiny-net status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusRow {
    pub iface: String,
    pub up: bool,
    pub driver: Option<String>,
    pub ip: Vec<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    pub wifi: Option<String>,
}

/// Parse `ip -4 -br addr` into `(iface, addresses)` pairs.
pub fn parse_ip_brief(text: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(iface) = fields.next() else {
            continue;
        };
        let _state = fields.next();
        let addresses: Vec<String> = fields.map(|value| value.to_string()).collect();
        out.push((iface.to_string(), addresses));
    }
    out
}

/// Parse `ip route` into `(iface, default gateway)` pairs.
pub fn parse_default_gateways(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut gateway = None;
        let mut iface = None;
        let mut fields = line.split_whitespace();
        if fields.next() != Some("default") {
            continue;
        }
        while let Some(token) = fields.next() {
            match token {
                "via" => gateway = fields.next().map(|value| value.to_string()),
                "dev" => iface = fields.next().map(|value| value.to_string()),
                _ => {}
            }
        }
        if let (Some(iface), Some(gateway)) = (iface, gateway) {
            out.push((iface, gateway));
        }
    }
    out
}

/// Parse the `nameserver` entries of `/etc/resolv.conf`.
pub fn parse_resolv_conf(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(value) = line.strip_prefix("nameserver") {
            let value = value.trim();
            if !value.is_empty() && !out.iter().any(|item| item == value) {
                out.push(value.to_string());
            }
        }
    }
    out
}

/// Build the table shown by `tiny-net status`.
pub fn render_status_table(rows: &[StatusRow]) -> String {
    let mut out = format!(
        "{:<10} {:<6} {:<12} {:<18} {:<16} {}\n",
        "IFACE", "ESTADO", "DRIVER", "IP", "GW", "DNS"
    );
    for row in rows {
        out.push_str(&format!(
            "{:<10} {:<6} {:<12} {:<18} {:<16} {}\n",
            row.iface,
            if row.up { "UP" } else { "DOWN" },
            row.driver.as_deref().unwrap_or("-"),
            if row.ip.is_empty() {
                "-".to_string()
            } else {
                row.ip.join(",")
            },
            row.gateway.as_deref().unwrap_or("-"),
            if row.dns.is_empty() {
                "-".to_string()
            } else {
                row.dns.join(",")
            },
        ));
        if let Some(wifi) = &row.wifi {
            out.push_str(&format!("  wifi: {wifi}\n"));
        }
    }
    out
}

/// Escape a string for a JSON document without pulling in `serde`.
pub fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

fn json_array(values: &[String]) -> String {
    let items: Vec<String> = values
        .iter()
        .map(|value| format!("\"{}\"", json_escape(value)))
        .collect();
    format!("[{}]", items.join(","))
}

fn json_optional(value: &Option<String>) -> String {
    match value {
        Some(value) => format!("\"{}\"", json_escape(value)),
        None => "null".to_string(),
    }
}

/// Render status rows as a JSON array of objects.
pub fn render_status_json(rows: &[StatusRow]) -> String {
    let mut objects = Vec::new();
    for row in rows {
        objects.push(format!(
            "{{\"iface\":\"{}\",\"up\":{},\"driver\":{},\"ip\":{},\"gateway\":{},\"dns\":{},\"wifi\":{}}}",
            json_escape(&row.iface),
            row.up,
            json_optional(&row.driver),
            json_array(&row.ip),
            json_optional(&row.gateway),
            json_array(&row.dns),
            json_optional(&row.wifi),
        ));
    }
    format!("[{}]\n", objects.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ip_brief() {
        let text = "\
lo               UNKNOWN        127.0.0.1/8
eth0             UP             192.168.1.5/24 10.0.0.2/24
wlan0            DOWN
";
        let parsed = parse_ip_brief(text);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[1].0, "eth0");
        assert_eq!(parsed[1].1, vec!["192.168.1.5/24", "10.0.0.2/24"]);
        assert!(parsed[2].1.is_empty());
    }

    #[test]
    fn parses_default_gateways() {
        let text = "\
default via 192.168.1.1 dev eth0 proto dhcp metric 100
192.168.1.0/24 dev eth0 scope link
default via 10.0.0.1 dev wlan0 metric 600
";
        let gateways = parse_default_gateways(text);
        assert_eq!(
            gateways,
            vec![
                ("eth0".to_string(), "192.168.1.1".to_string()),
                ("wlan0".to_string(), "10.0.0.1".to_string())
            ]
        );
    }

    #[test]
    fn parses_resolv_conf() {
        let text = "# generated\nnameserver 1.1.1.1\nnameserver 9.9.9.9\nnameserver 1.1.1.1\n";
        assert_eq!(parse_resolv_conf(text), vec!["1.1.1.1", "9.9.9.9"]);
    }

    #[test]
    fn renders_table_and_json() {
        let rows = vec![StatusRow {
            iface: "eth0".into(),
            up: true,
            driver: Some("e1000e".into()),
            ip: vec!["192.168.1.5/24".into()],
            gateway: Some("192.168.1.1".into()),
            dns: vec!["1.1.1.1".into()],
            wifi: None,
        }];
        let table = render_status_table(&rows);
        assert!(table.contains("IFACE"));
        assert!(table.contains("UP"));
        assert!(table.contains("e1000e"));
        assert!(table.contains("192.168.1.5/24"));

        let json = render_status_json(&rows);
        assert!(json.starts_with('['));
        assert!(json.contains("\"iface\":\"eth0\""));
        assert!(json.contains("\"up\":true"));
        assert!(json.contains("\"gateway\":\"192.168.1.1\""));
        assert!(json.trim_end().ends_with(']'));
    }

    #[test]
    fn json_escapes_special_characters() {
        assert_eq!(json_escape("a\"b\\c\n"), "a\\\"b\\\\c\\n");
        assert_eq!(json_escape("\u{1}"), "\\u0001");
        let rows = vec![StatusRow {
            iface: "w\"0".into(),
            up: false,
            driver: None,
            ip: vec![],
            gateway: None,
            dns: vec![],
            wifi: Some("ca\"fe".into()),
        }];
        let json = render_status_json(&rows);
        assert!(json.contains("\"driver\":null"));
        assert!(json.contains("w\\\"0"));
        assert!(json.contains("ca\\\"fe"));
    }

    fn valid_json(text: &str) -> bool {
        struct Parser<'a> {
            bytes: &'a [u8],
            index: usize,
        }
        impl<'a> Parser<'a> {
            fn peek(&self) -> Option<u8> {
                self.bytes.get(self.index).copied()
            }
            fn ws(&mut self) {
                while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
                    self.index += 1;
                }
            }
            fn literal(&mut self, word: &str) -> bool {
                if self.bytes[self.index..].starts_with(word.as_bytes()) {
                    self.index += word.len();
                    true
                } else {
                    false
                }
            }
            fn string(&mut self) -> bool {
                if self.peek() != Some(b'"') {
                    return false;
                }
                self.index += 1;
                while let Some(ch) = self.peek() {
                    self.index += 1;
                    match ch {
                        b'"' => return true,
                        b'\\' => match self.peek() {
                            Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                                self.index += 1;
                            }
                            Some(b'u') => {
                                self.index += 1;
                                for _ in 0..4 {
                                    match self.peek() {
                                        Some(hex) if hex.is_ascii_hexdigit() => self.index += 1,
                                        _ => return false,
                                    }
                                }
                            }
                            _ => return false,
                        },
                        value if value < 0x20 => return false,
                        _ => {}
                    }
                }
                false
            }
            fn value(&mut self) -> bool {
                self.ws();
                match self.peek() {
                    Some(b'[') => self.array(),
                    Some(b'{') => self.object(),
                    Some(b'"') => self.string(),
                    Some(b't') => self.literal("true"),
                    Some(b'f') => self.literal("false"),
                    Some(b'n') => self.literal("null"),
                    Some(value) if value == b'-' || value.is_ascii_digit() => {
                        self.index += 1;
                        while matches!(self.peek(), Some(d) if d.is_ascii_digit() || matches!(d, b'.' | b'e' | b'E' | b'+' | b'-'))
                        {
                            self.index += 1;
                        }
                        true
                    }
                    _ => false,
                }
            }
            fn array(&mut self) -> bool {
                self.index += 1;
                self.ws();
                if self.peek() == Some(b']') {
                    self.index += 1;
                    return true;
                }
                loop {
                    if !self.value() {
                        return false;
                    }
                    self.ws();
                    match self.peek() {
                        Some(b',') => self.index += 1,
                        Some(b']') => {
                            self.index += 1;
                            return true;
                        }
                        _ => return false,
                    }
                }
            }
            fn object(&mut self) -> bool {
                self.index += 1;
                self.ws();
                if self.peek() == Some(b'}') {
                    self.index += 1;
                    return true;
                }
                loop {
                    self.ws();
                    if !self.string() {
                        return false;
                    }
                    self.ws();
                    if self.peek() != Some(b':') {
                        return false;
                    }
                    self.index += 1;
                    if !self.value() {
                        return false;
                    }
                    self.ws();
                    match self.peek() {
                        Some(b',') => self.index += 1,
                        Some(b'}') => {
                            self.index += 1;
                            return true;
                        }
                        _ => return false,
                    }
                }
            }
        }
        let mut parser = Parser {
            bytes: text.as_bytes(),
            index: 0,
        };
        parser.value() && {
            parser.ws();
            parser.index == parser.bytes.len()
        }
    }

    #[test]
    fn rendered_json_is_valid_and_echo_free() {
        let rows = vec![
            StatusRow {
                iface: "eth0".into(),
                up: true,
                driver: Some("e1000e".into()),
                ip: vec!["192.168.1.5/24".into()],
                gateway: Some("192.168.1.1".into()),
                dns: vec!["1.1.1.1".into()],
                wifi: None,
            },
            StatusRow {
                iface: "wlan0".into(),
                up: false,
                driver: None,
                ip: vec![],
                gateway: None,
                dns: vec![],
                wifi: Some("Cafe \"Net\"".into()),
            },
        ];
        let json = render_status_json(&rows);
        assert!(json.starts_with('['));
        assert!(!json.contains("$ "));
        assert!(valid_json(&json), "JSON inválido: {json}");
        assert!(valid_json(&render_status_json(&[])));
    }
}
