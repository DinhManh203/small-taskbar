//! Dữ liệu giờ địa phương và hàm định dạng đồng hồ không phụ thuộc OS.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    /// `1..=31`.
    pub day: u8,
    /// `0` = Chủ nhật, `1` = Thứ 2, ..., `6` = Thứ 7 (khớp `SYSTEMTIME::wDayOfWeek`).
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millisecond: u16,
}

impl LocalTime {
    pub fn format_time(self, show_seconds: bool) -> String {
        if show_seconds {
            format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
        } else {
            format!("{:02}:{:02}", self.hour, self.minute)
        }
    }

    pub fn format_date(self) -> String {
        let day_name = match self.weekday {
            0 => "CN",
            1 => "T2",
            2 => "T3",
            3 => "T4",
            4 => "T5",
            5 => "T6",
            6 => "T7",
            _ => "--",
        };
        format!("{day_name}, {:02}/{:02}", self.day, self.month)
    }

    pub fn format_full_date(self) -> String {
        let day_name = match self.weekday {
            0 => "Chủ nhật",
            1 => "Thứ Hai",
            2 => "Thứ Ba",
            3 => "Thứ Tư",
            4 => "Thứ Năm",
            5 => "Thứ Sáu",
            6 => "Thứ Bảy",
            _ => "Hôm nay",
        };
        format!("{day_name}, {:02}/{:02}/{}", self.day, self.month, self.year)
    }

    /// Số ngày của tháng hiện tại (`28..=31`).
    pub fn days_in_month(year: u16, month: u8) -> u8 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                let y = u32::from(year);
                if (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400) {
                    29
                } else {
                    28
                }
            }
            _ => 30,
        }
    }

    /// Thứ của ngày 1 trong tháng, quy ước `0 = Thứ 2 ..= 6 = Chủ nhật`.
    pub fn first_weekday_mon(self) -> u8 {
        let mon_based = (self.weekday + 6) % 7;
        let offset = (self.day.saturating_sub(1)) % 7;
        (mon_based + 7 - offset) % 7
    }

    /// Số mili giây cần ngủ để thức dậy đúng đầu nhịp giây (hoặc đầu phút nếu ẩn giây) tiếp theo.
    pub fn ms_until_next_tick(self, show_seconds: bool) -> u32 {
        let ms_into_sec = u32::from(self.millisecond.min(999));
        if show_seconds {
            (1_000 - ms_into_sec).max(16)
        } else {
            let secs_left = u32::from(59u8.saturating_sub(self.second.min(59)));
            (secs_left * 1_000 + (1_000 - ms_into_sec)).max(50)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_time_and_date() {
        let t = LocalTime {
            year: 2026,
            month: 12,
            day: 29,
            weekday: 2,
            hour: 9,
            minute: 5,
            second: 7,
            millisecond: 250,
        };
        assert_eq!(t.format_time(true), "09:05:07");
        assert_eq!(t.format_time(false), "09:05");
        assert_eq!(t.format_date(), "T3, 29/12");
        assert_eq!(t.format_full_date(), "Thứ Ba, 29/12/2026");
        assert_eq!(LocalTime::days_in_month(2024, 2), 29);
        assert_eq!(LocalTime::days_in_month(2026, 2), 28);
        assert_eq!(t.first_weekday_mon(), 1); // 01/12/2026 là Thứ Ba
        assert_eq!(t.ms_until_next_tick(true), 750);
        assert_eq!(t.ms_until_next_tick(false), 52_750);
    }
}
