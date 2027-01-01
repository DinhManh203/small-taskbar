//! Trang con của bảng điều khiển nhanh: tiêu đề có nút quay lại, danh sách cuộn được và dòng mở Cài đặt
//! ở chân. Dữ liệu do `taskbar-platform` đọc; ở đây chỉ vẽ và nhận thao tác.

use std::cell::{Cell, RefCell};

use taskbar_core::data::{RadioKind, RadioStatus};
use taskbar_core::pages::{LinkNeed, PageCommand, PageData, PageRow, QuickPage, RowIcon, RowKind};
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ELLIPSE, ID2D1Brush, ID2D1RenderTarget,
};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use super::{
    Brushes, CC_W, CcHit, CcInner, ControlAction, ControlStyle, FOOTER_H, INNER_W, PAD, in_rect, knob_dot, radio_status, rrect,
};
use crate::motion::{self, placed};
use crate::painter::draw_pic;
use crate::glyph;

/// Đọc lại trang đang mở theo chu kỳ, để mạng và thiết bị mới tự hiện ra.
pub(super) const TIMER_PAGE: usize = 2;
const REFRESH_MS: u32 = 2500;

const HEAD_H: f32 = 46.0;
const ROW_H: f32 = 46.0;
const HEADING_H: f32 = 30.0;
const BUTTON_H: f32 = 42.0;
const FIELD_H: f32 = 38.0;
/// Lề của các dòng, rộng hơn nội dung một chút để nền sáng không dính chữ.
const EDGE: f32 = PAD - 10.0;
const ROW_W: f32 = CC_W - EDGE * 2.0;
const TEXT_X: f32 = PAD + 32.0;
const SWITCH_W: f32 = 36.0;
const SWITCH_H: f32 = 18.0;
const ICON: f32 = 20.0;
/// Mật khẩu WPA dài từ 8 ký tự.
const MIN_PASSWORD: usize = 8;
const CF_UNICODETEXT: u32 = 13;

#[derive(Default)]
pub(super) struct PageView {
    page: Cell<Option<QuickPage>>,
    rows: RefCell<Vec<PageRow>>,
    loaded: Cell<bool>,
    /// Dòng đang mở rộng ra nút kết nối.
    open: RefCell<Option<String>>,
    /// Dòng đang chờ Windows, và việc đang làm (`true` là kết nối).
    busy: RefCell<Option<(String, bool)>>,
    failed: RefCell<Option<(String, String)>>,
    password: RefCell<String>,
    reveal: Cell<bool>,
    /// Vị trí cuộn đang thấy và đích của nó.
    scroll: Cell<f32>,
    goal: Cell<f32>,
    dragging: Cell<Option<usize>>,
}

impl PageView {
    pub(super) fn current(&self) -> Option<QuickPage> {
        self.page.get()
    }

    fn reset(&self, page: Option<QuickPage>) {
        self.page.set(page);
        self.rows.borrow_mut().clear();
        self.loaded.set(false);
        self.busy.take();
        self.failed.take();
        self.dragging.set(None);
        self.scroll.set(0.0);
        self.goal.set(0.0);
        self.collapse();
    }

    fn collapse(&self) {
        self.open.take();
        self.password.borrow_mut().clear();
        self.reveal.set(false);
    }

    fn is_open(&self, row: &PageRow) -> bool {
        !row.id.is_empty() && self.open.borrow().as_ref() == Some(&row.id)
    }

    fn row_height(&self, row: &PageRow) -> f32 {
        match row.kind {
            RowKind::Heading => HEADING_H,
            RowKind::Link { need, .. } if self.is_open(row) => {
                ROW_H + BUTTON_H + if need == LinkNeed::Password { FIELD_H } else { 0.0 }
            }
            _ => ROW_H,
        }
    }

    /// Toạ độ `y` trong nội dung cuộn và chiều cao của từng dòng.
    fn spans(&self) -> Vec<(f32, f32)> {
        let mut y = 0.0;
        let rows = self.rows.borrow();
        let span = |row| {
            let h = self.row_height(row);
            y += h;
            (y - h, h)
        };
        rows.iter().map(span).collect()
    }

    fn content_height(&self) -> f32 {
        self.spans().last().map_or(0.0, |(y, h)| y + h)
    }

    /// Dòng đang mở rộng cùng vị trí của nó.
    fn open_row(&self) -> Option<(PageRow, f32)> {
        let rows = self.rows.borrow();
        let at = rows.iter().position(|r| self.is_open(r))?;
        Some((rows[at].clone(), self.spans()[at].0))
    }

    /// Đang có ô mật khẩu nhận phím.
    fn typing(&self) -> bool {
        self.busy.borrow().is_none()
            && self.open_row().is_some_and(|(r, _)| matches!(r.kind, RowKind::Link { need: LinkNeed::Password, .. }))
    }
}

const fn list_height(page: QuickPage) -> f32 {
    match page {
        QuickPage::Wifi | QuickPage::Sound => 300.0,
        QuickPage::Bluetooth | QuickPage::Power => 232.0,
        QuickPage::Access => 200.0,
    }
}

pub(super) const fn height(page: QuickPage) -> f32 {
    HEAD_H + list_height(page) + FOOTER_H
}

const fn radio_of(page: QuickPage) -> Option<RadioKind> {
    match page {
        QuickPage::Wifi => Some(RadioKind::Wifi),
        QuickPage::Bluetooth => Some(RadioKind::Bluetooth),
        _ => None,
    }
}

const fn rect(left: f32, top: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right: left + w, bottom: top + h }
}

const fn back_rect() -> D2D_RECT_F {
    rect(EDGE, 8.0, 30.0, 30.0)
}

const fn head_switch() -> D2D_RECT_F {
    rect(CC_W - PAD - SWITCH_W, (HEAD_H - SWITCH_H) * 0.5, SWITCH_W, SWITCH_H)
}

/// Nút kết nối ở góc phải dưới của dòng đang mở; `y` là mép trên của dòng.
fn button_rect(need: LinkNeed, y: f32) -> D2D_RECT_F {
    let field = if need == LinkNeed::Password { FIELD_H } else { 0.0 };
    rect(CC_W - PAD - 108.0, y + ROW_H + field + 2.0, 108.0, 30.0)
}

fn field_rect(y: f32) -> D2D_RECT_F {
    rect(TEXT_X, y + ROW_H, CC_W - PAD - TEXT_X, 32.0)
}

fn eye_rect(y: f32) -> D2D_RECT_F {
    let field = field_rect(y);
    rect(field.right - 30.0, field.top + 2.0, 28.0, 28.0)
}

/// Rãnh trượt âm lượng của một ứng dụng: mép trái và bề rộng.
const fn level_track() -> (f32, f32) {
    (TEXT_X, CC_W - PAD - 42.0 - TEXT_X)
}

fn clipboard_text() -> Option<String> {
    // SAFETY: Đọc bộ nhớ tạm trong lúc giữ khoá; chuỗi kết thúc bằng 0 theo quy ước `CF_UNICODETEXT`.
    unsafe {
        OpenClipboard(None).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT).ok().and_then(|data| {
            let memory = HGLOBAL(data.0);
            let raw = GlobalLock(memory).cast::<u16>();
            let text = (!raw.is_null()).then(|| windows::core::PCWSTR(raw).to_string().ok()).flatten();
            let _ = GlobalUnlock(memory);
            text
        });
        let _ = CloseClipboard();
        text
    }
}

impl CcInner {
    /// Mở một trang con, hoặc quay về bảng chính (`None`).
    pub(super) fn show_page(&self, page: Option<QuickPage>) {
        let Some(style) = self.style.get() else {
            return;
        };
        self.page.reset(page);
        self.hovered.set(CcHit::None);
        self.glow.clear();
        self.fresh.set(true);
        // SAFETY: Bộ hẹn thuộc chính cửa sổ này.
        unsafe {
            match page {
                Some(_) => SetTimer(Some(self.hwnd), TIMER_PAGE, REFRESH_MS, None) as i32,
                None => KillTimer(Some(self.hwnd), TIMER_PAGE).is_ok() as i32,
            };
        }
        self.fit(&style);
        self.paint();
        let slide = if page.is_some() { 28.0 } else { -28.0 };
        motion::enter(&self.compositor, &self.content_visual, (slide * style.scale, 0.0), style.smooth_motion);
        self.reload_page();
    }

    /// Bảng đóng: quên trang và mật khẩu đang gõ.
    pub(super) fn forget_page(&self) {
        self.page.reset(None);
        // SAFETY: Như trên.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_PAGE);
        }
    }

    pub(super) fn reload_page(&self) {
        if let Some(page) = self.page.current() {
            (self.on_action)(ControlAction::Page(page, PageCommand::Load));
        }
    }

    pub(super) fn set_page_data(&self, data: PageData) {
        let v = &self.page;
        if v.current() != Some(data.page) || !self.visible.get() || v.dragging.get().is_some() {
            return;
        }
        let mut rows = data.rows;
        if data.answered {
            v.busy.take();
            if data.failed.is_none() {
                v.collapse();
            }
            v.failed.replace(data.failed);
        } else if data.page == QuickPage::Wifi {
            // Sóng mạnh yếu thay đổi liên tục: giữ thứ tự đang thấy để dòng không nhảy dưới con trỏ.
            let old = v.rows.borrow();
            // Mạng yếu hay biến mất ở một lần dò: giữ lại dòng đang mở để không mất chỗ gõ mật khẩu.
            if let Some(open) = old.iter().find(|o| v.is_open(o)).filter(|o| rows.iter().all(|r| r.id != o.id)) {
                rows.push(open.clone());
            }
            rows.sort_by_key(|r| old.iter().position(|o| o.id == r.id).unwrap_or(usize::MAX));
        }
        v.rows.replace(rows);
        if !v.loaded.replace(true) {
            // Lần đọc đầu: công tắc hiện đúng trạng thái ngay, không gạt từ tắt sang bật.
            self.fresh.set(true);
        }
        self.scroll_page(0.0);
        self.paint();
    }

    /// Cuộn thêm `by` (DIP) và giữ trong khoảng hợp lệ.
    pub(super) fn scroll_page(&self, by: f32) {
        if let Some(page) = self.page.current() {
            let max = (self.page.content_height() - list_height(page)).max(0.0);
            self.page.goal.set((self.page.goal.get() + by).clamp(0.0, max));
        }
    }

    /// Kéo dòng vừa mở rộng vào trọn khung nhìn.
    fn reveal_open_row(&self) {
        if let (Some(page), Some((row, y))) = (self.page.current(), self.page.open_row()) {
            let bottom = y + self.page.row_height(&row);
            let goal = self.page.goal.get().clamp((bottom - list_height(page)).min(y), y);
            self.page.goal.set(goal);
            self.scroll_page(0.0);
        }
    }

    /// Tiến chuyển động cuộn; `true` nếu còn dở dang.
    pub(super) fn step_page(&self, dt: f32) -> bool {
        let v = &self.page;
        let left = v.goal.get() - v.scroll.get();
        let near = left.abs() < 0.3;
        v.scroll.set(v.scroll.get() + if near { left } else { left * motion::progress(dt, motion::TAU_SCROLL) });
        !near
    }

    /// Các công tắc đang bật trên trang.
    pub(super) fn page_switches(&self, page: QuickPage, style: &ControlStyle) -> Vec<CcHit> {
        let head = (self.page_radio(page, style) == Some(RadioStatus::On)).then_some(CcHit::PageRadio);
        let rows = self.page.rows.borrow();
        let on = rows.iter().enumerate().filter(|(_, r)| r.kind == RowKind::Switch { on: true });
        head.into_iter().chain(on.map(|(i, _)| CcHit::Row(i))).collect()
    }

    fn page_radio(&self, page: QuickPage, style: &ControlStyle) -> Option<RadioStatus> {
        radio_of(page).map(|kind| radio_status(style.quick, kind))
    }

    /// Câu hiện thay cho danh sách khi chưa có gì để xem.
    fn page_message(&self, page: QuickPage, style: &ControlStyle) -> Option<&'static str> {
        match (page, self.page_radio(page, style)) {
            (QuickPage::Wifi, Some(RadioStatus::Off)) => Some("Wi-Fi đang tắt"),
            (_, Some(RadioStatus::Off)) => Some("Bluetooth đang tắt"),
            (_, Some(RadioStatus::Missing)) => Some("Máy không có bộ thu phát này"),
            (QuickPage::Wifi, _) if self.page.rows.borrow().is_empty() => Some("Đang tìm mạng..."),
            _ if !self.page.loaded.get() => Some("Đang tải..."),
            _ => None,
        }
    }

    pub(super) fn hit_page(&self, page: QuickPage, style: &ControlStyle, x: f32, y: f32) -> CcHit {
        let v = &self.page;
        if y < HEAD_H {
            let radio = matches!(self.page_radio(page, style), Some(RadioStatus::On | RadioStatus::Off));
            return if in_rect(back_rect(), x, y) {
                CcHit::Back
            } else if radio && x >= CC_W - PAD - SWITCH_W - 8.0 {
                CcHit::PageRadio
            } else {
                CcHit::None
            };
        }
        if y >= HEAD_H + list_height(page) {
            return if x < CC_W - EDGE { CcHit::MoreSettings } else { CcHit::None };
        }
        if self.page_message(page, style).is_some() || !(EDGE..EDGE + ROW_W).contains(&x) {
            return CcHit::None;
        }
        let list_y = y - HEAD_H + v.scroll.get();
        let Some(i) = v.spans().iter().position(|&(top, h)| (top..top + h).contains(&list_y)) else {
            return CcHit::None;
        };
        let (top, rows) = (v.spans()[i].0, v.rows.borrow());
        let row = &rows[i];
        match row.kind {
            RowKind::Heading | RowKind::Info => CcHit::None,
            RowKind::Level { .. } => {
                let (left, width) = level_track();
                let on_track = (left - 8.0..=left + width + 8.0).contains(&x) && list_y >= top + 20.0;
                if on_track { CcHit::Level(i) } else { CcHit::None }
            }
            RowKind::Link { need, .. } if v.is_open(row) && list_y >= top + ROW_H => {
                if in_rect(button_rect(need, top), x, list_y) {
                    CcHit::RowButton(i)
                } else if need == LinkNeed::Password && in_rect(eye_rect(top), x, list_y) {
                    CcHit::Eye
                } else {
                    CcHit::None
                }
            }
            RowKind::Link { .. } if !row.expands() => CcHit::None,
            _ => CcHit::Row(i),
        }
    }

    pub(super) fn click_page(&self, page: QuickPage, hit: CcHit) {
        let v = &self.page;
        let row = |i: usize| v.rows.borrow().get(i).cloned();
        match hit {
            CcHit::Back => self.show_page(None),
            CcHit::PageRadio => {
                if let (Some(kind), Some(style)) = (radio_of(page), self.style.get()) {
                    let on = radio_status(style.quick, kind) == RadioStatus::On;
                    v.collapse();
                    (self.on_action)(ControlAction::SetRadio(kind, !on));
                }
            }
            CcHit::MoreSettings => {
                self.hide(false);
                (self.on_action)(ControlAction::OpenSettings(page.more().1));
            }
            CcHit::Eye => {
                v.reveal.set(!v.reveal.get());
                self.paint();
            }
            CcHit::RowButton(_) => self.submit_link(),
            CcHit::Row(i) => match row(i) {
                Some(r) if r.expands() => {
                    let was_open = v.is_open(&r);
                    if v.busy.borrow().is_none() {
                        v.collapse();
                        v.failed.take();
                        if !was_open {
                            v.open.replace(Some(r.id));
                            self.reveal_open_row();
                        }
                        self.scroll_page(0.0);
                        self.paint();
                    }
                }
                Some(PageRow { id, kind: RowKind::Choice { on: false }, .. }) => {
                    self.mark(i, RowKind::Choice { on: true });
                    (self.on_action)(ControlAction::Page(page, PageCommand::Pick(id)));
                }
                Some(PageRow { id, kind: RowKind::Switch { on }, .. }) => {
                    self.mark(i, RowKind::Switch { on: !on });
                    (self.on_action)(ControlAction::Page(page, PageCommand::Switch(id, !on)));
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Đổi ngay trên màn hình; kết quả thật từ Windows sẽ ghi đè khi đọc xong.
    fn mark(&self, i: usize, kind: RowKind) {
        self.page.failed.take();
        {
            let mut rows = self.page.rows.borrow_mut();
            if matches!(kind, RowKind::Choice { .. }) {
                for r in rows.iter_mut() {
                    if let RowKind::Choice { on } = &mut r.kind {
                        *on = false;
                    }
                }
            }
            rows[i].kind = kind;
        }
        self.paint();
    }

    fn can_submit(&self, need: LinkNeed) -> bool {
        self.page.busy.borrow().is_none()
            && (need != LinkNeed::Password || self.page.password.borrow().chars().count() >= MIN_PASSWORD)
    }

    /// Bấm nút của dòng đang mở rộng.
    fn submit_link(&self) {
        let (Some(page), Some((row, _))) = (self.page.current(), self.page.open_row()) else {
            return;
        };
        let RowKind::Link { on, need } = row.kind else {
            return;
        };
        if let LinkNeed::Settings(uri) = need {
            self.hide(false);
            (self.on_action)(ControlAction::OpenSettings(uri));
            return;
        }
        if !self.can_submit(need) {
            return;
        }
        let password = (need == LinkNeed::Password).then(|| self.page.password.borrow().clone());
        self.page.failed.take();
        self.page.busy.replace(Some((row.id.clone(), !on)));
        self.paint();
        (self.on_action)(ControlAction::Page(page, PageCommand::Link { id: row.id, on: !on, password }));
    }

    /// Phím gõ vào ô mật khẩu.
    pub(super) fn type_page(&self, code: u32) {
        if !self.page.typing() {
            return;
        }
        match code {
            0x08 => {
                self.page.password.borrow_mut().pop();
            }
            0x0D => return self.submit_link(),
            // Ctrl+V.
            0x16 => {
                if let Some(text) = clipboard_text() {
                    self.page.password.borrow_mut().push_str(text.trim_end_matches(['\r', '\n']));
                }
            }
            _ => {
                if let Some(c) = char::from_u32(code).filter(|c| !c.is_control()) {
                    self.page.password.borrow_mut().push(c);
                }
            }
        }
        // 63 ký tự là dài nhất của WPA.
        let mut password = self.page.password.borrow_mut();
        if let Some((at, _)) = password.char_indices().nth(63) {
            password.truncate(at);
        }
        drop(password);
        self.paint();
    }

    pub(super) fn drag_level(&self, i: usize, x: f32) {
        let (left, width) = level_track();
        let percent = (((x - left) / width).clamp(0.0, 1.0) * 100.0).round() as u8;
        self.page.dragging.set(Some(i));
        let id = {
            let mut rows = self.page.rows.borrow_mut();
            let Some(row) = rows.get_mut(i) else {
                return;
            };
            let kind = RowKind::Level { percent, muted: false };
            if row.kind == kind {
                return;
            }
            row.kind = kind;
            row.id.clone()
        };
        self.paint();
        (self.on_action)(ControlAction::Page(QuickPage::Sound, PageCommand::Level(id, percent)));
    }

    pub(super) fn dragged_level(&self) -> Option<usize> {
        self.page.dragging.get()
    }

    pub(super) fn end_level_drag(&self) -> bool {
        self.page.dragging.take().is_some()
    }

    /// Công tắc của `hit`; núm trượt và màu đổi dần khi gạt, núm dẹt ra khi đang nhấn.
    fn paint_switch(&self, rt: &ID2D1RenderTarget, b: &Brushes, r: D2D_RECT_F, hit: CcHit, px: f32) {
        let on = self.lit.of(hit);
        let press = self.glow.touch(hit).pressed();
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let pill = rrect(r.left, r.top, w, h, h * 0.5);
        let reach = 5.5 + self.glow.of(hit) * 0.8 + press * 1.6;
        let x = r.left + h * 0.5 + (w - h) * on + press * 1.2 * (1.0 - 2.0 * on);
        let y = r.top + h * 0.5;
        let knob = rrect(x - reach, y - 5.5, reach * 2.0, 11.0, 5.5);
        // SAFETY: Brush và hình hợp lệ trong phiên `BeginDraw`.
        unsafe {
            if on < 1.0 {
                rt.FillRoundedRectangle(&pill, &b.footer);
                rt.DrawRoundedRectangle(&pill, &b.muted, px, None);
            }
            b.accent.SetOpacity(on);
            rt.FillRoundedRectangle(&pill, &b.accent);
            b.accent.SetOpacity(1.0);
            rt.FillRoundedRectangle(&knob, if on > 0.5 { &b.dark } else { &b.muted });
        }
    }

    pub(super) fn paint_page(&self, rt: &ID2D1RenderTarget, page: QuickPage, style: &ControlStyle, b: &Brushes, px: f32) {
        let (t, rad) = (&self.text, style.radius * 0.5);
        let back = back_rect();
        self.paint_glow(rt, b, CcHit::Back, &rrect(back.left, back.top, 30.0, 30.0, rad));
        let at = (back.left, back.top, 30.0, 30.0);
        self.touched(rt, CcHit::Back, at, || t.draw(rt, glyph::BACK, &t.icon_fmt, at, &b.text));
        t.draw(rt, page.title(), &t.heading_fmt, (back.right + 8.0, 0.0, 180.0, HEAD_H), &b.text);
        if let Some(RadioStatus::On | RadioStatus::Off) = self.page_radio(page, style) {
            self.paint_switch(rt, b, head_switch(), CcHit::PageRadio, px);
        }
        self.divider(rt, HEAD_H, b, px);

        let list = list_height(page);
        if let Some(message) = self.page_message(page, style) {
            t.draw(rt, message, &t.tile_fmt, (PAD, HEAD_H, INNER_W, list), &b.muted);
        } else {
            let clip = D2D_RECT_F { left: 0.0, top: HEAD_H + px, right: CC_W, bottom: HEAD_H + list };
            // SAFETY: `PushAxisAlignedClip` luôn đi cặp với `PopAxisAlignedClip` bên dưới.
            unsafe { rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            let offset = HEAD_H - self.page.scroll.get();
            for (i, (row, (top, h))) in self.page.rows.borrow().iter().zip(self.page.spans()).enumerate() {
                let y = offset + top;
                if y + h >= HEAD_H && y <= HEAD_H + list {
                    let scale = self.glow.touch(CcHit::Row(i)).scale(ROW_W);
                    placed(rt, (EDGE + ROW_W * 0.5, y + h * 0.5), (scale, 0.0, 0.0), || {
                        self.paint_row(rt, (i, row), (y, h), b, (rad, px));
                    });
                }
            }
            // SAFETY: Đóng vùng cắt vừa mở.
            unsafe { rt.PopAxisAlignedClip() };
            let total = self.page.content_height();
            if total > list {
                let bar = (list * list / total).max(28.0);
                let y = HEAD_H + self.page.scroll.get() / (total - list) * (list - bar);
                // SAFETY: Thanh cuộn mảnh ở lề phải.
                unsafe { rt.FillRoundedRectangle(&rrect(CC_W - 6.0, y, 3.0, bar, 1.5), &b.track) };
            }
        }

        let fy = HEAD_H + list;
        let foot = D2D_RECT_F { left: 0.0, top: fy, right: CC_W, bottom: fy + FOOTER_H };
        // SAFETY: Dải chân sẫm hơn nền.
        unsafe { rt.FillRectangle(&foot, &b.footer) };
        self.divider(rt, fy, b, px);
        self.paint_glow(rt, b, CcHit::MoreSettings, &rrect(EDGE, fy + 5.0, ROW_W, FOOTER_H - 10.0, rad));
        let at = (PAD, fy, INNER_W, FOOTER_H);
        self.touched(rt, CcHit::MoreSettings, at, || t.draw(rt, page.more().0, &t.tip_fmt, at, &b.text));
    }

    fn paint_row(
        &self,
        rt: &ID2D1RenderTarget,
        (i, row): (usize, &PageRow),
        (y, h): (f32, f32),
        b: &Brushes,
        (rad, px): (f32, f32),
    ) {
        let (v, t) = (&self.page, &self.text);
        if row.kind == RowKind::Heading {
            t.draw(rt, &row.title, &t.tip_fmt, (PAD, y + 4.0, INNER_W, HEADING_H - 4.0), &b.muted);
            return;
        }
        let shape = rrect(EDGE, y + 2.0, ROW_W, h - 4.0, rad);
        let open = v.is_open(row);
        let chosen = matches!(row.kind, RowKind::Choice { on: true } | RowKind::Link { on: true, .. });
        // SAFETY: Mọi brush và hình hợp lệ trong phiên `BeginDraw`.
        unsafe {
            if open || chosen {
                rt.FillRoundedRectangle(&shape, &b.card);
            }
            if chosen {
                rt.FillRoundedRectangle(&rrect(EDGE, y + (ROW_H - 16.0) * 0.5, 3.0, 16.0, 1.5), &b.accent);
            }
        }
        if !open {
            self.paint_glow(rt, b, CcHit::Row(i), &shape);
        }
        match &row.icon {
            Some(RowIcon::Glyph(icon)) => t.draw(rt, icon, &t.icon_fmt, (PAD - 4.0, y, 28.0, ROW_H), &b.text),
            Some(RowIcon::Pic(pic)) => draw_pic(rt, pic, PAD, y + (ROW_H - ICON) * 0.5, ICON, ICON, 1.0),
            None => {}
        }

        let busy = v.busy.borrow().as_ref().filter(|(id, _)| *id == row.id).map(|&(_, on)| on);
        let failed = v.failed.borrow().as_ref().filter(|(id, _)| *id == row.id).map(|(_, why)| why.clone());
        let (detail, tone): (&str, &ID2D1Brush) = match (busy, &failed) {
            (Some(true), _) => ("Đang kết nối...", &b.muted),
            (Some(false), _) => ("Đang ngắt kết nối...", &b.muted),
            (None, Some(why)) => (why, &b.danger),
            (None, None) => (&row.detail, &b.muted),
        };
        let right = match row.kind {
            RowKind::Switch { .. } => SWITCH_W + 10.0,
            RowKind::Choice { on: true } => 26.0,
            _ => 0.0,
        };
        let width = CC_W - PAD - TEXT_X - right;
        if let RowKind::Level { percent, muted } = row.kind {
            t.draw(rt, &row.title, &t.menu_fmt, (TEXT_X, y + 3.0, width, 20.0), &b.text);
            self.paint_level(rt, b, i, (y + 32.0, percent, muted));
        } else if detail.is_empty() {
            t.draw(rt, &row.title, &t.menu_fmt, (TEXT_X, y, width, ROW_H), &b.text);
        } else {
            t.draw(rt, &row.title, &t.menu_fmt, (TEXT_X, y + 5.0, width, 19.0), &b.text);
            t.draw(rt, detail, &t.tip_fmt, (TEXT_X, y + 23.0, width, 17.0), tone);
        }
        match row.kind {
            RowKind::Switch { .. } => {
                let r = rect(CC_W - PAD - SWITCH_W, y + (ROW_H - SWITCH_H) * 0.5, SWITCH_W, SWITCH_H);
                self.paint_switch(rt, b, r, CcHit::Row(i), px);
            }
            RowKind::Choice { on: true } => {
                t.draw(rt, glyph::CHECK, &t.icon_fmt, (CC_W - PAD - 22.0, y, 22.0, ROW_H), &b.accent);
            }
            RowKind::Link { on, need } if open => self.paint_link(rt, b, (i, on, need), y, (rad, px)),
            _ => {}
        }
    }

    fn paint_level(&self, rt: &ID2D1RenderTarget, b: &Brushes, i: usize, (cy, percent, muted): (f32, u8, bool)) {
        let (left, width) = level_track();
        let ratio = f32::from(percent) / 100.0;
        let fill = if muted { &b.muted } else { &b.accent };
        let point = Vector2 { x: left + width * ratio, y: cy };
        let dot = |r: f32| D2D1_ELLIPSE { point, radiusX: r, radiusY: r };
        // SAFETY: Rãnh, phần đã kéo và núm tròn trong phiên `BeginDraw`.
        unsafe {
            rt.FillRoundedRectangle(&rrect(left, cy - 1.5, width, 3.0, 1.5), &b.track);
            rt.FillRoundedRectangle(&rrect(left, cy - 1.5, (width * ratio).max(3.0), 3.0, 1.5), fill);
            rt.FillEllipse(&dot(6.5), &b.knob);
            rt.FillEllipse(&dot(knob_dot(3.5, self.glow.touch(CcHit::Level(i)), self.glow.of(CcHit::Level(i)))), fill);
        }
        let label = if muted { "Tắt".to_string() } else { percent.to_string() };
        let area = (CC_W - PAD - 30.0, cy - 9.0, 30.0, 18.0);
        self.text.draw(rt, &label, &self.text.tile_fmt, area, &b.text);
    }

    /// Phần mở rộng của một dòng: ô mật khẩu (nếu cần) và nút bấm. `y` là mép trên của dòng.
    fn paint_link(
        &self,
        rt: &ID2D1RenderTarget,
        b: &Brushes,
        (i, on, need): (usize, bool, LinkNeed),
        y: f32,
        (rad, px): (f32, f32),
    ) {
        let (v, t) = (&self.page, &self.text);
        if need == LinkNeed::Password {
            let f = field_rect(y);
            let (w, h) = (f.right - f.left, f.bottom - f.top);
            // SAFETY: Ô nhập nền sẫm, vạch nhấn dưới đáy.
            unsafe {
                rt.FillRoundedRectangle(&rrect(f.left, f.top, w, h, rad), &b.footer);
                rt.DrawRoundedRectangle(&rrect(f.left, f.top, w, h, rad), &b.border, px, None);
                rt.FillRoundedRectangle(&rrect(f.left + 1.0, f.bottom - 2.0, w - 2.0, 2.0, 1.0), &b.accent);
            }
            let password = v.password.borrow();
            let count = password.chars().count();
            // Dài quá ô thì chỉ hiện đoạn cuối, chỗ đang gõ.
            let shown: String = match v.reveal.get() {
                true => password.chars().skip(count.saturating_sub(20)).collect(),
                false => "•".repeat(count.min(24)),
            };
            let area = (f.left + 10.0, f.top, w - 46.0, h);
            let caret = if count == 0 {
                t.draw(rt, "Nhập mật khẩu mạng", &t.tip_fmt, area, &b.muted);
                0.0
            } else {
                t.draw(rt, &shown, &t.menu_fmt, area, &b.text);
                t.measure_width(&shown, &t.menu_fmt, area.2).min(area.2)
            };
            // SAFETY: Con trỏ nhập.
            unsafe { rt.FillRectangle(&rect(area.0 + caret, f.top + 8.0, 1.0, h - 16.0), &b.text) };
            let eye = eye_rect(y);
            self.paint_glow(rt, b, CcHit::Eye, &rrect(eye.left, eye.top, 28.0, 28.0, rad));
            let icon = if v.reveal.get() { glyph::HIDE } else { glyph::VIEW };
            let at = (eye.left, eye.top, 28.0, 28.0);
            self.touched(rt, CcHit::Eye, at, || t.draw(rt, icon, &t.icon_fmt, at, &b.text));
        }

        let r = button_rect(need, y);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let shape = rrect(r.left, r.top, w, h, rad);
        let (label, main) = match (need, on) {
            (LinkNeed::Settings(_), _) => ("Mở Cài đặt", true),
            (_, true) => ("Ngắt kết nối", false),
            (_, false) => ("Kết nối", true),
        };
        let ready = self.can_submit(need);
        let fg = match (ready, main) {
            (false, _) => &b.muted,
            (true, true) => &b.dark,
            (true, false) => &b.text,
        };
        self.touched(rt, CcHit::RowButton(i), (r.left, r.top, w, h), || {
            // SAFETY: Nền nút; nút chính tô màu nhấn khi bấm được.
            unsafe {
                rt.FillRoundedRectangle(&shape, if ready && main { &b.accent } else { &b.card });
                if !(ready && main) {
                    rt.DrawRoundedRectangle(&shape, &b.border, px, None);
                }
            }
            if ready {
                self.paint_glow(rt, b, CcHit::RowButton(i), &shape);
            }
            t.draw(rt, label, &t.tile_fmt, (r.left, r.top, w, h), fg);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(id: &str, need: LinkNeed) -> PageRow {
        PageRow::new(id, "", id, RowKind::Link { on: false, need })
    }

    #[test]
    fn open_row_grows_for_password_and_button() {
        let v = PageView::default();
        let rows = vec![PageRow::heading("Mạng"), link("a", LinkNeed::Password), link("b", LinkNeed::Nothing)];
        v.rows.replace(rows);
        assert_eq!(v.content_height(), HEADING_H + ROW_H * 2.0);
        v.open.replace(Some("a".into()));
        assert!(v.typing());
        assert_eq!(v.spans()[2].0, HEADING_H + ROW_H + FIELD_H + BUTTON_H);
        v.open.replace(Some("b".into()));
        assert!(!v.typing());
        assert_eq!(v.content_height(), HEADING_H + ROW_H * 2.0 + BUTTON_H);
        assert_eq!(v.open_row().unwrap().1, HEADING_H + ROW_H);
    }

    #[test]
    fn leaving_a_page_forgets_the_password() {
        let v = PageView::default();
        v.reset(Some(QuickPage::Wifi));
        v.open.replace(Some("a".into()));
        v.password.borrow_mut().push_str("matkhau123");
        v.reset(None);
        assert!(v.password.borrow().is_empty() && v.open.borrow().is_none() && v.current().is_none());
    }
}
