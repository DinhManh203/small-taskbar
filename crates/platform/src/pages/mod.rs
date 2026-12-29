//! Đọc và điều khiển phần sau mũi tên của bảng nhanh: Wi-Fi, Bluetooth, trợ năng, nguồn, âm thanh.
//! Mọi việc chạy ở một luồng riêng vì Windows có thể trả lời chậm.

mod access;
mod bluetooth;
mod power;
mod sound;
mod wifi;

use std::sync::mpsc::{Sender, channel};

use taskbar_core::pages::{PageCommand, PageData, PageRow, QuickPage, squash};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

/// Kết quả của một việc: lỗi là câu ngắn để hiện ngay trên dòng đó.
type Outcome = Result<(), &'static str>;

pub struct PageWorker {
    queue: Sender<(QuickPage, PageCommand)>,
}

impl PageWorker {
    /// `answer` được gọi trên luồng riêng của bộ xử lý.
    pub fn start(answer: impl Fn(PageData) + Send + 'static) -> Self {
        let (queue, jobs) = channel();
        std::thread::spawn(move || {
            // SAFETY: Luồng này chỉ dùng COM/WinRT cho tới khi tiến trình kết thúc.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            while let Ok(first) = jobs.recv() {
                let batch = std::iter::once(first).chain(jobs.try_iter()).collect();
                for (page, command) in squash(batch) {
                    // Kéo thanh trượt không cần đọc lại cả trang; lần đọc định kỳ sẽ cập nhật.
                    let quiet = matches!(command, PageCommand::Level(..));
                    let answered = command != PageCommand::Load;
                    let failed = run(page, command);
                    if !quiet {
                        answer(PageData { page, rows: rows(page), failed, answered });
                    }
                }
            }
        });
        Self { queue }
    }

    pub fn send(&self, page: QuickPage, command: PageCommand) {
        let _ = self.queue.send((page, command));
    }
}

fn rows(page: QuickPage) -> Vec<PageRow> {
    match page {
        QuickPage::Wifi => wifi::rows(),
        QuickPage::Bluetooth => bluetooth::rows(),
        QuickPage::Access => access::rows(),
        QuickPage::Power => power::rows(),
        QuickPage::Sound => sound::rows(),
    }
}

fn run(page: QuickPage, command: PageCommand) -> Option<(String, String)> {
    let (id, outcome) = match (page, command) {
        (QuickPage::Wifi, PageCommand::Load) => {
            wifi::scan();
            return None;
        }
        (QuickPage::Wifi, PageCommand::Link { id, on, password }) => {
            let outcome = if on { wifi::connect(&id, password.as_deref()) } else { wifi::disconnect() };
            (id, outcome)
        }
        (QuickPage::Bluetooth, PageCommand::Link { id, on, .. }) => {
            let outcome = bluetooth::link(&id, on);
            (id, outcome)
        }
        (QuickPage::Access, PageCommand::Switch(id, on)) => {
            let outcome = access::switch(&id, on);
            (id, outcome)
        }
        (QuickPage::Power, PageCommand::Pick(id)) => {
            let outcome = power::pick(&id);
            (id, outcome)
        }
        (QuickPage::Sound, PageCommand::Pick(id)) => {
            let outcome = sound::pick(&id);
            (id, outcome)
        }
        (QuickPage::Sound, PageCommand::Level(id, percent)) => {
            sound::set_level(&id, percent);
            return None;
        }
        _ => return None,
    };
    outcome.err().map(|why| (id, why.to_string()))
}

/// Chờ tới khi `done` đúng, tối đa `seconds` giây.
fn wait_until(seconds: u64, mut done: impl FnMut() -> bool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < seconds {
        std::thread::sleep(std::time::Duration::from_millis(400));
        if done() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use taskbar_core::pages::RowKind;

    /// Chỉ đọc: `cargo test -p taskbar-platform reads_all_pages -- --ignored --nocapture`.
    #[test]
    #[ignore = "phụ thuộc phần cứng của máy"]
    fn reads_all_pages() {
        // SAFETY: Luồng test riêng.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        for page in [QuickPage::Wifi, QuickPage::Bluetooth, QuickPage::Access, QuickPage::Power, QuickPage::Sound] {
            let start = std::time::Instant::now();
            let list = rows(page);
            println!("== {page:?}: {} dòng, {:?}", list.len(), start.elapsed());
            for (i, row) in list.iter().enumerate() {
                // Không in tên mạng Wi-Fi quanh máy.
                let title = if page == QuickPage::Wifi { format!("mạng {i}") } else { row.title.clone() };
                println!("  {title} | {} | {:?}", row.detail, row.kind);
            }
        }
    }

    /// Đặt lại đúng thứ đang dùng nên không đổi gì trên máy.
    #[test]
    #[ignore = "phụ thuộc phần cứng của máy"]
    fn picking_the_current_choice_changes_nothing() {
        // SAFETY: Luồng test riêng.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        println!("{:?}", crate::quick::snapshot());
        for page in [QuickPage::Sound, QuickPage::Power] {
            let chosen = || rows(page).into_iter().find(|r| r.kind == RowKind::Choice { on: true }).map(|r| r.id);
            let before = chosen().expect("phải có một mục đang chọn");
            assert_eq!(run(page, PageCommand::Pick(before.clone())), None);
            assert_eq!(chosen(), Some(before));
        }
        assert!(run(QuickPage::Sound, PageCommand::Pick("khong-co".into())).is_some());
    }
}
