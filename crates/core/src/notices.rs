//! Thông báo của Windows trong bảng của thanh: dữ liệu, thời gian đã qua và bố cục danh sách.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::clock::LocalTime;
use crate::data::Pic;

#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub id: u32,
    pub app: String,
    /// AppUserModelID, để mở lại ứng dụng đã gửi; rỗng nếu Windows không cho biết.
    pub app_id: String,
    pub icon: Option<Pic>,
    pub title: String,
    pub body: String,
    /// Lúc gửi, tính bằng giây Unix.
    pub at: i64,
}

/// Danh sách đọc được; `None` là Windows không cho đọc.
pub type NoticeList = Option<Vec<Notice>>;

impl Notice {
    /// Khoá gom thông báo của cùng một ứng dụng.
    pub fn source(&self) -> &str {
        if self.app_id.is_empty() { &self.app } else { &self.app_id }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum NoticeCommand {
    /// Mở ứng dụng đã gửi rồi bỏ thông báo.
    Open { id: u32, app_id: String },
    Remove(Vec<u32>),
    Clear,
}

/// Thông báo đã bảo Windows xoá. Windows nhận lệnh rồi mới xoá sau một lúc, trong lúc đó vẫn trả chúng về
/// trong danh sách, nên phải tự giấu đi cho tới khi chúng biến mất thật.
#[derive(Debug, Default)]
pub struct Removing(Vec<Removal>);

#[derive(Debug)]
struct Removal {
    /// Kèm lúc gửi, phòng khi Windows dùng lại mã cho thông báo khác.
    key: (u32, i64),
    tries: u8,
}

/// Số lần nhắc lại một lệnh xoá mà Windows chưa làm.
const REMOVE_TRIES: u8 = 3;

impl Removing {
    /// Ghi nhận `command` trên danh sách `seen` Windows trả về gần nhất.
    pub fn add(&mut self, command: &NoticeCommand, seen: &[Notice]) {
        let gone = |n: &&Notice| match command {
            NoticeCommand::Clear => true,
            NoticeCommand::Open { id, .. } => n.id == *id,
            NoticeCommand::Remove(ids) => ids.contains(&n.id),
        };
        for key in seen.iter().filter(gone).map(|n| (n.id, n.at)) {
            if !self.holds(key) {
                self.0.push(Removal { key, tries: 0 });
            }
        }
    }

    fn holds(&self, key: (u32, i64)) -> bool {
        self.0.iter().any(|r| r.key == key)
    }

    /// Phần của `seen` chưa bị xoá; quên những thông báo đã biến mất thật.
    pub fn filter(&mut self, seen: &[Notice]) -> Vec<Notice> {
        self.0.retain(|r| seen.iter().any(|n| (n.id, n.at) == r.key));
        seen.iter().filter(|n| !self.holds((n.id, n.at))).cloned().collect()
    }

    /// Mã của những thông báo Windows vẫn chưa xoá, để nhắc lại; mỗi cái chỉ nhắc vài lần.
    pub fn overdue(&mut self) -> Vec<u32> {
        let late = self.0.iter_mut().filter(|r| r.tries < REMOVE_TRIES);
        late.map(|r| {
            r.tries += 1;
            r.key.0
        })
        .collect()
    }
}

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Số thông báo đến sau lần xem gần nhất.
pub fn unread(list: &[Notice], seen: i64) -> usize {
    list.iter().filter(|n| n.at > seen).count()
}

/// Thời gian đã qua, viết ngắn như trung tâm thông báo của Windows.
pub fn age(now: i64, at: i64) -> String {
    let minutes = (now - at).max(0) / 60;
    match minutes {
        0 => "Vừa xong".into(),
        1..60 => format!("{minutes} phút"),
        60..1440 => format!("{} giờ", minutes / 60),
        _ => format!("{} ngày", minutes / 1440),
    }
}

pub const APP_H: f32 = 28.0;
pub const TITLE: f32 = 18.0;
pub const LINE: f32 = 16.0;
pub const INSET: f32 = 9.0;
/// Nội dung dài hơn thì cắt bằng dấu ba chấm.
pub const MAX_LINES: u32 = 3;
const MORE_H: f32 = 26.0;
const GAP: f32 = 4.0;
/// Mỗi ứng dụng hiện sẵn từng này thông báo, phần còn lại nằm sau dòng "Xem thêm".
const SHOWN: usize = 3;

/// Một dòng của danh sách; số là vị trí trong danh sách thông báo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Tên ứng dụng, lấy từ thông báo mới nhất của nó.
    App(usize),
    Card(usize),
    More { first: usize, count: usize },
}

impl Row {
    pub fn index(self) -> usize {
        match self {
            Self::App(i) | Self::Card(i) | Self::More { first: i, .. } => i,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub row: Row,
    pub y: f32,
    pub h: f32,
}

/// Xếp danh sách (mới nhất trước) thành các dòng gom theo ứng dụng, kèm tổng chiều cao. `lines` là số
/// dòng nội dung của từng thông báo, `expanded` là các ứng dụng hiện hết.
pub fn arrange(list: &[Notice], lines: &[u32], expanded: &[String]) -> (Vec<Span>, f32) {
    let mut rows = Vec::new();
    for (first, lead) in list.iter().enumerate() {
        if list[..first].iter().any(|n| n.source() == lead.source()) {
            continue;
        }
        let all: Vec<usize> = (first..list.len()).filter(|&i| list[i].source() == lead.source()).collect();
        // Chỉ giấu một thông báo thì dòng "Xem thêm" chiếm chỗ gần bằng nó.
        let full = expanded.iter().any(|e| e == lead.source()) || all.len() <= SHOWN + 1;
        let shown = if full { all.len() } else { SHOWN };
        rows.push(Row::App(first));
        rows.extend(all[..shown].iter().map(|&i| Row::Card(i)));
        if shown < all.len() {
            rows.push(Row::More { first, count: all.len() - shown });
        }
    }
    let mut y = 0.0;
    let spans = rows
        .into_iter()
        .map(|row| {
            let (h, gap) = match row {
                Row::App(_) => (APP_H, 0.0),
                Row::Card(i) => (INSET * 2.0 + TITLE + lines.get(i).copied().unwrap_or(0) as f32 * LINE, GAP),
                Row::More { .. } => (MORE_H, GAP),
            };
            let span = Span { row, y, h };
            y += h + gap;
            span
        })
        .collect();
    (spans, y)
}

/// Tháng đang xem trên lịch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Month {
    pub year: u16,
    pub month: u8,
}

impl Month {
    pub fn of(now: LocalTime) -> Self {
        Self { year: now.year, month: now.month }
    }

    #[must_use]
    pub fn step(self, by: i32) -> Self {
        let n = (i32::from(self.year) * 12 + i32::from(self.month) - 1 + by).clamp(1970 * 12, 2999 * 12 + 11);
        Self { year: (n / 12) as u16, month: (n % 12 + 1) as u8 }
    }

    /// Thứ của ngày 1, quy ước `0 = Thứ 2 ..= 6 = Chủ nhật` (công thức Sakamoto).
    fn first_weekday(self) -> usize {
        const SHIFT: [usize; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let y = usize::from(self.year) - usize::from(self.month < 3);
        let sunday_based = (y + y / 4 - y / 100 + y / 400 + SHIFT[usize::from(self.month) - 1] + 1) % 7;
        (sunday_based + 6) % 7
    }

    /// 42 ô của 6 tuần: ngày, và có thuộc tháng này không.
    pub fn cells(self) -> impl Iterator<Item = (u8, bool)> {
        let first = self.first_weekday();
        let days = usize::from(LocalTime::days_in_month(self.year, self.month));
        let last = self.step(-1);
        let before = usize::from(LocalTime::days_in_month(last.year, last.month));
        (0..42).map(move |i| match i {
            i if i < first => ((before + 1 + i - first) as u8, false),
            i if i < first + days => ((i - first + 1) as u8, true),
            i => ((i - first - days + 1) as u8, false),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_read_naturally() {
        let texts = [0, 59, 60, 3_599, 3_600, 86_399, 86_400, -50].map(|s| age(1_000_000, 1_000_000 - s));
        assert_eq!(texts, ["Vừa xong", "Vừa xong", "1 phút", "59 phút", "1 giờ", "23 giờ", "1 ngày", "Vừa xong"]);
    }

    fn from(app: &str, at: i64) -> Notice {
        Notice {
            id: at as u32,
            app: app.into(),
            app_id: String::new(),
            icon: None,
            title: String::new(),
            body: String::new(),
            at,
        }
    }

    #[test]
    fn groups_by_app_and_hides_the_rest() {
        let list: Vec<_> = [("A", 9), ("B", 8), ("A", 7), ("A", 6), ("A", 5), ("A", 4)].map(|(a, t)| from(a, t)).into();
        let (spans, total) = arrange(&list, &[0, 2, 0, 0, 0, 0], &[]);
        let rows: Vec<_> = spans.iter().map(|s| s.row).collect();
        let (app, card) = (Row::App, Row::Card);
        let more = Row::More { first: 0, count: 2 };
        assert_eq!(rows, [app(0), card(0), card(2), card(3), more, app(1), card(1)]);
        assert_eq!(spans[6].h - spans[1].h, LINE * 2.0);
        assert!(spans.windows(2).all(|w| w[0].y + w[0].h <= w[1].y));
        assert_eq!(total, spans[6].y + spans[6].h + GAP);
        // Mở rộng thì hiện hết; chỉ dư một thì không giấu.
        assert_eq!(arrange(&list, &[0; 6], &["A".into()]).0.len(), 8);
        assert_eq!(arrange(&list[..5], &[0; 5], &[]).0.len(), 7);
        assert_eq!(arrange(&[], &[], &[]), (vec![], 0.0));
        assert_eq!(unread(&list, 6), 3);
    }

    #[test]
    fn calendar_walks_months() {
        let dec = Month { year: 2026, month: 12 };
        assert_eq!(dec.step(1), Month { year: 2027, month: 1 });
        assert_eq!(dec.step(-12), Month { year: 2025, month: 12 });
        // 01/12/2026 là Thứ Ba nên ô đầu là 30/11.
        let cells: Vec<_> = dec.cells().collect();
        assert_eq!(cells[..2], [(30, false), (1, true)]);
        assert_eq!(cells[31..33], [(31, true), (1, false)]);
        // 01/02/2027 là Thứ Hai, 01/02/2026 là Chủ nhật.
        assert_eq!(dec.step(2).cells().next(), Some((1, true)));
        assert_eq!(dec.step(-10).cells().nth(6), Some((1, true)));
    }

    #[test]
    fn removed_notices_stay_hidden_until_windows_drops_them() {
        let make = |id, at| Notice {
            id,
            app: "A".into(),
            app_id: String::new(),
            icon: None,
            title: String::new(),
            body: String::new(),
            at,
        };
        let ids = |list: Vec<Notice>| list.iter().map(|n| n.id).collect::<Vec<_>>();
        let seen = [make(1, 10), make(2, 20), make(3, 30)];
        let mut removing = Removing::default();
        removing.add(&NoticeCommand::Remove(vec![1]), &seen);
        removing.add(&NoticeCommand::Open { id: 2, app_id: String::new() }, &seen);
        // Windows chưa kịp xoá: danh sách đọc được vẫn đủ ba cái.
        assert_eq!(ids(removing.filter(&seen)), [3]);
        for _ in 0..REMOVE_TRIES {
            assert_eq!(removing.overdue(), [1, 2]);
        }
        assert!(removing.overdue().is_empty());
        assert_eq!(ids(removing.filter(&seen)), [3]);
        // Xoá xong rồi thì mã cũ dùng cho thông báo mới vẫn hiện.
        assert_eq!(ids(removing.filter(&seen[2..])), [3]);
        assert_eq!(ids(removing.filter(&[make(1, 40), make(3, 30)])), [1, 3]);
        // Thông báo tới sau khi bấm "Xoá tất cả" không bị giấu.
        removing.add(&NoticeCommand::Clear, &seen[2..]);
        assert_eq!(ids(removing.filter(&[make(3, 30), make(4, 50)])), [4]);
    }
}
