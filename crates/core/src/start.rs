//! Trạng thái, tìm kiếm tiếng Việt không dấu và điều hướng theo mục cho Start Menu riêng.

use crate::data::Pic;

#[derive(Clone, Debug, PartialEq)]
pub struct StartApp {
    pub name: String,
    pub path: String,
    pub folder: String,
    pub icon: Option<Pic>,
    /// Có trong danh sách ghim trên taskbar Windows.
    pub pinned: bool,
    /// Công cụ quản trị/lập trình ít dùng, xếp xuống cuối.
    pub system: bool,
}

/// Một mục trong lưới Start: `len` ứng dụng liên tiếp trong `hits`, bắt đầu từ `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Section {
    pub title: &'static str,
    pub start: usize,
    pub len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerKind {
    Sleep,
    Restart,
    Shutdown,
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
    /// Các mục của lưới khi chưa tìm kiếm; rỗng khi đang tìm.
    pub sections: Vec<Section>,
    pub selected: usize,
    pub scroll: f32,
    /// Lựa chọn chỉ có hiệu lực khi đang tìm hoặc đã dùng phím mũi tên/chuột.
    pub navigating: bool,
    /// Hàng nút nguồn ở chân menu đang mở.
    pub power_open: bool,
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
        self.query_changed();
    }

    /// Lọc lại và đưa lựa chọn về kết quả đầu, để Enter luôn mở mục khớp nhất.
    fn query_changed(&mut self) {
        self.scroll = 0.0;
        self.selected = 0;
        self.power_open = false;
        self.navigating = !self.query.trim().is_empty();
        self.refilter();
    }

    pub fn push_char(&mut self, ch: char) {
        if self.query.chars().count() < 64 {
            self.query.push(ch);
            self.query_changed();
        }
    }

    pub fn backspace(&mut self) {
        if self.query.pop().is_some() {
            self.query_changed();
        }
    }

    pub fn clear_or_close(&mut self) -> bool {
        if std::mem::take(&mut self.power_open) {
            return false;
        }
        if !self.query.is_empty() {
            self.query.clear();
            self.query_changed();
            return false;
        }
        true
    }

    pub fn refilter(&mut self) {
        let q = fold_vi(self.query.trim());
        self.hits.clear();
        self.sections.clear();
        if q.is_empty() {
            self.add_section("Đã ghim", |a| a.pinned);
            self.add_section("Ứng dụng", |a| !a.system);
            self.add_section("Công cụ hệ thống", |a| a.system);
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
                    } else if name_f.split_whitespace().any(|word| word.starts_with(tokens[0])) {
                        1
                    } else if name_f.contains(&q) {
                        2
                    } else {
                        3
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

    fn add_section(&mut self, title: &'static str, keep: impl Fn(&StartApp) -> bool) {
        let start = self.hits.len();
        self.hits.extend(self.apps.iter().enumerate().filter(|(_, a)| keep(a)).map(|(i, _)| i));
        let len = self.hits.len() - start;
        if len > 0 {
            self.sections.push(Section { title, start, len });
        }
    }

    pub fn selected_app(&self) -> Option<usize> {
        if !self.navigating {
            return None;
        }
        self.hits.get(self.selected).copied()
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.hits.is_empty() {
            return;
        }
        // Phím mũi tên đầu tiên chỉ làm hiện lựa chọn.
        if !std::mem::replace(&mut self.navigating, true) {
            return;
        }
        let max = self.hits.len() as isize - 1;
        self.selected = (self.selected as isize + delta).clamp(0, max) as usize;
    }

    /// Lên/xuống một hàng trong lưới, giữ cột và nhảy qua ranh giới giữa các mục.
    pub fn move_row(&mut self, down: bool, cols: usize) {
        if self.sections.is_empty() {
            return self.move_selection(if down { 1 } else { -1 });
        }
        if !std::mem::replace(&mut self.navigating, true) {
            return;
        }
        let Some(at) = self.sections.iter().position(|s| (s.start..s.start + s.len).contains(&self.selected)) else {
            return;
        };
        let sec = self.sections[at];
        let (row, col) = ((self.selected - sec.start) / cols, (self.selected - sec.start) % cols);
        let last_row = (sec.len - 1) / cols;
        let (sec, row) = if down && row < last_row {
            (sec, row + 1)
        } else if !down && row > 0 {
            (sec, row - 1)
        } else if down && at + 1 < self.sections.len() {
            (self.sections[at + 1], 0)
        } else if !down && at > 0 {
            let prev = self.sections[at - 1];
            (prev, (prev.len - 1) / cols)
        } else {
            return;
        };
        self.selected = sec.start + (row * cols + col).min(sec.len - 1);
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
            pinned: false,
            system: false,
        }
    }

    #[test]
    fn home_sections_and_arrow_navigation() {
        let mut st = StartState::default();
        let mut apps: Vec<StartApp> = ["A", "B", "C", "D", "E"].map(app).into();
        apps[1].pinned = true;
        apps[4].system = true;
        st.set_apps(apps);
        // hits: ghim [B], tất cả [A B C D], hệ thống [E]
        assert_eq!(st.hits, [1, 0, 1, 2, 3, 4]);
        assert_eq!(st.sections.iter().map(|s| s.len).collect::<Vec<_>>(), [1, 4, 1]);

        assert_eq!(st.selected_app(), None);
        st.move_row(true, 3);
        assert_eq!(st.selected, 0);
        st.move_row(true, 3);
        assert_eq!(st.selected, 1);
        st.move_selection(2);
        st.move_row(true, 3);
        assert_eq!(st.selected, 4);
        st.move_row(true, 3);
        assert_eq!(st.selected, 5);
        st.move_row(false, 3);
        assert_eq!(st.selected, 4);
        st.push_char('b');
        assert!(st.sections.is_empty());
        assert_eq!(st.hits, [1]);
    }

    #[test]
    fn typing_resets_selection_and_prefers_word_start() {
        let mut st = StartState::default();
        st.set_apps(vec![app("Barcode"), app("Discord"), app("Visual Studio Code")]);
        st.selected = 2;
        for ch in "cod".chars() {
            st.push_char(ch);
        }
        assert_eq!(st.selected_app(), Some(2));
        assert_eq!(st.hits, vec![2, 0]);
        st.selected = 1;
        st.reset_open();
        assert_eq!(st.selected, 0);
    }

    #[test]
    fn vietnamese_search_and_escape_steps() {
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
        st.power_open = true;
        assert!(!st.clear_or_close());
        assert!(!st.power_open);
    }
}
