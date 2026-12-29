//! Nhóm cửa sổ đang chia nhau màn hình (Snap Layouts). Windows không cho đọc nhóm của nó, chỉ cho biết
//! từng cửa sổ có đang được ghim vào ô nào không, nên ta tự ghép nhóm lúc cửa sổ vừa được xếp vào chỗ.

use crate::data::{SnapSpot, WindowEntry};

/// Viền vô hình của các cửa sổ cạnh nhau chồng lên nhau chừng này điểm ảnh, kể cả ở màn hình 200%.
const EDGE: i32 = 32;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapGroup {
    pub members: Vec<(isize, SnapSpot)>,
}

impl SnapGroup {
    pub fn contains(&self, hwnd: isize) -> bool {
        self.members.iter().any(|m| m.0 == hwnd)
    }

    fn accepts(&self, spot: SnapSpot) -> bool {
        self.members.iter().all(|m| m.1.monitor == spot.monitor && !m.1.overlaps(spot))
    }
}

impl SnapSpot {
    fn overlaps(self, o: Self) -> bool {
        let shared = |a: i32, al: i32, b: i32, bl: i32| (a + al).min(b + bl) - a.max(b);
        shared(self.x, self.w, o.x, o.w) > EDGE && shared(self.y, self.h, o.y, o.h) > EDGE
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapTracker {
    pub groups: Vec<SnapGroup>,
    /// Ô gần nhất của từng cửa sổ, kể cả khi đang thu nhỏ.
    known: Vec<(isize, SnapSpot)>,
    /// Cửa sổ còn sống nhưng đang ở desktop ảo khác nên không có trong danh sách.
    away: Vec<isize>,
}

impl SnapTracker {
    /// Các cửa sổ cần biết còn sống hay không khi chúng vắng mặt trong danh sách.
    pub fn tracked(&self) -> impl Iterator<Item = isize> + '_ {
        self.known.iter().map(|k| k.0)
    }

    pub fn set_away(&mut self, away: Vec<isize>) {
        self.away = away;
    }

    /// `windows` theo z-order (trên cùng trước). Trả về `true` nếu các nhóm có đổi.
    pub fn update(&mut self, windows: &[WindowEntry]) -> bool {
        let before = self.groups.clone();
        let live = |hwnd: isize| windows.iter().find(|w| w.hwnd == hwnd);
        let away = |hwnd: isize| self.away.contains(&hwnd) && live(hwnd).is_none();
        // Cửa sổ thu nhỏ vẫn thuộc nhóm; đóng, phóng to hay kéo ra khỏi ô thì nhóm tan.
        self.groups.retain_mut(|g| {
            let moved: Option<Vec<_>> = g
                .members
                .iter()
                .map(|&(hwnd, spot)| {
                    if away(hwnd) {
                        return Some((hwnd, spot));
                    }
                    let w = live(hwnd)?;
                    Some((hwnd, w.snap.or(w.minimized.then_some(spot))?))
                })
                .collect();
            let Some(moved) = moved else {
                return false;
            };
            let mut fresh = SnapGroup::default();
            for (hwnd, spot) in moved {
                if !fresh.accepts(spot) {
                    return false;
                }
                fresh.members.push((hwnd, spot));
            }
            *g = fresh;
            true
        });

        // Chỉ cửa sổ vừa vào ô mới lập nhóm: đưa một cửa sổ cũ lên trước không được xáo trộn các nhóm.
        let snapped: Vec<(isize, SnapSpot)> = windows.iter().filter_map(|w| Some((w.hwnd, w.snap?))).collect();
        for &(hwnd, spot) in snapped.iter().rev().filter(|s| !self.known.contains(s)) {
            let mut group = SnapGroup { members: vec![(hwnd, spot)] };
            for &(other, at) in &snapped {
                if group.accepts(at) {
                    group.members.push((other, at));
                }
            }
            if group.members.len() > 1 {
                self.groups.retain(|g| !group.members.iter().any(|m| g.contains(m.0)));
                self.groups.push(group);
            }
        }
        self.known.retain(|k| away(k.0) || live(k.0).is_some_and(|w| w.snap.is_none() && w.minimized));
        self.known.extend(snapped);
        // Thứ tự trái sang phải, trên xuống dưới để không phụ thuộc cửa sổ nào vào ô trước.
        for g in &mut self.groups {
            g.members.sort_by_key(|&(hwnd, s)| (s.x, s.y, hwnd));
        }
        self.groups != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(hwnd: isize, snap: Option<(i32, i32, i32, i32)>) -> WindowEntry {
        WindowEntry {
            hwnd,
            title: hwnd.to_string(),
            app_id: hwnd.to_string(),
            icon: None,
            active: false,
            minimized: false,
            snap: snap.map(|(x, y, w, h)| SnapSpot { monitor: 1, x, y, w, h }),
        }
    }

    const LEFT: Option<(i32, i32, i32, i32)> = Some((-7, 0, 974, 1037));
    const RIGHT: Option<(i32, i32, i32, i32)> = Some((953, 0, 974, 1037));

    fn ids(t: &SnapTracker) -> Vec<Vec<isize>> {
        t.groups.iter().map(|g| g.members.iter().map(|m| m.0).collect()).collect()
    }

    #[test]
    fn groups_windows_as_they_are_snapped() {
        let mut t = SnapTracker::default();
        assert!(!t.update(&[win(1, LEFT), win(2, None)]));
        assert!(t.update(&[win(2, RIGHT), win(1, LEFT)]));
        assert_eq!(ids(&t), [[1, 2]]);
        // Chia ô phải làm hai: ba cửa sổ một nhóm.
        let top = Some((953, 0, 974, 520));
        let bottom = Some((953, 513, 974, 524));
        assert!(t.update(&[win(3, bottom), win(2, top), win(1, LEFT)]));
        assert_eq!(ids(&t), [[1, 2, 3]]);
        assert!(t.update(&[win(3, bottom), win(2, top), win(1, None)]));
        assert!(ids(&t).is_empty());
    }

    #[test]
    fn older_groups_survive_focus_changes_and_minimize() {
        let mut t = SnapTracker::default();
        t.update(&[win(2, RIGHT), win(1, LEFT)]);
        t.update(&[win(3, LEFT), win(4, RIGHT), win(2, RIGHT), win(1, LEFT)]);
        // 3 và 4 vào ô cùng lúc, đè lên nhóm cũ.
        assert_eq!(ids(&t), [[1, 2], [3, 4]]);
        // Đưa cửa sổ 1 lên trước: nằm cạnh 4 nhưng không thành nhóm mới.
        assert!(!t.update(&[win(1, LEFT), win(3, LEFT), win(4, RIGHT), win(2, RIGHT)]));
        // Thu nhỏ rồi mở lại vẫn là nhóm cũ.
        let small = WindowEntry { minimized: true, ..win(1, None) };
        assert!(!t.update(&[win(3, LEFT), win(4, RIGHT), win(2, RIGHT), small]));
        assert!(!t.update(&[win(1, LEFT), win(3, LEFT), win(4, RIGHT), win(2, RIGHT)]));
        // Đóng một cửa sổ thì chỉ nhóm của nó tan.
        assert!(t.update(&[win(1, LEFT), win(3, LEFT), win(4, RIGHT)]));
        assert_eq!(ids(&t), [[3, 4]]);
    }

    #[test]
    fn groups_survive_a_visit_to_another_desktop() {
        let mut t = SnapTracker::default();
        t.update(&[win(2, RIGHT), win(1, LEFT)]);
        let mut away: Vec<isize> = t.tracked().collect();
        away.sort();
        assert_eq!(away, [1, 2]);
        t.set_away(away);
        assert!(!t.update(&[win(3, None)]));
        t.set_away(Vec::new());
        assert!(!t.update(&[win(2, RIGHT), win(1, LEFT)]));
        assert_eq!(ids(&t), [[1, 2]]);
        // Đóng khi đang ở desktop khác thì nhóm vẫn tan.
        t.set_away(vec![1]);
        assert!(t.update(&[]));
        assert!(ids(&t).is_empty());
    }

    #[test]
    fn monitors_do_not_mix() {
        let mut t = SnapTracker::default();
        let mut far = win(2, RIGHT);
        far.snap.as_mut().unwrap().monitor = 2;
        assert!(!t.update(&[far, win(1, LEFT)]));
    }
}
