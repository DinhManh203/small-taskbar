//! Đọc và xoá thông báo trong trung tâm thông báo của Windows, ở một luồng riêng.

use std::collections::HashMap;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use taskbar_core::data::Pic;
use taskbar_core::notices::{Notice, NoticeCommand, NoticeList};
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
}

impl NoticeWorker {
    /// `answer` được gọi trên luồng riêng, chỉ khi danh sách có đổi. `icon_px` là cỡ icon.
    pub fn start(icon_px: u32, answer: impl Fn(NoticeList) + Send + 'static) -> Self {
        let (queue, jobs) = channel();
        let ring = queue.clone();
        std::thread::spawn(move || {
            // SAFETY: Luồng này chỉ dùng COM/WinRT cho tới khi tiến trình kết thúc.
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let Ok(listener) = UserNotificationListener::Current() else {
                return answer(None);
            };
            let _ = listener.NotificationChanged(&TypedEventHandler::new(move |_, _| {
                let _ = ring.send(Job::Look);
                Ok(())
            }));
            let mut icons = HashMap::new();
            let mut last: Option<NoticeList> = None;
            loop {
                let list = read(&listener, icon_px, &mut icons);
                if last.as_ref() != Some(&list) {
                    answer(list.clone());
                    last = Some(list);
                }
                match jobs.recv_timeout(POLL) {
                    Ok(Job::Do(command)) => run(&listener, &command),
                    Ok(Job::Look) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Self { queue }
    }

    pub fn send(&self, command: NoticeCommand) {
        let _ = self.queue.send(Job::Do(command));
    }

    /// Đọc lại ngay, khi bảng vừa mở.
    pub fn look(&self) {
        let _ = self.queue.send(Job::Look);
    }
}

fn run(listener: &UserNotificationListener, command: &NoticeCommand) {
    let ids = match command {
        NoticeCommand::Clear => {
            let _ = listener.ClearNotifications();
            return;
        }
        NoticeCommand::Open { id, .. } => std::slice::from_ref(id),
        NoticeCommand::Remove(ids) => ids,
    };
    for id in ids {
        let _ = listener.RemoveNotification(*id);
    }
}

/// Mới nhất đứng trước.
fn read(listener: &UserNotificationListener, icon_px: u32, icons: &mut HashMap<String, Option<Pic>>) -> NoticeList {
    if listener.GetAccessStatus().ok()? == UserNotificationListenerAccessStatus::Denied {
        return None;
    }
    let found = listener.GetNotificationsAsync(NotificationKinds::Toast).ok()?.join().ok()?;
    let mut list: Vec<Notice> = found.into_iter().filter_map(|n| notice(&n, icon_px, icons).ok()).collect();
    list.sort_by_key(|n| std::cmp::Reverse((n.at, n.id)));
    Some(list)
}

fn notice(
    n: &UserNotification,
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
    let at = n.CreationTime()?.universal_time / 10_000_000 - EPOCH_GAP;
    Ok(Notice { id: n.Id()?, app, app_id, icon, title, body, at })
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
        let _worker = NoticeWorker::start(16, move |list| {
            let _ = tx.send(list);
        });
        let list = rx.recv_timeout(Duration::from_secs(5)).unwrap().expect("Windows phải cho đọc");
        for n in &list {
            let (title, body) = (n.title.chars().count(), n.body.chars().count());
            println!("{} | {} | icon {} | chữ {title}+{body} | {}s", n.app, n.app_id, n.icon.is_some(), unix_now() - n.at);
        }
    }
}
