//! Bảng của chuông (thông báo của Windows gom theo ứng dụng) và bảng của đồng hồ (lịch tháng).

use std::cell::{Cell, RefCell};

use taskbar_core::notices::{self, LINE, Month, Notice, NoticeCommand, NoticeList, Row, Span};
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ELLIPSE, ID2D1RenderTarget};

use super::{Brushes, CC_W, CcHit, CcInner, ControlAction, ControlStyle, INNER_W, PAD, Panel, in_rect, rrect};
use crate::glyph;
use crate::motion::{self, placed};
use crate::painter::draw_pic;

const HEAD_H: f32 = 44.0;
const BTN: f32 = 28.0;
const EMPTY_H: f32 = 60.0;
const LIST_MAX: f32 = 420.0;
const LIST_MIN: f32 = 90.0;
const LIST_PAD: f32 = 10.0;
/// Lề của thẻ, rộng hơn nội dung một chút như các dòng của trang con.
const EDGE: f32 = PAD - 8.0;
const CARD_W: f32 = CC_W - EDGE * 2.0;
const TEXT_W: f32 = CARD_W - notices::INSET * 2.0;
const AGE_W: f32 = 54.0;
const CLOSE: f32 = 22.0;

const DATE_H: f32 = 40.0;
const MONTH_H: f32 = 30.0;
const DAYS_H: f32 = 24.0;
const WEEK_H: f32 = 29.0;
pub(super) const CAL_H: f32 = DATE_H + MONTH_H + DAYS_H + WEEK_H * 6.0 + 12.0;

/// Một nấc bánh xe chuột.
const WHEEL_NOTCH: f32 = 120.0;

#[derive(Default)]
pub(super) struct NoticeView {
    list: RefCell<Vec<Notice>>,
    /// Windows không cho đọc thông báo.
    denied: Cell<bool>,
    /// Số dòng nội dung của từng thông báo, đo một lần khi nhận.
    lines: RefCell<Vec<u32>>,
    rows: RefCell<Vec<Span>>,
    total: Cell<f32>,
    /// Ứng dụng đang hiện hết thông báo.
    expanded: RefCell<Vec<String>>,
    scroll: Cell<f32>,
    goal: Cell<f32>,
    /// Tháng đang xem; `None` là tháng hiện tại.
    month: Cell<Option<Month>>,
    wheel: Cell<f32>,
    /// Lịch vừa sang tháng khác: phần quãng trượt còn lại, dương là tháng sau.
    turn: Cell<f32>,
}

impl CcInner {
    pub(super) fn forget_notices(&self) {
        let v = &self.notices;
        v.expanded.borrow_mut().clear();
        v.scroll.set(0.0);
        v.goal.set(0.0);
        v.month.set(None);
        v.wheel.set(0.0);
        v.turn.set(0.0);
        self.arrange_notices();
    }

    pub(super) fn set_notices(&self, list: NoticeList) {
        let v = &self.notices;
        v.denied.set(list.is_none());
        let list = list.unwrap_or_default();
        v.lines.replace(list.iter().map(|n| self.text.count_lines(&n.body, TEXT_W, notices::MAX_LINES)).collect());
        v.list.replace(list);
        self.arrange_notices();
    }

    fn arrange_notices(&self) {
        let v = &self.notices;
        let (rows, total) = notices::arrange(&v.list.borrow(), &v.lines.borrow(), &v.expanded.borrow());
        v.rows.replace(rows);
        v.total.set(total);
        self.scroll_notices(0.0);
    }

    fn scroll_notices(&self, by: f32) {
        let v = &self.notices;
        let max = (v.total.get() - self.notice_list_h()).max(0.0);
        v.goal.set((v.goal.get() + by).clamp(0.0, max));
        v.scroll.set(v.scroll.get().min(max));
    }

    /// Bánh xe chuột: cuộn danh sách thông báo, hoặc đổi tháng trên lịch.
    pub(super) fn wheel_notices(&self, delta: f32) {
        let v = &self.notices;
        if self.panel.get() == Panel::Notices {
            self.scroll_notices(-delta * 0.45);
        } else {
            // Bàn di chuột gửi nhiều bước nhỏ nên cộng dồn cho đủ một nấc.
            let sum = v.wheel.get() + delta;
            let notches = (sum / WHEEL_NOTCH).trunc();
            v.wheel.set(sum - notches * WHEEL_NOTCH);
            self.step_month(-notches as i32);
        }
        self.paint();
    }

    fn step_month(&self, by: i32) {
        if let Some(style) = self.style.get() {
            let today = Month::of(style.now);
            let month = self.notices.month.get().unwrap_or(today).step(by);
            self.notices.month.set(Some(month).filter(|m| *m != today));
            self.notices.turn.set(by.signum() as f32);
        }
    }

    /// Tiến chuyển động cuộn; `true` nếu còn dở dang.
    pub(super) fn step_notices(&self, dt: f32) -> bool {
        let v = &self.notices;
        let left = v.goal.get() - v.scroll.get();
        let near = left.abs() < 0.3;
        v.scroll.set(v.scroll.get() + if near { left } else { left * motion::progress(dt, motion::TAU_SCROLL) });
        let turn = v.turn.get() * (1.0 - motion::progress(dt, motion::TAU_MOVE));
        v.turn.set(if turn.abs() < 0.01 { 0.0 } else { turn });
        !near || v.turn.get() != 0.0
    }

    fn notice_list_h(&self) -> f32 {
        let scale = self.style.get().map_or(1.0, |s| s.scale.max(0.5));
        let room = self.mon.get().3 as f32 / scale - 90.0 - HEAD_H - LIST_PAD;
        self.notices.total.get().min(LIST_MAX.min(room).max(LIST_MIN))
    }

    pub(super) fn notices_height(&self) -> f32 {
        if self.notices.rows.borrow().is_empty() {
            HEAD_H + EMPTY_H
        } else {
            HEAD_H + self.notice_list_h() + LIST_PAD
        }
    }

    pub(super) fn hit_notices(&self, x: f32, y: f32) -> CcHit {
        let v = &self.notices;
        if in_rect(gear(), x, y) {
            return CcHit::NoticeSettings;
        }
        if !v.rows.borrow().is_empty() {
            if in_rect(clear_button(), x, y) {
                return CcHit::NoticeClear;
            }
            if y >= HEAD_H && y < HEAD_H + self.notice_list_h() && (EDGE..CC_W - EDGE).contains(&x) {
                let at = y - HEAD_H + v.scroll.get();
                let found = v.rows.borrow().iter().find(|s| at >= s.y && at < s.y + s.h).copied();
                let Some(Span { row, y: top, .. }) = found else {
                    return CcHit::None;
                };
                let on_close = in_rect(close_rect(row, top), x, at);
                return match row {
                    Row::App(i) if on_close => CcHit::NoticeApp(i),
                    Row::App(_) => CcHit::None,
                    Row::Card(i) if on_close => CcHit::NoticeClose(i),
                    Row::Card(i) => CcHit::NoticeOpen(i),
                    Row::More { first, .. } => CcHit::NoticeMore(first),
                };
            }
        }
        CcHit::None
    }

    pub(super) fn hit_calendar(&self, x: f32, y: f32) -> CcHit {
        let [up, down] = month_buttons();
        if in_rect(up, x, y) {
            CcHit::MonthUp
        } else if in_rect(down, x, y) {
            CcHit::MonthDown
        } else if self.notices.month.get().is_some() && y < DATE_H {
            CcHit::Today
        } else {
            CcHit::None
        }
    }

    /// `false` nếu `hit` không thuộc bảng này.
    pub(super) fn click_notices(&self, hit: CcHit) -> bool {
        let v = &self.notices;
        let get = |i: usize| v.list.borrow().get(i).cloned();
        match hit {
            CcHit::NoticeSettings => {
                let page = if v.denied.get() { "ms-settings:privacy-notifications" } else { "ms-settings:notifications" };
                self.hide(false);
                (self.on_action)(ControlAction::OpenSettings(page));
            }
            CcHit::NoticeClear => self.drop_notices(NoticeCommand::Clear, |_| true),
            CcHit::NoticeClose(i) => {
                if let Some(n) = get(i) {
                    self.drop_notices(NoticeCommand::Remove(vec![n.id]), |o| o.id == n.id);
                }
            }
            CcHit::NoticeApp(i) => {
                if let Some(n) = get(i) {
                    let same = |o: &Notice| o.source() == n.source();
                    let ids = v.list.borrow().iter().filter(|o| same(o)).map(|o| o.id).collect();
                    self.drop_notices(NoticeCommand::Remove(ids), same);
                }
            }
            CcHit::NoticeOpen(i) => {
                if let Some(n) = get(i) {
                    self.hide(false);
                    self.drop_notices(NoticeCommand::Open { id: n.id, app_id: n.app_id }, |o| o.id == n.id);
                }
            }
            CcHit::NoticeMore(i) => {
                if let Some(n) = get(i) {
                    v.expanded.borrow_mut().push(n.source().to_string());
                    self.arrange_notices();
                    self.refit();
                }
            }
            CcHit::MonthUp | CcHit::MonthDown => {
                self.step_month(if hit == CcHit::MonthUp { -1 } else { 1 });
                self.paint();
            }
            CcHit::Today => {
                if let (Some(month), Some(style)) = (v.month.take(), self.style.get()) {
                    let today = Month::of(style.now);
                    let later = (month.year, month.month) < (today.year, today.month);
                    v.turn.set(if later { 1.0 } else { -1.0 });
                }
                self.paint();
            }
            _ => return false,
        }
        true
    }

    /// Bỏ khỏi bảng ngay rồi mới báo Windows, để nút phản hồi tức thì.
    fn drop_notices(&self, command: NoticeCommand, gone: impl Fn(&Notice) -> bool) {
        let left: Vec<Notice> = self.notices.list.borrow().iter().filter(|n| !gone(n)).cloned().collect();
        self.set_notices(Some(left));
        if self.visible.get() {
            self.refit();
        }
        (self.on_action)(ControlAction::Notice(command));
    }

    /// Nội dung đổi khi đang mở: chỉnh lại chiều cao rồi vẽ.
    pub(super) fn refit(&self) {
        if let Some(style) = self.style.get() {
            self.fit(&style);
            self.paint();
        }
    }

    pub(super) fn paint_notices(&self, rt: &ID2D1RenderTarget, style: &ControlStyle, b: &Brushes) {
        let (t, v) = (&self.text, &self.notices);
        let rad = style.radius * 0.5;
        t.draw(rt, "Thông báo", &t.heading_fmt, (PAD, 0.0, 120.0, HEAD_H), &b.text);
        let g = gear();
        self.paint_glow(rt, b, CcHit::NoticeSettings, &rrect(g.left, g.top, BTN, BTN, rad));
        let at = (g.left, g.top, BTN, BTN);
        self.touched(rt, CcHit::NoticeSettings, at, || t.draw(rt, glyph::SETTINGS, &t.icon_fmt, at, &b.text));

        let rows = v.rows.borrow();
        if rows.is_empty() {
            let text = if v.denied.get() { "Windows chưa cho đọc thông báo" } else { "Không có thông báo mới" };
            t.draw(rt, text, &t.tile_fmt, (PAD, HEAD_H - 4.0, INNER_W, EMPTY_H - 8.0), &b.muted);
        } else {
            let c = clear_button();
            let w = c.right - c.left;
            self.paint_glow(rt, b, CcHit::NoticeClear, &rrect(c.left, c.top, w, BTN, rad));
            let at = (c.left, c.top, w, BTN);
            self.touched(rt, CcHit::NoticeClear, at, || t.draw(rt, "Xoá tất cả", &t.tile_fmt, at, &b.text));

            let h = self.notice_list_h();
            let clip = D2D_RECT_F { left: 0.0, top: HEAD_H, right: CC_W, bottom: HEAD_H + h };
            // SAFETY: `PushAxisAlignedClip` luôn đi cặp với `PopAxisAlignedClip` bên dưới.
            unsafe { rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            let offset = HEAD_H - v.scroll.get();
            let (list, now) = (v.list.borrow(), notices::unix_now());
            for s in rows.iter().filter(|s| offset + s.y + s.h >= HEAD_H && offset + s.y <= HEAD_H + h) {
                let y = offset + s.y;
                let hit = match s.row {
                    Row::Card(i) => CcHit::NoticeOpen(i),
                    Row::More { first, .. } => CcHit::NoticeMore(first),
                    Row::App(_) => CcHit::None,
                };
                let shift = self.intro.shift((y - HEAD_H).max(0.0) / 52.0);
                let scale = self.glow.touch(hit).scale(CARD_W);
                placed(rt, (CC_W * 0.5, y + s.h * 0.5), (scale, 0.0, shift), || {
                    self.paint_notice_row(rt, &list, now, Span { y, ..*s }, b, rad);
                });
            }
            // SAFETY: Đóng vùng cắt vừa mở.
            unsafe { rt.PopAxisAlignedClip() };
            let total = v.total.get();
            if total > h {
                let bar = (h * h / total).max(28.0);
                let y = HEAD_H + v.scroll.get() / (total - h) * (h - bar);
                // SAFETY: Thanh cuộn mảnh ở lề phải.
                unsafe { rt.FillRoundedRectangle(&rrect(CC_W - 7.0, y, 3.0, bar, 1.5), &b.track) };
            }
        }
    }

    fn paint_notice_row(&self, rt: &ID2D1RenderTarget, list: &[Notice], now: i64, s: Span, b: &Brushes, rad: f32) {
        let t = &self.text;
        let Some(n) = list.get(s.row.index()) else {
            return;
        };
        let left = EDGE + notices::INSET;
        let close = close_rect(s.row, s.y);
        let draw_close = |hit: CcHit| {
            self.paint_glow(rt, b, hit, &rrect(close.left, close.top, CLOSE, CLOSE, rad));
            let at = (close.left, close.top, CLOSE, CLOSE);
            self.touched(rt, hit, at, || t.draw(rt, glyph::CLOSE, &t.icon_small_fmt, at, &b.text));
        };
        match s.row {
            Row::App(i) => {
                let mut x = left;
                if let Some(pic) = &n.icon {
                    draw_pic(rt, pic, x, s.y + (s.h - 16.0) * 0.5, 16.0, 16.0, 1.0);
                    x += 23.0;
                }
                t.draw(rt, &n.app, &t.tip_fmt, (x, s.y, close.left - x - 6.0, s.h), &b.muted);
                draw_close(CcHit::NoticeApp(i));
            }
            Row::Card(i) => {
                let shape = rrect(EDGE, s.y, CARD_W, s.h, rad);
                // SAFETY: Nền thẻ trong phiên `BeginDraw`.
                unsafe { rt.FillRoundedRectangle(&shape, &b.card) };
                self.paint_glow(rt, b, CcHit::NoticeOpen(i), &shape);
                let y = s.y + notices::INSET;
                let title = (left, y, TEXT_W - AGE_W - 6.0, notices::TITLE);
                t.draw(rt, &n.title, &t.heading_fmt, title, &b.text);
                if [CcHit::NoticeOpen(i), CcHit::NoticeClose(i)].contains(&self.hovered.get()) {
                    draw_close(CcHit::NoticeClose(i));
                } else {
                    let at = (left + TEXT_W - AGE_W, y, AGE_W, notices::TITLE);
                    t.draw(rt, &notices::age(now, n.at), &t.age_fmt, at, &b.muted);
                }
                let body = s.h - notices::INSET * 2.0 - notices::TITLE;
                if body >= LINE {
                    t.draw(rt, &n.body, &t.body_fmt, (left, y + notices::TITLE, TEXT_W, body), &b.muted);
                }
            }
            Row::More { first, count } => {
                let shape = rrect(EDGE, s.y, CARD_W, s.h, rad);
                self.paint_glow(rt, b, CcHit::NoticeMore(first), &shape);
                t.draw(rt, &format!("Xem thêm {count} thông báo"), &t.tile_fmt, (EDGE, s.y, CARD_W, s.h), &b.text);
            }
        }
    }

    pub(super) fn paint_calendar(&self, rt: &ID2D1RenderTarget, style: &ControlStyle, b: &Brushes) {
        let t = &self.text;
        let now = style.now;
        let today = Month::of(now);
        let month = self.notices.month.get().unwrap_or(today);
        let rad = style.radius * 0.5;

        self.paint_glow(rt, b, CcHit::Today, &rrect(EDGE, 5.0, CARD_W, DATE_H - 10.0, rad));
        t.draw(rt, &now.format_full_date(), &t.heading_fmt, (PAD, 0.0, 180.0, DATE_H), &b.text);
        t.draw(rt, &now.format_time(style.show_seconds), &t.age_fmt, (CC_W - PAD - 90.0, 0.0, 90.0, DATE_H), &b.muted);

        let name = format!("Tháng {}, {}", month.month, month.year);
        t.draw(rt, &name, &t.status_fmt, (PAD, DATE_H, 160.0, MONTH_H), &b.text);
        let buttons = [(CcHit::MonthUp, glyph::CHEVRON_UP), (CcHit::MonthDown, glyph::CHEVRON_DOWN)];
        for (r, (hit, icon)) in month_buttons().into_iter().zip(buttons) {
            self.paint_glow(rt, b, hit, &rrect(r.left, r.top, BTN, BTN, rad));
            let at = (r.left, r.top, BTN, BTN);
            self.touched(rt, hit, at, || t.draw(rt, icon, &t.icon_small_fmt, at, &b.text));
        }

        let cell_w = INNER_W / 7.0;
        let head = DATE_H + MONTH_H;
        for (i, name) in ["T2", "T3", "T4", "T5", "T6", "T7", "CN"].iter().enumerate() {
            t.draw(rt, name, &t.small_fmt, (PAD + i as f32 * cell_w, head, cell_w, DAYS_H), &b.muted);
        }
        let turn = self.notices.turn.get();
        let days = head + DAYS_H;
        let clip = D2D_RECT_F { left: 0.0, top: days, right: CC_W, bottom: days + WEEK_H * 6.0 };
        let fade = |v: f32| {
            for brush in [&b.text, &b.faint, &b.accent, &b.dark] {
                // SAFETY: Brush của chính lượt vẽ này.
                unsafe { brush.SetOpacity(v) };
            }
        };
        // SAFETY: `PushAxisAlignedClip` luôn đi cặp với `PopAxisAlignedClip` bên dưới.
        unsafe { rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        fade(1.0 - turn.abs());
        for (slot, (day, inside)) in month.cells().enumerate() {
            let shift = turn * WEEK_H * 1.5 + self.intro.shift(1.0 + (slot / 7) as f32);
            placed(rt, (0.0, 0.0), (1.0, 0.0, shift), || {
                let x = PAD + (slot % 7) as f32 * cell_w;
                let y = head + DAYS_H + (slot / 7) as f32 * WEEK_H;
                let is_today = inside && month == today && day == now.day;
                if is_today {
                    let point = Vector2 { x: x + cell_w * 0.5, y: y + WEEK_H * 0.5 };
                    // SAFETY: Chấm tròn đánh dấu hôm nay.
                    unsafe { rt.FillEllipse(&D2D1_ELLIPSE { point, radiusX: 13.5, radiusY: 13.5 }, &b.accent) };
                }
                let fg = match (is_today, inside) {
                    (true, _) => &b.dark,
                    (_, true) => &b.text,
                    _ => &b.faint,
                };
                t.draw(rt, &day.to_string(), &t.tile_fmt, (x, y, cell_w, WEEK_H), fg);
            });
        }
        fade(1.0);
        // SAFETY: Đóng vùng cắt vừa mở.
        unsafe { rt.PopAxisAlignedClip() };
    }
}

fn square(left: f32, top: f32, size: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right: left + size, bottom: top + size }
}

fn gear() -> D2D_RECT_F {
    square(CC_W - EDGE - BTN, (HEAD_H - BTN) * 0.5, BTN)
}

fn clear_button() -> D2D_RECT_F {
    let g = gear();
    D2D_RECT_F { left: g.left - 82.0, right: g.left - 4.0, ..g }
}

/// Nút X của một dòng: ở giữa dòng tên ứng dụng, hoặc ngang tiêu đề của thẻ.
fn close_rect(row: Row, top: f32) -> D2D_RECT_F {
    let (right, y) = match row {
        Row::Card(_) => (CC_W - EDGE - 6.0, top + notices::INSET + (notices::TITLE - CLOSE) * 0.5),
        _ => (CC_W - EDGE - 3.0, top + (notices::APP_H - CLOSE) * 0.5),
    };
    square(right - CLOSE, y, CLOSE)
}

fn month_buttons() -> [D2D_RECT_F; 2] {
    let y = DATE_H + (MONTH_H - BTN) * 0.5;
    [2.0, 1.0].map(|n: f32| square(CC_W - EDGE - n * (BTN + 2.0) + 2.0, y, BTN))
}
