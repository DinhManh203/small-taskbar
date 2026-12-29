//! Pin của thiết bị không dây (chuột, tai nghe...) do ứng dụng BatteryHub ghi ra `status.json`.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GadgetKind {
    Mouse,
    Keyboard,
    Headset,
    Gamepad,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gadget {
    pub name: String,
    pub kind: GadgetKind,
    pub percent: u8,
    pub charging: bool,
    pub low: bool,
    /// Số đo còn mới; `false` là lần đọc cũ vì thiết bị đang ngủ.
    pub live: bool,
}

impl Gadget {
    pub fn describe(&self) -> String {
        let note = match (self.charging, self.low, self.live) {
            (true, ..) => " · Đang sạc",
            (false, true, _) => " · Pin yếu",
            (false, false, false) => " · Đang ngủ",
            _ => "",
        };
        format!("{} · Pin {}%{note}", self.name, self.percent)
    }
}

/// Đọc danh sách thiết bị; file hỏng hay đang ghi dở thì trả về `None` để giữ số cũ.
pub fn parse_status(text: &str) -> Option<Vec<Gadget>> {
    let mut p = Parser { rest: text.trim_start_matches('\u{feff}') };
    let root = p.value(0)?;
    let Json::List(items) = root.get("devices")? else {
        return None;
    };
    let read = |d: &Json| {
        let flag = |key| matches!(d.get(key), Some(Json::Bool(true)));
        let text = |key| match d.get(key) {
            Some(Json::Text(s)) => s.clone(),
            _ => String::new(),
        };
        let Some(&Json::Number(percent)) = d.get("percent") else {
            return None;
        };
        // Thiết bị đã ngắt thì thôi; thiết bị ngủ vẫn giữ số đo gần nhất.
        if !(0.0..=100.0).contains(&percent) || !(flag("connected") || flag("asleep")) {
            return None;
        }
        Some(Gadget {
            name: text("name"),
            kind: match text("kind").as_str() {
                "mouse" => GadgetKind::Mouse,
                "keyboard" => GadgetKind::Keyboard,
                "headset" | "headphones" | "earbuds" | "speaker" => GadgetKind::Headset,
                "gamepad" | "controller" => GadgetKind::Gamepad,
                _ => GadgetKind::Other,
            },
            percent: percent.round() as u8,
            charging: flag("charging"),
            low: flag("low"),
            live: flag("live"),
        })
    };
    Some(items.iter().filter_map(read).collect())
}

/// Vừa đủ JSON để đọc file trên mà không thêm thư viện ngoài.
enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<Json>),
    Map(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Self::Map(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

const MAX_DEPTH: u32 = 16;

struct Parser<'a> {
    rest: &'a str,
}

impl Parser<'_> {
    fn eat(&mut self, token: &str) -> bool {
        let next = self.rest.trim_start().strip_prefix(token);
        if let Some(next) = next {
            self.rest = next;
        }
        next.is_some()
    }

    fn value(&mut self, depth: u32) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.rest = self.rest.trim_start();
        match self.rest.chars().next()? {
            '{' => self.items('}', |p| {
                let key = p.text()?;
                p.eat(":").then_some(())?;
                Some((key, p.value(depth + 1)?))
            }).map(Json::Map),
            '[' => self.items(']', |p| p.value(depth + 1)).map(Json::List),
            '"' => self.text().map(Json::Text),
            _ => {
                for (word, value) in [("true", Json::Bool(true)), ("false", Json::Bool(false)), ("null", Json::Null)] {
                    if self.eat(word) {
                        return Some(value);
                    }
                }
                let end = self.rest.find(|c: char| !matches!(c, '0'..='9' | '+' | '-' | '.' | 'e' | 'E'));
                let (number, rest) = self.rest.split_at(end.unwrap_or(self.rest.len()));
                self.rest = rest;
                number.parse().ok().map(Json::Number)
            }
        }
    }

    /// Các phần tử cách nhau bởi dấu phẩy, sau dấu mở và tới dấu `close`.
    fn items<T>(&mut self, close: char, mut item: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        self.rest = &self.rest[1..];
        let close = close.to_string();
        let mut out = Vec::new();
        if self.eat(&close) {
            return Some(out);
        }
        loop {
            out.push(item(self)?);
            if self.eat(&close) {
                return Some(out);
            }
            self.eat(",").then_some(())?;
        }
    }

    fn text(&mut self) -> Option<String> {
        self.eat("\"").then_some(())?;
        let mut units: Vec<u16> = Vec::new();
        let mut chars = self.rest.char_indices();
        while let Some((at, c)) = chars.next() {
            let plain = match c {
                '"' => {
                    self.rest = &self.rest[at + 1..];
                    return String::from_utf16(&units).ok();
                }
                '\\' => match chars.next()?.1 {
                    'n' => '\n',
                    't' => '\t',
                    'r' | 'b' | 'f' => ' ',
                    'u' => {
                        let hex: String = chars.by_ref().take(4).map(|(_, c)| c).collect();
                        units.push(u16::from_str_radix(&hex, 16).ok()?);
                        continue;
                    }
                    other => other,
                },
                c => c,
            };
            units.extend_from_slice(plain.encode_utf16(&mut [0; 2]));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "version": 1, "source": "snapshot",
      "devices": [
        {"key": "bt:{0}", "name": "Tai nghe \"A\"", "kind": "headset", "percent": 90, "live": true,
         "charging": false, "asleep": false, "connected": true, "low": false, "millivolts": 0},
        {"key": "x", "name": "Chu\u1ed9t", "kind": "mouse", "percent": 8, "live": false,
         "charging": false, "asleep": true, "connected": false, "low": true},
        {"key": "y", "name": "Tay cầm", "kind": "gamepad", "percent": 50, "connected": false, "asleep": false},
        {"key": "z", "name": "Bút", "kind": "pen", "percent": -1, "connected": true}
      ]
    }"#;

    #[test]
    fn reads_connected_and_sleeping_devices_only() {
        let list = parse_status(SAMPLE).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].name.as_str(), list[0].kind, list[0].percent), ("Tai nghe \"A\"", GadgetKind::Headset, 90));
        assert_eq!((list[1].name.as_str(), list[1].low, list[1].live), ("Chuột", true, false));
        assert_eq!(list[1].describe(), "Chuột · Pin 8% · Pin yếu");
    }

    #[test]
    fn half_written_or_foreign_files_are_ignored() {
        assert!(parse_status("").is_none());
        assert!(parse_status(&SAMPLE[..SAMPLE.len() / 2]).is_none());
        assert!(parse_status("{\"other\": 1}").is_none());
        assert!(parse_status(&"[".repeat(5000)).is_none());
        assert_eq!(parse_status("{\"devices\": []}"), Some(Vec::new()));
    }
}
