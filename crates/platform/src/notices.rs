//! Đọc và xoá thông báo trong trung tâm thông báo của Windows, ở một luồng riêng.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use taskbar_core::data::Pic;
use taskbar_core::notices::{Notice, NoticeCommand, NoticeList, Removing};
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use crate::icons;

/// Ứng dụng không đóng gói thường không nhận được sự kiện của Windows nên phải tự xem lại.
const POLL: Duration = Duration::from_secs(4);
/// Giây giữa mốc 1601 của Windows và mốc 1970 của Unix.
const EPOCH_GAP: i64 = 11_644_473_600;

enum Job {
    Look,
    Do(NoticeCommand),
}

pub struct NoticeWorker {
    queue: Sender<Job>,
    sent: Cell<u64>,
}

/// Danh sách vừa đọc và số lệnh xoá đã làm trước khi đọc.
pub struct Answer {
    pub list: NoticeList,
    done: u64,
}

impl NoticeWorker {
    /// `answer` được gọi trên luồng riêng, chỉ khi danh sách có đổi hoặc vừa làm xong một lệnh. `icon_px`
    /// là cỡ icon.
    pub fn start(icon_px: u32, answer: impl Fn(Answer) + Send + 'static) -> Self {
        let (queue, jobs) = channel();
        let ring = queue.clone();
        std::thread::spawn(move || {
            // SAFETY: Luồng này chỉ dùng COM/WinRT cho tới khi tiến trình kết thúc.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let Ok(listener) = UserNotificationListener::Current() else {
                return answer(Answer { list: None, done: 0 });
            };
            let _ = listener.NotificationChanged(&TypedEventHandler::new(move |_, _| {
                let _ = ring.send(Job::Look);
                Ok(())
            }));
            let mut reader = Reader { listener, icon_px, icons: HashMap::new(), known: HashMap::new() };
            let mut removing = Removing::default();
            let mut seen = Vec::new();
            let mut last: Option<NoticeList> = None;
            let mut done = 0;
            loop {
                let list = reader.read().map(|all| {
                    seen = all;
                    removing.filter(&seen)
                });
                if last.as_ref() != Some(&list) {
                    answer(Answer { list: list.clone(), done });
                    last = Some(list);
                }
                let mut next = match jobs.recv_timeout(POLL) {
                    Ok(job) => Some(job),
                    Err(RecvTimeoutError::Timeout) => {
                        reader.remove(&removing.overdue());
                        None
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                // Bấm xoá liên tiếp thì làm hết rồi mới đọc lại một lần.
                while let Some(job) = next {
                    match job {
                        Job::Look => reader.stale(),
                        Job::Do(command) => {
                            removing.add(&command, &seen);
                            reader.run(&command);
                            done += 1;
                            last = None;
                        }
                    }
                    next = jobs.try_recv().ok();
                }
            }
        });
        Self { queue, sent: Cell::new(0) }
    }

    pub fn send(&self, command: NoticeCommand) {
        self.sent.set(self.sent.get() + 1);
        let _ = self.queue.send(Job::Do(command));
    }

    /// `answer` đã tính tới mọi lệnh xoá đã gửi; nếu chưa thì bỏ qua, danh sách đúng sẽ tới ngay sau.
    pub fn is_current(&self, answer: &Answer) -> bool {
        answer.done == self.sent.get()
    }

    /// Đọc lại ngay, khi bảng vừa mở.
    pub fn look(&self) {
        let _ = self.queue.send(Job::Look);
    }
}

struct Reader {
    listener: UserNotificationListener,
    icon_px: u32,
    icons: HashMap<String, Option<Pic>>,
    /// Thông báo đã phân tích, theo mã và lúc gửi: phân tích lại từng cái tốn khoảng 7 ms.
    known: HashMap<(u32, i64), Notice>,
}

impl Reader {
    fn run(&self, command: &NoticeCommand) {
        match command {
            NoticeCommand::Clear => {
                let _ = self.listener.ClearNotifications();
            }
            NoticeCommand::Open { id, .. } => self.remove(&[*id]),
            NoticeCommand::Remove(ids) => self.remove(ids),
        }
    }

    fn remove(&self, ids: &[u32]) {
        for id in ids {
            let _ = self.listener.RemoveNotification(*id);
        }
    }

    /// Phân tích lại tất cả ở lần đọc sau, vì ứng dụng có thể sửa nội dung thông báo cũ.
    fn stale(&mut self) {
        self.known.clear();
    }

    /// Mới nhất đứng trước.
    fn read(&mut self) -> NoticeList {
        if self.listener.GetAccessStatus().ok()? == UserNotificationListenerAccessStatus::Denied {
            return None;
        }
        let found = self.listener.GetNotificationsAsync(NotificationKinds::Toast).ok()?.join().ok()?;
        let mut old = std::mem::take(&mut self.known);
        for n in found {
            let Ok(key) = key(&n) else {
                continue;
            };
            let parsed = old.remove(&key).or_else(|| notice(&n, key, self.icon_px, &mut self.icons).ok());
            self.known.extend(parsed.map(|n| (key, n)));
        }
        let mut list: Vec<Notice> = self.known.values().cloned().collect();
        list.sort_by_key(|n| std::cmp::Reverse((n.at, n.id)));
        Some(list)
    }
}

/// Mã và lúc gửi (giây Unix).
fn key(n: &UserNotification) -> windows::core::Result<(u32, i64)> {
    Ok((n.Id()?, n.CreationTime()?.universal_time / 10_000_000 - EPOCH_GAP))
}

fn notice(
    n: &UserNotification,
    (id, at): (u32, i64),
    icon_px: u32,
    icons: &mut HashMap<String, Option<Pic>>,
) -> windows::core::Result<Notice> {
    let binding = n.Notification()?.Visual()?.GetBinding(&KnownNotificationBindings::ToastGeneric()?)?;
    let mut texts = binding
        .GetTextElements()?
        .into_iter()
        .filter_map(|t| t.Text().ok())
        .map(|t| t.to_string_lossy().split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| !t.is_empty());
    let title = texts.next().unwrap_or_default();
    let body = texts.collect::<Vec<_>>().join(" · ");
    let info = n.AppInfo().ok();
    let app = info.as_ref().and_then(|i| i.DisplayInfo().ok()?.DisplayName().ok()).unwrap_or_default().to_string_lossy();
    let app_id = info.and_then(|i| i.AppUserModelId().ok()).unwrap_or_default().to_string_lossy();
    let icon = if app_id.is_empty() {
        None
    } else {
        let load = || icons::path_icon_pair(&format!(r"shell:AppsFolder\{app_id}"), (icon_px, icon_px)).0;
        icons.entry(app_id.clone()).or_insert_with(load).clone()
    };
    Ok(Notice { id, app, app_id, icon, title, body, at })
}

#[cfg(test)]
mod tests {
    use super::*;
    use taskbar_core::notices::unix_now;

    /// Chỉ đọc và không in nội dung: `cargo test -p taskbar-platform reads_notices -- --ignored --nocapture`.
    #[test]
    #[ignore = "phụ thuộc thông báo đang có trên máy"]
    fn reads_notices() {
        let (tx, rx) = channel();
        let _worker = NoticeWorker::start(16, move |answer| {
            let _ = tx.send(answer.list);
        });
        let list = rx.recv_timeout(Duration::from_secs(5)).unwrap().expect("Windows phải cho đọc");
        for n in &list {
            let (title, body) = (n.title.chars().count(), n.body.chars().count());
            println!("{} | {} | icon {} | chữ {title}+{body} | {}s", n.app, n.app_id, n.icon.is_some(), unix_now() - n.at);
        }
    }

    /// Chỉ xoá thông báo PowerShell gửi trong lúc thử; gửi sẵn vài cái rồi mới chạy.
    #[test]
    #[ignore = "cần thông báo thử của PowerShell đang có trên máy"]
    fn removed_notices_do_not_come_back() {
        let (tx, rx) = channel();
        let worker = NoticeWorker::start(16, move |answer| {
            let _ = tx.send(answer);
        });
        let first = rx.recv_timeout(Duration::from_secs(5)).unwrap().list.expect("Windows phải cho đọc");
        let mine: Vec<u32> = first.iter().filter(|n| n.app_id.contains("powershell.exe")).map(|n| n.id).collect();
        assert!(mine.len() > 2);
        let mut gone = Vec::new();
        for id in &mine {
            worker.send(NoticeCommand::Remove(vec![*id]));
            gone.push(*id);
            std::thread::sleep(Duration::from_millis(120));
            for answer in rx.try_iter().filter(|a| worker.is_current(a)) {
                assert!(answer.list.unwrap().iter().all(|n| !gone.contains(&n.id)));
            }
        }
        std::thread::sleep(POLL * 2);
        let late: Vec<Answer> = rx.try_iter().collect();
        assert!(late.iter().all(|a| a.list.as_ref().unwrap().iter().all(|n| !gone.contains(&n.id))));
        println!("đã xoá {}, còn lại {}", gone.len(), first.len() - gone.len());
    }
}
