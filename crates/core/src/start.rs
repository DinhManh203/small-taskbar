//! Trạng thái, tìm kiếm tiếng Việt không dấu và điều hướng theo mục cho Start Menu riêng.

use std::cmp::Reverse;

use crate::data::Pic;

/// Loại kết quả, xếp theo thứ tự các nhóm khi tìm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    #[default]
    App,
    Setting,
    Folder,
    File,
    Web,
}

impl Kind {
    const ALL: [Self; 5] = [Self::App, Self::Setting, Self::Folder, Self::File, Self::Web];

    pub fn label(self) -> &'static str {
        match self {
            Self::App => "Ứng dụng",
            Self::Setting => "Cài đặt",
            Self::Folder => "Thư mục",
            Self::File => "Tệp",
            Self::Web => "Tìm trên web",
        }
    }

    /// Số dòng tối đa của nhóm, để mọi nhóm đều có chỗ.
    fn limit(self) -> usize {
        match self {
            Self::App | Self::File => 6,
            Self::Setting => 4,
            Self::Folder => 3,
            Self::Web => 1,
        }
    }

    /// Cùng độ khớp thì ứng dụng và cài đặt đứng trước tệp.
    fn handicap(self) -> u8 {
        u8::from(self >= Self::Folder)
    }
}

/// Một ứng dụng, trang cài đặt, tệp, thư mục hoặc lượt tìm trên web.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StartApp {
    pub name: String,
    pub kind: Kind,
    /// Từ khoá thêm để tìm, ngoài tên.
    pub aliases: &'static str,
    /// Không có trong danh sách ứng dụng của Windows (bản không cài đặt, lối tắt trên Desktop): chỉ hiện khi tìm.
    pub loose: bool,
    /// Tên để mở: `shell:AppsFolder\\<mã ứng dụng>`, đường dẫn file hoặc địa chỉ.
    pub path: String,
    /// File thật mà ứng dụng trỏ tới; app Store và trò chơi Steam không có.
    pub target: Option<String>,
    pub icon: Option<Pic>,
    /// Icon lớn cho khung chi tiết khi tìm kiếm.
    pub big_icon: Option<Pic>,
    /// Mức hay dùng do Windows ghi lại, càng lớn càng được ưu tiên khi tìm.
    pub usage: u32,
    /// Hiện trong lưới khi chưa gõ gì; ứng dụng còn lại chỉ hiện khi tìm.
    pub listed: bool,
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

/// Bảng nhỏ mở từ chân Start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FootPanel {
    Account,
    Power,
}

/// Tài khoản Windows hiện ở chân Start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub name: String,
    pub pic: Option<Pic>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartAction {
    Launch(usize),
    RunAsAdmin(usize),
    OpenLocation(usize),
    OpenSettings,
    AccountSettings,
    SignOut,
    /// Đoạn đang gõ vừa đổi: tìm tệp cho nó. Bảng vẫn mở.
    Find,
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
        // Dấu tổ hợp gõ rời (Unicode tổ hợp) thì bỏ luôn.
        if !('\u{300}'..='\u{36F}').contains(&base) {
            out.push(base);
        }
    }
    out
}

/// Phần tên đã bỏ dấu, tách sẵn để so nhanh theo từng phím gõ.
#[derive(Clone, Debug, Default)]
struct SearchKey {
    name: String,
    words: Vec<String>,
    aliases: Vec<String>,
    /// Chữ cái đầu các từ: `Visual Studio Code` → `vsc`.
    initials: String,
    /// Tên file chạy: `regedit`, `cmd`, `taskmgr`...
    exe: String,
}

impl SearchKey {
    fn new(app: &StartApp) -> Self {
        let mut words = Vec::new();
        let mut initials = String::new();
        for word in app.name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
            words.push(fold_vi(word));
            let mut prev_lower = false;
            for (at, c) in word.char_indices() {
                // `WordCraft` tìm được cả bằng `craft`.
                let starts = at == 0 || (prev_lower && c.is_uppercase());
                if starts {
                    initials.push(c);
                    if at > 0 {
                        words.push(fold_vi(&word[at..]));
                    }
                }
                prev_lower = c.is_lowercase();
            }
        }
        let file = app.target.as_deref().and_then(|t| t.rsplit(['\\', '/']).next()).unwrap_or("");
        let stem = fold_vi(file.rsplit_once('.').map_or(file, |(stem, _)| stem));
        // Trình cập nhật chung (`Update.exe`) không nói lên tên ứng dụng.
        let exe = if stem == "update" { String::new() } else { stem };
        let aliases = fold_vi(app.aliases).split_whitespace().map(str::to_owned).collect();
        Self { name: fold_vi(&app.name), words, aliases, initials: fold_vi(&initials), exe }
    }

    /// Độ khớp với chuỗi đã bỏ dấu, nhỏ là khớp hơn; `None` là không khớp.
    fn rank(&self, query: &str) -> Option<u8> {
        if self.name == query || self.exe == query {
            return Some(0);
        }
        if self.name.starts_with(query) {
            return Some(1);
        }
        query.split_whitespace().map(|token| self.rank_token(token)).try_fold(1, |worst, r| Some(worst.max(r?)))
    }

    fn rank_token(&self, token: &str) -> Option<u8> {
        if self.words.iter().any(|w| w.starts_with(token)) {
            return Some(1);
        }
        // Một chữ cái thì chỉ so đầu từ, tránh kéo theo gần hết danh sách.
        token.chars().nth(1)?;
        let alias = self.aliases.iter().any(|w| w.starts_with(token));
        if alias || self.initials.starts_with(token) || self.exe.starts_with(token) {
            return Some(2);
        }
        // Giữa từ thì cần ít nhất ba chữ: `ch` không nên ra mọi `Launcher`.
        if token.chars().nth(2).is_some() && self.name.contains(token) {
            return Some(3);
        }
        // Gõ nhầm một phím: `chorme` vẫn ra Chrome. Từ ngắn thì dễ khớp bừa nên không xét.
        (token.chars().nth(3).is_some() && self.words.iter().any(|w| one_slip(token, w))).then_some(TYPO)
    }
}

const TYPO: u8 = 4;

/// `typed` thành phần đầu của `word` sau đúng một lần sửa: thừa, thiếu, sai hoặc đảo hai chữ kề nhau.
fn one_slip(typed: &str, word: &str) -> bool {
    let (t, w): (Vec<char>, Vec<char>) = (typed.chars().collect(), word.chars().collect());
    let at = t.iter().zip(&w).take_while(|(a, b)| a == b).count();
    // Chữ đầu hiếm khi sai; bỏ qua để kết quả không lan man.
    if at == 0 || at >= t.len() {
        return false;
    }
    let rest = |i: usize, j: usize| w.get(j..).is_some_and(|w| w.starts_with(&t[i..]));
    let swapped = t.len() > at + 1 && w.len() > at + 1 && t[at] == w[at + 1] && t[at + 1] == w[at];
    rest(at + 1, at) || rest(at, at + 1) || rest(at + 1, at + 1) || (swapped && rest(at + 2, at + 2))
}

/// Phần tên đủ để mở lượt tìm trên web.
fn web_item(query: &str) -> StartApp {
    let mut url = String::from("https://www.google.com/search?q=");
    for b in query.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => url.push(char::from(b)),
            b' ' => url.push('+'),
            _ => url.push_str(&format!("%{b:02X}")),
        }
    }
    StartApp { name: query.to_owned(), path: url, kind: Kind::Web, ..Default::default() }
}

/// Số ứng dụng hay dùng hiện sẵn khi mở từ nút Tìm kiếm (ba hàng).
const FREQUENT: usize = 18;

#[derive(Clone, Debug, Default)]
pub struct StartState {
    /// Mở từ nút Tìm kiếm: chưa gõ thì hiện ứng dụng hay dùng thay cho lưới đầy đủ.
    pub finder: bool,
    pub apps: Vec<StartApp>,
    keys: Vec<SearchKey>,
    /// Tệp và thư mục tìm được cho `found_for`.
    found: Vec<StartApp>,
    found_keys: Vec<SearchKey>,
    found_for: String,
    web: StartApp,
    pub query: String,
    /// Kết quả theo thứ tự hiện ra; tra từng mục bằng `item`.
    pub hits: Vec<usize>,
    /// Các nhóm kết quả khi đang tìm, nhóm đầu là mục phù hợp nhất.
    pub groups: Vec<Section>,
    /// Đã nhấn Enter khi tệp chưa tìm xong và chưa có gì để mở.
    pub enter_queued: bool,
    /// Các mục của lưới khi chưa tìm kiếm; rỗng khi đang tìm.
    pub sections: Vec<Section>,
    pub selected: usize,
    pub scroll: f32,
    /// Lựa chọn chỉ có hiệu lực khi đang tìm hoặc đã dùng phím mũi tên/chuột.
    pub navigating: bool,
    /// Lệnh đang chọn trong khung chi tiết (phím mũi tên phải khi tìm kiếm).
    pub action: Option<usize>,
    pub panel: Option<FootPanel>,
}

impl StartState {
    /// Nhận danh sách mới; `false` nếu không có gì đổi. Lựa chọn đang có được giữ nguyên.
    pub fn set_apps(&mut self, apps: Vec<StartApp>) -> bool {
        if self.apps == apps {
            return false;
        }
        let keep = self.chosen_path();
        self.keys = apps.iter().map(SearchKey::new).collect();
        self.apps = apps;
        self.refilter();
        self.choose_path(keep);
        true
    }

    /// Nhận tệp và thư mục tìm được cho `query`; `false` nếu đã gõ tiếp nên kết quả đã cũ.
    pub fn set_found(&mut self, query: &str, items: Vec<StartApp>) -> bool {
        if query != self.query.trim() {
            return false;
        }
        let keep = self.chosen_path();
        self.found_keys = items.iter().map(SearchKey::new).collect();
        self.found = items;
        query.clone_into(&mut self.found_for);
        self.refilter();
        self.choose_path(keep);
        true
    }

    /// Mục thứ `i` theo số trong `hits`: ứng dụng và cài đặt, rồi tệp, cuối cùng là web.
    pub fn item(&self, i: usize) -> Option<&StartApp> {
        let after = i.checked_sub(self.apps.len());
        match after {
            None => self.apps.get(i),
            Some(at) if at < self.found.len() => self.found.get(at),
            Some(at) => (at == self.found.len()).then_some(&self.web),
        }
    }

    /// Mục đang chọn khác mục đầu thì giữ lại qua lần lọc sau.
    fn chosen_path(&self) -> Option<String> {
        let at = Some(self.selected).filter(|&at| at > 0)?;
        self.hits.get(at).and_then(|&i| self.item(i)).map(|a| a.path.clone())
    }

    fn choose_path(&mut self, path: Option<String>) {
        let at = path.and_then(|p| self.hits.iter().position(|&i| self.item(i).is_some_and(|a| a.path == p)));
        self.selected = at.unwrap_or(if self.searching() { 0 } else { self.selected });
    }

    /// Còn chờ tệp, và ngoài web chưa có gì khớp.
    pub fn only_web_yet(&self) -> bool {
        let first = self.hits.first().and_then(|&i| self.item(i));
        self.found_for != self.query.trim() && first.is_some_and(|a| a.kind == Kind::Web)
    }

    pub fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    pub fn reset_open(&mut self, finder: bool) {
        self.finder = finder;
        self.query.clear();
        self.query_changed();
    }

    /// Lọc lại và đưa lựa chọn về kết quả đầu, để Enter luôn mở mục khớp nhất.
    fn query_changed(&mut self) {
        self.scroll = 0.0;
        self.selected = 0;
        self.panel = None;
        self.action = None;
        self.enter_queued = false;
        self.navigating = self.searching();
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
        if self.panel.take().is_some() {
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
        self.groups.clear();
        if q.is_empty() && self.finder {
            self.add_frequent();
        } else if q.is_empty() {
            self.add_section("Đã ghim", |a| a.pinned);
            self.add_section("Ứng dụng", |a| a.listed && !a.system);
            self.add_section("Công cụ hệ thống", |a| a.listed && a.system);
        } else {
            self.rank_all(&q);
        }
        self.selected = if self.hits.is_empty() {
            0
        } else {
            self.selected.min(self.hits.len() - 1)
        };
    }

    /// Mục phù hợp nhất đứng đầu, phần còn lại chia nhóm; web luôn ở cuối.
    fn rank_all(&mut self, q: &str) {
        self.web = web_item(self.query.trim());
        let fresh = self.found_for == self.query.trim();
        let known = self.apps.iter().zip(&self.keys).map(|(a, k)| (a, k, None));
        // Windows có thể khớp theo nội dung tệp nên tên không khớp vẫn giữ, nhưng chỉ với đúng đoạn đang gõ.
        let files = self.found.iter().zip(&self.found_keys).map(|(a, k)| (a, k, fresh.then_some(TYPO)));
        let mut ranked: Vec<_> = known
            .chain(files)
            .enumerate()
            .filter_map(|(i, (app, key, fallback))| {
                // Tệp chạy của ứng dụng đã có trong danh sách thì không hiện lần nữa.
                let runs = |a: &StartApp| a.target.as_ref().is_some_and(|t| t.eq_ignore_ascii_case(&app.path));
                if i >= self.apps.len() && self.apps.iter().any(runs) {
                    return None;
                }
                let rank = key.rank(q).or(fallback)? + app.kind.handicap();
                Some((rank, Reverse(app.usage), app.kind, app.system, !key.name.starts_with(q), i))
            })
            .collect();
        ranked.sort_unstable();
        // Đã có mục khớp thật thì bỏ các mục chỉ khớp nhờ đoán lỗi gõ.
        if ranked.first().is_some_and(|r| r.0 < TYPO) {
            ranked.retain(|r| r.2 >= Kind::Folder || r.0 < TYPO);
        }
        let mut rest = ranked.into_iter();
        if let Some(best) = rest.next() {
            self.hits.push(best.5);
            self.groups.push(Section { title: "Phù hợp nhất", start: 0, len: 1 });
        }
        let rest: Vec<_> = rest.collect();
        for kind in Kind::ALL {
            let start = self.hits.len();
            if kind == Kind::Web {
                self.hits.push(self.apps.len() + self.found.len());
            } else {
                self.hits.extend(rest.iter().filter(|r| r.2 == kind).take(kind.limit()).map(|r| r.5));
            }
            let len = self.hits.len() - start;
            if len > 0 {
                self.groups.push(Section { title: kind.label(), start, len });
            }
        }
    }

    fn add_frequent(&mut self) {
        let mut used: Vec<_> = (0..self.apps.len()).filter(|&i| self.apps[i].usage > 0 && !self.apps[i].loose).collect();
        used.sort_by_key(|&i| Reverse(self.apps[i].usage));
        used.truncate(FREQUENT);
        if used.is_empty() {
            return self.add_section("Đã ghim", |a| a.pinned);
        }
        self.sections.push(Section { title: "Hay dùng", start: 0, len: used.len() });
        self.hits = used;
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

    /// Các lệnh trong khung chi tiết của ứng dụng đang chọn.
    pub fn detail_actions(&self) -> Vec<StartAction> {
        let Some(i) = self.selected_app() else {
            return Vec::new();
        };
        let mut list = vec![StartAction::Launch(i)];
        if let Some(target) = self.item(i).and_then(|a| a.target.as_ref()) {
            let ext = target.rsplit_once('.').map_or("", |(_, ext)| ext);
            if ["exe", "msc", "bat", "cmd"].iter().any(|e| ext.eq_ignore_ascii_case(e)) {
                list.push(StartAction::RunAsAdmin(i));
            }
            list.push(StartAction::OpenLocation(i));
        }
        list
    }

    /// Việc phím Enter sẽ làm.
    pub fn enter_action(&self) -> Option<StartAction> {
        match self.action {
            Some(at) => self.detail_actions().get(at).copied(),
            None => self.selected_app().map(StartAction::Launch),
        }
    }

    /// Phím trái/phải: đi trong lưới, hoặc vào/ra khung chi tiết khi đang tìm.
    pub fn move_side(&mut self, right: bool) {
        if self.searching() {
            self.action = (right && !self.hits.is_empty()).then(|| self.action.unwrap_or(0));
        } else {
            self.move_selection(if right { 1 } else { -1 });
        }
    }

    /// Chọn một kết quả để xem chi tiết mà chưa mở.
    pub fn select(&mut self, at: usize) {
        if at < self.hits.len() {
            self.selected = at;
            self.action = None;
        }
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
            if let Some(at) = self.action {
                let last = self.detail_actions().len().saturating_sub(1);
                self.action = Some(if down { (at + 1).min(last) } else { at.saturating_sub(1) });
                return;
            }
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
        StartApp { name: name.into(), path: name.into(), listed: true, ..Default::default() }
    }

    fn search(st: &mut StartState, query: &str) -> Vec<String> {
        st.reset_open(false);
        query.chars().for_each(|c| st.push_char(c));
        let items = st.hits.iter().filter_map(|&i| st.item(i));
        items.filter(|a| a.kind != Kind::Web).map(|a| a.name.clone()).collect()
    }

    #[test]
    fn search_covers_settings_files_and_web() {
        let file = |name: &str, kind| StartApp { name: name.into(), path: format!(r"C:\Tài liệu\{name}"), kind, ..Default::default() };
        let titles = |st: &StartState| st.groups.iter().map(|g| (g.title, g.len)).collect::<Vec<_>>();
        let mut st = StartState::default();
        let unikey = StartApp { loose: true, usage: 50, listed: false, ..app("UniKeyNT") };
        st.set_apps([app("Google Chrome"), app("Notepad"), unikey].into_iter().chain(crate::settings::pages()).collect());

        assert_eq!(search(&mut st, "unikey"), ["UniKeyNT"]);
        assert_eq!(titles(&st), [("Phù hợp nhất", 1), ("Tìm trên web", 1)]);
        assert_eq!(search(&mut st, "chorme"), ["Google Chrome"]);
        assert_eq!(search(&mut st, "hinh nen")[0], "Hình nền");
        assert_eq!(search(&mut st, "wallpaper"), ["Hình nền"]);
        assert_eq!(search(&mut st, "gỡ cài đặt"), ["Ứng dụng đã cài đặt"]);

        // Tệp về sau: nằm dưới ứng dụng, kết quả của đoạn gõ cũ thì bỏ.
        assert_eq!(search(&mut st, "note"), ["Notepad"]);
        assert!(!st.set_found("not", vec![file("Notes", Kind::Folder)]));
        assert!(st.set_found("note", vec![file("Note họp.docx", Kind::File), file("biên bản.docx", Kind::File), file("Notes", Kind::Folder)]));
        assert_eq!(titles(&st), [("Phù hợp nhất", 1), ("Thư mục", 1), ("Tệp", 2), ("Tìm trên web", 1)]);
        assert_eq!(st.item(st.hits[0]).unwrap().name, "Notepad");
        // Gõ tiếp thì chỉ giữ tệp còn khớp tên trong lúc chờ kết quả mới.
        " hop".chars().for_each(|c| st.push_char(c));
        assert_eq!(titles(&st), [("Phù hợp nhất", 1), ("Tìm trên web", 1)]);
        assert_eq!(st.item(st.hits[0]).unwrap().name, "Note họp.docx");

        // Không có gì khớp: chờ tệp tìm xong rồi Enter mới mở web.
        search(&mut st, "xyz & á");
        assert!(st.only_web_yet());
        assert!(st.set_found("xyz & á", Vec::new()));
        assert!(!st.only_web_yet());
        assert_eq!(st.item(st.hits[0]).unwrap().path, "https://www.google.com/search?q=xyz+%26+%C3%A1");
    }

    #[test]
    fn search_ranks_like_windows() {
        let with = |name: &str, target: &str, usage| StartApp {
            target: (!target.is_empty()).then(|| target.to_string()),
            usage,
            listed: false,
            ..app(name)
        };
        let mut st = StartState::default();
        st.set_apps(vec![
            with("Character Map", r"C:\Windows\charmap.exe", 0),
            with("Command Prompt", r"C:\Windows\cmd.exe", 0),
            with("Discord", r"C:\Discord\Update.exe", 9),
            with("Google Chrome", r"C:\Google\chrome.exe", 500),
            with("Registry Editor", r"C:\Windows\regedit.exe", 0),
            with("Slack", "", 40),
            with("Visual Studio Code", r"C:\Code\Code.exe", 3),
            with("WordCraft", r"C:\ArtCraft\wordcraft.exe", 0),
        ]);
        // Chưa gõ thì ứng dụng cài thêm không hiện; gõ là tìm ra.
        assert!(st.hits.is_empty());
        assert_eq!(search(&mut st, "ch"), ["Google Chrome", "Character Map"]);
        assert_eq!(search(&mut st, "cmd"), ["Command Prompt"]);
        assert_eq!(search(&mut st, "regedit"), ["Registry Editor"]);
        assert_eq!(search(&mut st, "vsc"), ["Visual Studio Code"]);
        assert_eq!(search(&mut st, "vs code"), ["Visual Studio Code"]);
        assert_eq!(search(&mut st, "craft"), ["WordCraft"]);
        assert!(search(&mut st, "update").is_empty());
        assert_eq!(search(&mut st, "l"), [""; 0]);
        assert_eq!(search(&mut st, "is"), [""; 0]);
        assert_eq!(search(&mut st, "cor"), ["Discord"]);
    }

    #[test]
    fn detail_actions_follow_keys_and_app_kind() {
        let mut st = StartState::default();
        let chrome = StartApp { target: Some(r"C:\chrome.exe".into()), ..app("Chrome") };
        st.set_apps(vec![chrome, app("Chess")]);
        search(&mut st, "ch");
        assert_eq!(st.enter_action(), Some(StartAction::Launch(0)));
        st.move_side(true);
        st.move_row(true, 6);
        assert_eq!(st.enter_action(), Some(StartAction::RunAsAdmin(0)));
        st.move_row(true, 6);
        st.move_row(true, 6);
        assert_eq!(st.enter_action(), Some(StartAction::OpenLocation(0)));
        st.move_side(false);
        st.move_row(true, 6);
        assert_eq!(st.detail_actions(), [StartAction::Launch(1)]);

        // Danh sách quét lại giữa chừng không làm nhảy lựa chọn.
        let fresh = vec![app("Checkers"), app("Chess"), app("Chrome")];
        assert!(st.set_apps(fresh.clone()));
        assert_eq!(st.enter_action(), Some(StartAction::Launch(1)));
        assert!(!st.set_apps(fresh));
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
        assert_eq!(st.hits, [1, 5]);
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
        assert_eq!(st.hits, vec![2, 0, 3]);
        st.selected = 1;
        st.reset_open(false);
        assert_eq!(st.selected, 0);
    }

    #[test]
    fn vietnamese_search_and_escape_steps() {
        let mut st = StartState::default();
        st.set_apps(vec![app("Cài đặt"), app("Google Chrome"), app("Zalo")]);
        for ch in "cai dat".chars() {
            st.push_char(ch);
        }
        assert_eq!(st.hits, vec![0, 3]);
        assert!(!st.clear_or_close());
        assert!(st.query.is_empty());
        assert_eq!(st.hits.len(), 3);
        assert!(st.clear_or_close());
        st.panel = Some(FootPanel::Power);
        assert!(!st.clear_or_close());
        assert!(st.panel.is_none());
    }

    #[test]
    fn search_button_starts_with_frequent_apps() {
        let app = |name: &str, usage, pinned| StartApp { name: name.into(), usage, pinned, listed: true, ..Default::default() };
        let mut st = StartState::default();
        let names = |st: &StartState| st.hits.iter().map(|&i| st.apps[i].name.clone()).collect::<Vec<_>>();
        st.set_apps(vec![app("Lịch", 0, true), app("Chrome", 5, false), app("Zalo", 9, false)]);
        st.reset_open(true);
        assert_eq!(names(&st), ["Zalo", "Chrome"]);
        assert_eq!(st.enter_action(), None);

        "lich".chars().for_each(|c| st.push_char(c));
        assert_eq!(st.enter_action(), Some(StartAction::Launch(0)));
        "xyz".chars().for_each(|c| st.push_char(c));
        assert_eq!(st.item(st.hits[0]).unwrap().kind, Kind::Web);

        st.reset_open(false);
        assert_eq!(st.sections[0].title, "Đã ghim");
        // Máy chưa có số liệu dùng thì hiện ứng dụng đã ghim.
        st.set_apps(vec![app("Lịch", 0, true), app("Chrome", 0, false)]);
        st.reset_open(true);
        assert_eq!(names(&st), ["Lịch"]);
    }
}
