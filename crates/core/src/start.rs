//! Trạng thái, tìm kiếm tiếng Việt không dấu và xác nhận nguồn 2 bước cho Start Menu riêng.

use crate::data::Pic;

#[derive(Clone, Debug, PartialEq)]
pub struct StartApp {
    pub name: String,
    pub path: String,
    pub folder: String,
    pub icon: Option<Pic>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerKind {
    Sleep,
    Restart,
    Shutdown,
}

impl PowerKind {
    pub const fn confirm_label(self) -> &'static str {
        match self {
            Self::Sleep => "Bấm lại để ngủ",
            Self::Restart => "Bấm lại khởi động lại",
            Self::Shutdown => "Bấm lại để tắt máy",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartAction {
    Launch(usize),
    OpenSettings,
    Lock,
    Power(PowerKind),
    Close,
}

/// Bỏ dấu tiếng Việt và hạ chữ thường để gõ `"cai dat"`, `"zalo"`, `"vscode"` đều khớp.
pub fn fold_vi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars().flat_map(char::to_lowercase) {
        let base = match ch {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ'
            | 'ẩ' | 'ẫ' | 'ậ' => 'a',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'e',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ'
            | 'ở' | 'ỡ' | 'ợ' => 'o',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'u',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
            'đ' => 'd',
            other => other,
        };
        out.push(base);
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct StartState {
    pub apps: Vec<StartApp>,
    folded: Vec<String>,
    pub query: String,
    pub hits: Vec<usize>,
    pub selected: usize,
    pub hovered: Option<usize>,
    pub scroll: f32,
    pub confirm_power: Option<PowerKind>,
}

impl StartState {
    pub fn set_apps(&mut self, apps: Vec<StartApp>) {
        self.folded = apps
            .iter()
            .map(|a| format!("{} {}", fold_vi(&a.name), fold_vi(&a.folder)))
            .collect();
        self.apps = apps;
        self.refilter();
    }

    pub fn reset_open(&mut self) {
        self.query.clear();
        self.scroll = 0.0;
        self.hovered = None;
        self.confirm_power = None;
        self.refilter();
    }

    pub fn push_char(&mut self, ch: char) {
        if self.query.chars().count() < 64 {
            self.query.push(ch);
            self.scroll = 0.0;
            self.confirm_power = None;
            self.refilter();
        }
    }

    pub fn backspace(&mut self) {
        if self.query.pop().is_some() {
            self.scroll = 0.0;
            self.confirm_power = None;
            self.refilter();
        }
    }

    pub fn clear_or_close(&mut self) -> bool {
        if self.confirm_power.take().is_some() {
            return false;
        }
        if !self.query.is_empty() {
            self.query.clear();
            self.scroll = 0.0;
            self.refilter();
            return false;
        }
        true
    }

    pub fn refilter(&mut self) {
        let q = fold_vi(self.query.trim());
        self.hits.clear();
        if q.is_empty() {
            self.hits.extend(0..self.apps.len());
        } else {
            let tokens: Vec<&str> = q.split_whitespace().collect();
            let mut ranked: Vec<(u8, usize)> = self
                .apps
                .iter()
                .enumerate()
                .filter_map(|(i, app)| {
                    let hay = &self.folded[i];
                    if !tokens.iter().all(|tok| hay.contains(tok)) {
                        return None;
                    }
                    let name_f = fold_vi(&app.name);
                    let rank = if name_f.starts_with(&q) {
                        0
                    } else if name_f.contains(&q) {
                        1
                    } else {
                        2
                    };
                    Some((rank, i))
                })
                .collect();
            ranked.sort_by_key(|&(rank, i)| (rank, i));
            self.hits.extend(ranked.into_iter().map(|(_, i)| i));
        }
        self.selected = if self.hits.is_empty() {
            0
        } else {
            self.selected.min(self.hits.len() - 1)
        };
    }

    pub fn selected_app(&self) -> Option<usize> {
        self.hits.get(self.selected).copied()
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.hits.is_empty() {
            return;
        }
        let max = self.hits.len() as isize - 1;
        self.selected = (self.selected as isize + delta).clamp(0, max) as usize;
    }

    /// Trả `Some(kind)` khi người dùng đã bấm xác nhận lần hai.
    pub fn press_power(&mut self, kind: PowerKind) -> Option<PowerKind> {
        if self.confirm_power == Some(kind) {
            self.confirm_power = None;
            Some(kind)
        } else {
            self.confirm_power = Some(kind);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> StartApp {
        StartApp {
            name: name.into(),
            path: format!(r"C:\{name}.lnk"),
            folder: "Apps".into(),
            icon: None,
        }
    }

    #[test]
    fn vietnamese_search_and_two_click_power_confirm() {
        let mut st = StartState::default();
        st.set_apps(vec![app("Cài đặt"), app("Google Chrome"), app("Zalo")]);
        for ch in "cai dat".chars() {
            st.push_char(ch);
        }
        assert_eq!(st.hits, vec![0]);
        assert!(!st.clear_or_close());
        assert!(st.query.is_empty());
        assert_eq!(st.hits.len(), 3);
        assert!(st.clear_or_close());

        assert_eq!(st.press_power(PowerKind::Shutdown), None);
        assert_eq!(st.confirm_power, Some(PowerKind::Shutdown));
        assert_eq!(st.press_power(PowerKind::Restart), None);
        assert_eq!(st.press_power(PowerKind::Restart), Some(PowerKind::Restart));
    }
}
