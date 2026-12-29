//! Bố cục bảng ảnh thu nhỏ các cửa sổ của một ứng dụng (đơn vị DIP).

use crate::data::WindowEntry;
use crate::groups::AppGroup;
use crate::layout::RectF;
use crate::snap::SnapGroup;

/// Khung chứa ảnh ở cỡ đầy đủ.
const THUMB_W: f32 = 200.0;
const THUMB_H: f32 = 118.0;
/// Đủ chỗ cho icon, vài chữ tiêu đề và nút đóng.
const CELL_MIN_W: f32 = 132.0;
/// Dòng tiêu đề phía trên ảnh.
pub const HEAD_H: f32 = 30.0;
const PAD: f32 = 5.0;
const INSET: f32 = 8.0;
const CLOSE: f32 = 22.0;
/// Nhiều cửa sổ thì ảnh nhỏ dần; nhỏ hơn nữa thì không còn nhìn ra nội dung.
const SCALES: [f32; 4] = [1.0, 0.85, 0.7, 0.6];

/// Một ô trong bảng: một cửa sổ, hoặc cả nhóm đang chia màn hình.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewItem {
    pub windows: Vec<WindowEntry>,
    /// Chỗ của từng cửa sổ trong ảnh, theo tỉ lệ `0..=1`.
    pub parts: Vec<RectF>,
    /// Cỡ của cả nhóm; `None` khi là một cửa sổ.
    pub group: Option<(f32, f32)>,
}

impl PreviewItem {
    /// Cùng cửa sổ và chỗ đứng thì không cần xếp lại.
    pub fn same_frame(&self, o: &Self) -> bool {
        let same = |(a, b): (&WindowEntry, &WindowEntry)| a.hwnd == b.hwnd && a.minimized == b.minimized;
        self.parts == o.parts && self.windows.len() == o.windows.len() && self.windows.iter().zip(&o.windows).all(same)
    }

    pub fn same_titles(&self, o: &Self) -> bool {
        self.windows.iter().map(|w| &w.title).eq(o.windows.iter().map(|w| &w.title))
    }

    fn snapped(snap: &SnapGroup, apps: &[AppGroup]) -> Option<Self> {
        let find = |hwnd| apps.iter().flat_map(|g| &g.windows).find(|w| w.hwnd == hwnd).cloned();
        let windows: Option<Vec<_>> = snap.members.iter().map(|m| find(m.0)).collect();
        let rects = snap.members.iter().map(|(_, s)| RectF { x: s.x as f32, y: s.y as f32, w: s.w as f32, h: s.h as f32 });
        let all = rects.clone().reduce(RectF::union)?;
        let part = |r: RectF| RectF { x: (r.x - all.x) / all.w, y: (r.y - all.y) / all.h, w: r.w / all.w, h: r.h / all.h };
        Some(Self { windows: windows?, parts: rects.map(part).collect(), group: Some((all.w, all.h)) })
    }
}

/// Các ô cho nút `app`: từng cửa sổ của nó, rồi các nhóm chia màn hình có nó.
pub fn preview_items(app: &AppGroup, apps: &[AppGroup], snaps: &[SnapGroup]) -> Vec<PreviewItem> {
    let whole = RectF { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
    let single = |w: &WindowEntry| PreviewItem { windows: vec![w.clone()], parts: vec![whole], group: None };
    let ours = |s: &&SnapGroup| app.windows.iter().any(|w| s.contains(w.hwnd));
    let groups = snaps.iter().filter(ours).filter_map(|s| PreviewItem::snapped(s, apps));
    app.windows.iter().map(single).chain(groups).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub frame: RectF,
    pub thumb: RectF,
    pub close: RectF,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewHit {
    Window(usize),
    Close(usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreviewLayout {
    pub w: f32,
    pub h: f32,
    pub cells: Vec<Cell>,
}

impl PreviewLayout {
    /// `sizes` là cỡ thật của từng cửa sổ. `None` nếu xếp không vừa `max_w`.
    pub fn compute(sizes: &[(f32, f32)], max_w: f32) -> Option<Self> {
        if sizes.is_empty() {
            return None;
        }
        SCALES.iter().map(|&s| Self::at(sizes, s)).find(|l| l.w <= max_w)
    }

    fn at(sizes: &[(f32, f32)], scale: f32) -> Self {
        let (max_w, max_h) = (THUMB_W * scale, THUMB_H * scale);
        let h = HEAD_H + max_h + INSET;
        let mut x = PAD;
        let mut cells = Vec::with_capacity(sizes.len());
        for &(sw, sh) in sizes {
            let (sw, sh) = (sw.max(1.0), sh.max(1.0));
            let k = (max_w / sw).min(max_h / sh);
            let (tw, th) = (sw * k, sh * k);
            let w = (tw + INSET * 2.0).max(CELL_MIN_W);
            let frame = RectF { x, y: PAD, w, h };
            cells.push(Cell {
                frame,
                thumb: RectF { x: x + (w - tw) * 0.5, y: PAD + HEAD_H + (max_h - th) * 0.5, w: tw, h: th },
                close: RectF { x: x + w - CLOSE - 4.0, y: PAD + (HEAD_H - CLOSE) * 0.5, w: CLOSE, h: CLOSE },
            });
            x += w;
        }
        Self { w: x + PAD, h: h + PAD * 2.0, cells }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<PreviewHit> {
        let i = self.cells.iter().position(|c| c.frame.contains(x, y))?;
        let close = self.cells[i].close.contains(x, y);
        Some(if close { PreviewHit::Close(i) } else { PreviewHit::Window(i) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::SnapSpot;
    use crate::groups::AppArranger;

    #[test]
    fn snapped_windows_add_a_group_cell() {
        let win = |hwnd: isize, app: &str| WindowEntry {
            hwnd,
            title: app.into(),
            app_id: app.into(),
            icon: None,
            active: false,
            minimized: false,
            snap: None,
        };
        let apps = AppArranger::default().arrange(vec![win(1, "a"), win(2, "b"), win(3, "c")], true);
        let half = |x| SnapSpot { monitor: 1, x, y: 0, w: 960, h: 1040 };
        let snaps = [SnapGroup { members: vec![(1, half(0)), (2, half(960))] }];
        let of = |hwnd| preview_items(apps.iter().find(|g| g.contains(hwnd)).unwrap(), &apps, &snaps);
        let items = of(2);
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].group, Some((1920.0, 1040.0)));
        assert_eq!(items[1].windows.iter().map(|w| w.hwnd).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(items[1].parts[1], RectF { x: 0.5, y: 0.0, w: 0.5, h: 1.0 });
        assert!(items[1].same_frame(&of(1)[1]));
        assert_eq!(of(3).len(), 1);
    }

    #[test]
    fn thumbnails_keep_shape_and_shrink_to_fit() {
        let wide = (1920.0, 1080.0);
        let one = PreviewLayout::compute(&[wide], 1900.0).unwrap();
        let t = one.cells[0].thumb;
        assert_eq!(t.w, THUMB_W);
        assert!((t.w / t.h - 16.0 / 9.0).abs() < 0.01);

        // Cửa sổ dọc vẫn đủ rộng cho tiêu đề và ảnh nằm giữa.
        let tall = PreviewLayout::compute(&[(400.0, 1000.0)], 1900.0).unwrap().cells[0];
        assert_eq!(tall.frame.w, CELL_MIN_W);
        assert!((tall.thumb.x - tall.frame.x - (tall.frame.w - tall.thumb.w) * 0.5).abs() < 0.01);

        let many = PreviewLayout::compute(&[wide; 10], 1900.0).unwrap();
        assert!(many.w <= 1900.0 && many.cells[0].thumb.w < THUMB_W);
        assert!(PreviewLayout::compute(&[wide; 40], 1900.0).is_none());
        assert!(PreviewLayout::compute(&[], 1900.0).is_none());
    }

    #[test]
    fn close_button_wins_over_its_window() {
        let l = PreviewLayout::compute(&[(16.0, 9.0), (16.0, 9.0)], 1900.0).unwrap();
        let c = l.cells[1].close;
        assert_eq!(l.hit(c.x + 2.0, c.y + 2.0), Some(PreviewHit::Close(1)));
        assert_eq!(l.hit(l.cells[1].thumb.x + 1.0, 80.0), Some(PreviewHit::Window(1)));
        assert_eq!(l.hit(1.0, 1.0), None);
    }
}
