//! Dữ liệu các trang con của bảng điều khiển nhanh: mỗi trang là một danh sách dòng dùng chung cách vẽ.

use crate::data::Pic;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickPage {
    Wifi,
    Bluetooth,
    Access,
    Power,
    Sound,
}

impl QuickPage {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Wifi => "Wi-Fi",
            Self::Bluetooth => "Bluetooth",
            Self::Access => "Trợ năng",
            Self::Power => "Nguồn và pin",
            Self::Sound => "Đầu ra âm thanh",
        }
    }

    /// Dòng chữ ở chân trang và trang `ms-settings:` nó mở, như bảng nhanh của Windows.
    pub const fn more(self) -> (&'static str, &'static str) {
        match self {
            Self::Wifi => ("Cài đặt Wi-Fi khác", "ms-settings:network-wifi"),
            Self::Bluetooth => ("Cài đặt Bluetooth khác", "ms-settings:bluetooth"),
            Self::Access => ("Cài đặt trợ năng khác", "ms-settings:easeofaccess"),
            Self::Power => ("Cài đặt nguồn khác", "ms-settings:powersleep"),
            Self::Sound => ("Cài đặt âm thanh khác", "ms-settings:sound"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowIcon {
    /// Ký tự trong bộ icon hệ thống.
    Glyph(&'static str),
    Pic(Pic),
}

/// Cần gì để nối tới một mạng hay thiết bị.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkNeed {
    /// Bấm là nối được ngay.
    Nothing,
    Password,
    /// Chỉ Windows mới làm được: mở trang cài đặt này.
    Settings(&'static str),
    /// Thiết bị tự nối, không có nút bấm.
    Automatic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Heading,
    Info,
    /// Chọn một trong nhiều.
    Choice { on: bool },
    Switch { on: bool },
    Level { percent: u8, muted: bool },
    /// Mạng hoặc thiết bị, bấm để mở rộng ra nút kết nối.
    Link { on: bool, need: LinkNeed },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageRow {
    pub id: String,
    pub icon: Option<RowIcon>,
    pub title: String,
    pub detail: String,
    pub kind: RowKind,
}

impl PageRow {
    pub fn new(id: impl Into<String>, icon: &'static str, title: impl Into<String>, kind: RowKind) -> Self {
        Self { id: id.into(), icon: Some(RowIcon::Glyph(icon)), title: title.into(), detail: String::new(), kind }
    }

    pub fn heading(title: &str) -> Self {
        Self { id: String::new(), icon: None, title: title.into(), detail: String::new(), kind: RowKind::Heading }
    }

    #[must_use]
    pub fn detail(mut self, text: impl Into<String>) -> Self {
        self.detail = text.into();
        self
    }

    /// Dòng có mở rộng ra nút bấm hay không.
    pub fn expands(&self) -> bool {
        matches!(self.kind, RowKind::Link { need, .. } if need != LinkNeed::Automatic)
    }
}

/// Việc người dùng yêu cầu trên một trang.
#[derive(Clone, PartialEq)]
pub enum PageCommand {
    /// Chỉ đọc lại dữ liệu.
    Load,
    Pick(String),
    Switch(String, bool),
    Level(String, u8),
    Link { id: String, on: bool, password: Option<String> },
}

impl std::fmt::Debug for PageCommand {
    /// Mật khẩu không bao giờ được in ra.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Load => write!(f, "Load"),
            Self::Pick(id) => write!(f, "Pick({id})"),
            Self::Switch(id, on) => write!(f, "Switch({id}, {on})"),
            Self::Level(id, percent) => write!(f, "Level({id}, {percent})"),
            Self::Link { id, on, .. } => write!(f, "Link({id}, {on})"),
        }
    }
}

/// Kết quả của một lần đọc.
#[derive(Clone, Debug, PartialEq)]
pub struct PageData {
    pub page: QuickPage,
    pub rows: Vec<PageRow>,
    /// Lý do việc vừa yêu cầu không thành, gắn với dòng `id`.
    pub failed: Option<(String, String)>,
    /// Đây là trả lời cho một việc (không phải lần đọc định kỳ).
    pub answered: bool,
}

/// Bỏ các việc thừa trong hàng đợi: kéo thanh trượt chỉ cần giá trị cuối, đọc lại chỉ cần một lần.
pub fn squash(queue: Vec<(QuickPage, PageCommand)>) -> Vec<(QuickPage, PageCommand)> {
    let mut out: Vec<(QuickPage, PageCommand)> = Vec::new();
    for (page, cmd) in queue {
        match &cmd {
            PageCommand::Level(id, _) => {
                out.retain(|(_, c)| !matches!(c, PageCommand::Level(old, _) if old == id));
            }
            PageCommand::Load => out.retain(|(_, c)| *c != PageCommand::Load),
            _ => {}
        }
        out.push((page, cmd));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_keeps_last_level_and_one_load() {
        let level = |id: &str, v| (QuickPage::Sound, PageCommand::Level(id.into(), v));
        let load = |page| (page, PageCommand::Load);
        let pick = (QuickPage::Sound, PageCommand::Pick("loa".into()));
        let out = squash(vec![
            load(QuickPage::Wifi),
            level("a", 1),
            level("b", 5),
            pick.clone(),
            level("a", 9),
            load(QuickPage::Sound),
        ]);
        assert_eq!(out, [level("b", 5), pick, level("a", 9), load(QuickPage::Sound)]);
    }

    #[test]
    fn password_is_never_printed() {
        let cmd = PageCommand::Link { id: "Nha".into(), on: true, password: Some("bi-mat-123".into()) };
        assert!(!format!("{cmd:?}").contains("bi-mat"));
    }
}
