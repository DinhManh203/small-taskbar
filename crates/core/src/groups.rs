//! Sắp xếp ứng dụng trên dock: giữ thứ tự cố định theo lần mở đầu tiên, gom cửa sổ cùng ứng dụng.
//!
//! `EnumWindows` trả cửa sổ theo z-order nên thứ tự đổi mỗi lần chuyển focus. `AppArranger` ghi nhớ
//! vị trí của từng ứng dụng/cửa sổ để nút trên thanh không nhảy chỗ, kể cả khi cửa sổ tạm biến mất
//! (đổi màn hình ảo, thu xuống khay) rồi hiện lại. Người dùng kéo nút thì thứ tự mới được ghi nhớ.

use crate::data::WindowEntry;

/// Số ứng dụng/cửa sổ đã đóng còn được nhớ vị trí.
const MEMORY: usize = 128;

/// Một nút trên dock: một cửa sổ, hoặc nhiều cửa sổ của cùng ứng dụng. `windows` không bao giờ rỗng.
#[derive(Clone, Debug, PartialEq)]
pub struct AppGroup {
    pub windows: Vec<WindowEntry>,
    /// Vị trí trong `windows` của cửa sổ dùng gần nhất.
    recent: usize,
}

impl AppGroup {
    /// Cửa sổ đại diện: dùng gần nhất, cho icon, tiêu đề và thao tác mặc định.
    pub fn main(&self) -> &WindowEntry {
        &self.windows[self.recent]
    }

    pub fn is_active(&self) -> bool {
        self.windows.iter().any(|w| w.active)
    }

    pub fn contains(&self, hwnd: isize) -> bool {
        self.windows.iter().any(|w| w.hwnd == hwnd)
    }

    /// Cửa sổ cần kích hoạt khi bấm `Win+số`: xoay vòng nếu nhóm đang focus, ngược lại lấy cửa sổ gần nhất.
    pub fn next_window(&self) -> isize {
        match self.windows.iter().position(|w| w.active) {
            Some(i) => self.windows[(i + 1) % self.windows.len()].hwnd,
            None => self.main().hwnd,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppArranger {
    app_order: Vec<String>,
    win_order: Vec<isize>,
    /// Cửa sổ dùng gần nhất đứng đầu.
    recent: Vec<isize>,
}

impl AppArranger {
    /// `windows` theo z-order (trên cùng trước). `grouped = false` cho mỗi cửa sổ một nút riêng,
    /// nhưng các cửa sổ cùng ứng dụng vẫn đứng cạnh nhau.
    pub fn arrange(&mut self, mut windows: Vec<WindowEntry>, grouped: bool) -> Vec<AppGroup> {
        // Duyệt ngược z-order: cửa sổ cũ hơn được xếp trước, cửa sổ vừa mở nằm cuối.
        for w in windows.iter().rev() {
            if !self.app_order.contains(&w.app_id) {
                self.app_order.push(w.app_id.clone());
            }
            if !self.win_order.contains(&w.hwnd) {
                self.win_order.push(w.hwnd);
                self.recent.insert(0, w.hwnd);
            }
        }
        if let Some(active) = windows.iter().find(|w| w.active) {
            self.recent.retain(|&h| h != active.hwnd);
            self.recent.insert(0, active.hwnd);
        }
        self.forget_oldest(&windows);

        windows.sort_by_key(|w| (rank(&self.app_order, &w.app_id), rank(&self.win_order, &w.hwnd)));

        let mut groups: Vec<AppGroup> = Vec::with_capacity(windows.len());
        for w in windows {
            match groups.last_mut() {
                Some(g) if grouped && g.windows[0].app_id == w.app_id => g.windows.push(w),
                _ => groups.push(AppGroup { windows: vec![w], recent: 0 }),
            }
        }
        for g in &mut groups {
            g.recent = (0..g.windows.len())
                .min_by_key(|&i| rank(&self.recent, &g.windows[i].hwnd))
                .unwrap_or(0);
        }
        groups
    }

    /// Thứ tự ứng dụng, để lưu và nạp lại giữa các lần chạy.
    pub fn order(&self) -> &[String] {
        &self.app_order
    }

    pub fn restore(&mut self, order: Vec<String>) {
        for id in order {
            if !self.app_order.contains(&id) {
                self.app_order.push(id);
            }
        }
    }

    /// Đưa nút `from` về chỗ nút `to`. Hai cửa sổ cùng ứng dụng thì đổi chỗ trong nhóm, khác ứng dụng
    /// thì dời cả ứng dụng.
    pub fn move_group(&mut self, from: &AppGroup, to: &AppGroup) {
        let (a, b) = (from.main(), to.main());
        if a.app_id == b.app_id {
            move_item(&mut self.win_order, &a.hwnd, &b.hwnd);
        } else {
            move_item(&mut self.app_order, &a.app_id, &b.app_id);
        }
    }

    fn forget_oldest(&mut self, live: &[WindowEntry]) {
        drop_excess(&mut self.app_order, |id| live.iter().any(|w| w.app_id == *id));
        drop_excess(&mut self.win_order, |h| live.iter().any(|w| w.hwnd == *h));
        let known = &self.win_order;
        self.recent.retain(|h| known.contains(h));
    }
}

fn move_item<T: PartialEq>(order: &mut Vec<T>, item: &T, dest: &T) {
    let at = |x: &T| order.iter().position(|o| o == x);
    if let (Some(from), Some(to)) = (at(item), at(dest)) {
        let moved = order.remove(from);
        order.insert(to, moved);
    }
}

fn rank<T: PartialEq>(order: &[T], item: &T) -> usize {
    order.iter().position(|x| x == item).unwrap_or(usize::MAX)
}

/// Bỏ bớt mục đã đóng (cũ nhất trước) khi danh sách vượt `MEMORY`; mục đang mở luôn được giữ.
fn drop_excess<T>(order: &mut Vec<T>, is_live: impl Fn(&T) -> bool) {
    let mut excess = order.len().saturating_sub(MEMORY);
    order.retain(|item| {
        if excess > 0 && !is_live(item) {
            excess -= 1;
            return false;
        }
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(hwnd: isize, app: &str) -> WindowEntry {
        WindowEntry {
            hwnd,
            title: format!("{app} {hwnd}"),
            app_id: app.into(),
            icon: None,
            active: false,
            minimized: false,
            snap: None,
        }
    }

    fn active(mut w: WindowEntry) -> WindowEntry {
        w.active = true;
        w
    }

    fn hwnds(groups: &[AppGroup]) -> Vec<Vec<isize>> {
        groups.iter().map(|g| g.windows.iter().map(|w| w.hwnd).collect()).collect()
    }

    #[test]
    fn order_does_not_follow_z_order() {
        let mut arr = AppArranger::default();
        let first = arr.arrange(vec![active(win(3, "c")), win(2, "b"), win(1, "a")], true);
        assert_eq!(hwnds(&first), [[1], [2], [3]]);
        let second = arr.arrange(vec![active(win(1, "a")), win(3, "c"), win(2, "b")], true);
        assert_eq!(hwnds(&second), [[1], [2], [3]]);
        assert!(second[0].is_active());
    }

    #[test]
    fn new_window_joins_its_app_and_new_app_goes_last() {
        let mut arr = AppArranger::default();
        arr.arrange(vec![win(2, "b"), win(1, "a")], true);
        let list = vec![win(4, "a"), win(3, "c"), win(2, "b"), win(1, "a")];
        assert_eq!(hwnds(&arr.arrange(list.clone(), true)), [vec![1, 4], vec![2], vec![3]]);
        assert_eq!(hwnds(&arr.arrange(list, false)), [[1], [4], [2], [3]]);
    }

    #[test]
    fn hidden_windows_return_to_their_place() {
        let mut arr = AppArranger::default();
        arr.arrange(vec![win(3, "c"), win(2, "b"), win(1, "a")], true);
        assert_eq!(hwnds(&arr.arrange(vec![win(3, "c")], true)), [[3]]);
        let back = arr.arrange(vec![win(1, "a"), win(3, "c"), win(2, "b")], true);
        assert_eq!(hwnds(&back), [[1], [2], [3]]);
    }

    #[test]
    fn group_is_represented_by_recent_window_and_cycles() {
        let mut arr = AppArranger::default();
        arr.arrange(vec![active(win(1, "a")), win(2, "a"), win(9, "z")], true);
        let away = arr.arrange(vec![active(win(9, "z")), win(2, "a"), win(1, "a")], true);
        let a = away.iter().find(|g| g.contains(1)).unwrap();
        assert_eq!(a.main().hwnd, 1);
        assert_eq!(a.next_window(), 1);
        let focused = arr.arrange(vec![active(win(1, "a")), win(2, "a"), win(9, "z")], true);
        let a = focused.iter().find(|g| g.contains(1)).unwrap();
        assert_eq!(a.next_window(), 2);
    }

    #[test]
    fn dragging_moves_app_and_order_survives_restart() {
        let list = || vec![win(4, "a"), win(3, "c"), win(2, "b"), win(1, "a")];
        let mut arr = AppArranger::default();
        let g = arr.arrange(list(), true); // [a, b, c]
        arr.move_group(&g[0], &g[2]);
        let g = arr.arrange(list(), true);
        assert_eq!(hwnds(&g), [vec![2], vec![3], vec![1, 4]]);
        arr.move_group(&g[2], &g[1]);
        assert_eq!(arr.order(), ["b", "a", "c"]);

        let g = arr.arrange(list(), false);
        arr.move_group(&g[1], &g[2]);
        assert_eq!(hwnds(&arr.arrange(list(), false)), [[2], [4], [1], [3]]);

        let mut next = AppArranger::default();
        next.restore(arr.order().to_vec());
        let g = next.arrange(vec![win(9, "new"), win(7, "c"), win(6, "b")], true);
        assert_eq!(hwnds(&g), [[6], [7], [9]]);
    }

    #[test]
    fn memory_is_bounded_but_keeps_open_windows() {
        let mut arr = AppArranger::default();
        for i in 0..400 {
            arr.arrange(vec![win(1000 + i, &format!("tmp{i}")), win(1, "keep")], true);
        }
        assert!(arr.app_order.len() <= MEMORY && arr.win_order.len() <= MEMORY);
        assert!(arr.recent.len() <= MEMORY);
        assert!(arr.win_order.contains(&1));
    }
}
