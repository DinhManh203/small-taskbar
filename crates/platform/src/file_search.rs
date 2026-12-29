//! Tìm tệp và thư mục trong kho chỉ mục của Windows, cùng nguồn với ô tìm kiếm gốc. Chỉ đọc trên máy.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::mem::{offset_of, size_of};
use std::path::Path;
use std::sync::mpsc::{Sender, channel};

use taskbar_core::data::Pic;
use taskbar_core::start::{Kind, StartApp};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Search::{
    DBACCESSOR_ROWDATA, DBBINDING, DBMEMOWNER_CLIENTOWNED, DBPART_STATUS, DBPART_VALUE, DBTYPE_WSTR, HACCESSOR,
    IAccessor, ICommandText, IDBCreateCommand, IDBCreateSession, IDBInitialize, IDataInitialize, IRowset,
    MSDAINITIALIZE,
};
use windows::core::{GUID, HSTRING, Interface, Result, w};

use crate::icons;
use crate::start_apps::is_app_shortcut;

/// Phương ngữ lệnh mặc định của OLE DB (`DBGUID_DEFAULT`).
const DIALECT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);
const MAX_ROWS: usize = 40;
/// Khớp theo nội dung chỉ để bù khi ít tệp khớp tên.
const ENOUGH: usize = 6;

/// Một dòng kết quả do kho chỉ mục ghi thẳng vào.
#[repr(C)]
struct Row {
    url_status: u32,
    type_status: u32,
    url: [u16; 1024],
    kind: [u16; 64],
}

fn text(raw: &[u16]) -> String {
    let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    String::from_utf16_lossy(&raw[..len])
}

fn connect() -> Result<IDBCreateCommand> {
    // SAFETY: Luồng tìm đã khởi tạo COM; các con trỏ ra nằm trên stack.
    unsafe {
        let init: IDataInitialize = CoCreateInstance(&MSDAINITIALIZE, None, CLSCTX_INPROC_SERVER)?;
        let mut source = None;
        init.GetDataSource(
            None,
            CLSCTX_INPROC_SERVER.0,
            w!("provider=Search.CollatorDSO.1;Extended Properties=\"Application=Windows\""),
            &IDBInitialize::IID,
            &mut source,
        )?;
        let source: IDBInitialize = source.ok_or_else(windows::core::Error::empty)?.cast()?;
        source.Initialize()?;
        source.cast::<IDBCreateSession>()?.CreateSession(None, &IDBCreateCommand::IID)?.cast()
    }
}

/// Đường dẫn và có phải thư mục không của các mục thoả `filter`.
fn query(session: &IDBCreateCommand, filter: &str) -> Result<Vec<(String, bool)>> {
    let sql = HSTRING::from(format!(
        "SELECT TOP {MAX_ROWS} System.ItemUrl, System.ItemType FROM SystemIndex WHERE SCOPE='file:' AND {filter}"
    ));
    let bind = |ordinal, value, status, bytes| DBBINDING {
        iOrdinal: ordinal,
        obValue: value,
        obStatus: status,
        dwPart: (DBPART_VALUE.0 | DBPART_STATUS.0) as u32,
        dwMemOwner: DBMEMOWNER_CLIENTOWNED.0 as u32,
        cbMaxLen: bytes,
        wType: DBTYPE_WSTR.0 as u16,
        ..Default::default()
    };
    let bindings = [
        bind(1, offset_of!(Row, url), offset_of!(Row, url_status), size_of::<[u16; 1024]>()),
        bind(2, offset_of!(Row, kind), offset_of!(Row, type_status), size_of::<[u16; 64]>()),
    ];
    let mut out = Vec::new();
    // SAFETY: Các offset và độ dài khớp `Row`; mỗi dòng và accessor đều được trả lại.
    unsafe {
        let command: ICommandText = session.CreateCommand(None, &ICommandText::IID)?.cast()?;
        command.SetCommandText(&DIALECT, &sql)?;
        let mut rows = None;
        command.Execute(None, &IRowset::IID, None, None, Some(&mut rows))?;
        let rows: IRowset = rows.ok_or_else(windows::core::Error::empty)?.cast()?;
        let accessor: IAccessor = rows.cast()?;
        let mut handle = HACCESSOR::default();
        accessor.CreateAccessor(DBACCESSOR_ROWDATA.0 as u32, bindings.len(), bindings.as_ptr(), size_of::<Row>(), &mut handle, None)?;
        while out.len() < MAX_ROWS {
            let mut got = 0;
            let mut row = 0usize;
            if rows.GetNextRows(0, 0, &mut got, &mut [&raw mut row]).is_err() || got == 0 {
                break;
            }
            let mut data = Row { url_status: 1, type_status: 1, url: [0; 1024], kind: [0; 64] };
            let read = rows.GetData(row, handle, (&raw mut data).cast());
            let _ = rows.ReleaseRows(1, &row, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut());
            // Trạng thái khác 0 là trống hoặc bị cắt: bỏ dòng có đường dẫn không đủ.
            if read.is_ok() && data.url_status == 0 {
                out.push((text(&data.url), data.type_status == 0 && text(&data.kind) == "Directory"));
            }
        }
        let _ = accessor.ReleaseAccessor(handle, None);
    }
    Ok(out)
}

/// Điều kiện khớp tên và điều kiện khớp nội dung. Chỉ chữ và số vào được câu truy vấn.
fn filters(typed: &str) -> Option<(String, Option<String>)> {
    let words: Vec<&str> = typed.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let longest = words.iter().map(|w| w.chars().count()).max()?;
    let all = words.iter().map(|w| format!("\"{w}*\"")).collect::<Vec<_>>().join(" AND ");
    let mut name = format!("CONTAINS(System.FileName,'{all}')");
    if longest > 2 {
        let inside = words.iter().map(|w| format!("System.FileName LIKE '%{w}%'")).collect::<Vec<_>>().join(" AND ");
        name = format!("({name} OR ({inside}))");
    }
    let content = (longest > 2).then(|| format!("CONTAINS(*,'{all}') ORDER BY System.Search.Rank DESC"));
    Some((format!("{name} ORDER BY System.DateModified DESC"), content))
}

fn path_of(url: &str) -> Option<String> {
    let path = url.strip_prefix("file:")?.trim_start_matches("///").replace('/', r"\");
    Path::new(&path).exists().then_some(path)
}

type Icons = (Option<Pic>, Option<Pic>);
const MAX_ICONS: usize = 256;

#[derive(Default)]
struct Searcher {
    session: RefCell<Option<IDBCreateCommand>>,
    /// Icon theo đuôi tệp; chương trình, lối tắt và thư mục có icon riêng nên nhớ theo đường dẫn.
    icons: RefCell<HashMap<String, Icons>>,
    /// Cỡ của các icon đang nhớ; đổi tỉ lệ màn hình thì phải lấy lại.
    sizes: Cell<(u32, u32)>,
}

impl Searcher {
    fn run(&self, filter: &str) -> Vec<(String, bool)> {
        // Dịch vụ chỉ mục có thể vừa khởi động lại: nối lại một lần.
        for _ in 0..2 {
            let mut session = self.session.borrow_mut();
            if session.is_none() {
                *session = connect().ok();
            }
            match session.as_ref().map(|s| query(s, filter)) {
                Some(Ok(list)) => return list,
                Some(Err(_)) => *session = None,
                None => return Vec::new(),
            }
        }
        Vec::new()
    }

    fn icons_for(&self, path: &str, folder: bool, sizes: (u32, u32)) -> Icons {
        let ext = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let key = match ext.as_str() {
            _ if folder => path.to_lowercase(),
            "exe" | "lnk" | "url" | "ico" | "msc" => path.to_lowercase(),
            _ => ext,
        };
        let mut known = self.icons.borrow_mut();
        if self.sizes.replace(sizes) != sizes || known.len() >= MAX_ICONS {
            known.clear();
        }
        if let Some(icons) = known.get(&key) {
            return icons.clone();
        }
        let icons = icons::path_icon_pair(path, sizes);
        if icons.0.is_some() {
            known.insert(key, icons.clone());
        }
        icons
    }

    fn find(&self, typed: &str, sizes: (u32, u32)) -> Vec<StartApp> {
        let Some((name, content)) = filters(typed) else {
            return Vec::new();
        };
        let mut found = self.run(&name);
        if found.len() < ENOUGH
            && let Some(content) = content
        {
            for hit in self.run(&content) {
                if !found.contains(&hit) {
                    found.push(hit);
                }
            }
        }
        let items = found.into_iter().filter_map(|(url, folder)| {
            let path = path_of(&url)?;
            if is_app_shortcut(&path) {
                return None;
            }
            let name = Path::new(&path).file_name()?.to_str()?;
            let name = name.strip_suffix(".lnk").or(name.strip_suffix(".url")).unwrap_or(name).to_owned();
            let (icon, big_icon) = self.icons_for(&path, folder, sizes);
            let kind = if folder { Kind::Folder } else { Kind::File };
            Some(StartApp { name, kind, target: Some(path.clone()), path, icon, big_icon, ..Default::default() })
        });
        items.collect()
    }
}

/// Luồng tìm tệp: chỉ tìm cho đoạn gõ mới nhất, đoạn đến trong lúc bận thì bỏ các đoạn cũ.
pub struct FileSearch {
    queue: Sender<(String, (u32, u32))>,
}

impl FileSearch {
    pub fn start(publish: impl Fn(String, Vec<StartApp>) + Send + 'static) -> Self {
        let (queue, wanted) = channel::<(String, (u32, u32))>();
        std::thread::spawn(move || {
            // SAFETY: Luồng này sống tới khi thanh thoát nên không cần `CoUninitialize`.
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let searcher = Searcher::default();
            while let Ok(first) = wanted.recv() {
                let (typed, sizes) = wanted.try_iter().last().unwrap_or(first);
                let items = searcher.find(&typed, sizes);
                publish(typed, items);
            }
        });
        Self { queue }
    }

    /// `sizes` là cỡ icon trong danh sách và trong khung chi tiết.
    pub fn find(&self, typed: &str, sizes: (u32, u32)) {
        let _ = self.queue.send((typed.to_owned(), sizes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_words_reach_the_query() {
        let (name, content) = filters("báo cáo' OR 1=1 --\"").unwrap();
        assert!(name.starts_with(r#"(CONTAINS(System.FileName,'"báo*" AND "cáo*" AND "OR*" AND "1*" AND "1*"') OR ("#));
        assert!(content.is_some());
        assert!(filters(" -- '%").is_none());
        assert_eq!(filters("ab").unwrap().1, None);
    }

    /// Chạy tay: `cargo test -p taskbar-platform ranks_real_results -- --ignored --nocapture`.
    #[test]
    #[ignore = "tìm trên ứng dụng và tệp thật của máy"]
    fn ranks_real_results() {
        let mut state = taskbar_core::start::StartState::default();
        let latest = RefCell::new(Vec::new());
        crate::start_apps::scan_start_apps(false, (24, 48), |apps| *latest.borrow_mut() = apps);
        state.set_apps(latest.take());
        // SAFETY: Luồng test kết thúc ngay sau đó.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let searcher = Searcher::default();
        for typed in ["unikey", "uni", "chorme", "bluetooth", "hinh nen", "am thanh", "cmd", "note", "bao cao", "qwxzj"] {
            state.reset_open(true);
            typed.chars().for_each(|c| state.push_char(c));
            assert!(state.set_found(typed, searcher.find(typed, (24, 48))));
            println!("== {typed}");
            for group in &state.groups {
                let names = state.hits[group.start..group.start + group.len].iter().filter_map(|&i| state.item(i));
                println!("  {}: {:?}", group.title, names.map(|a| a.name.as_str()).collect::<Vec<_>>());
            }
        }
    }

    /// Chạy tay: `cargo test -p taskbar-platform finds_real_files -- --ignored --nocapture`. Chỉ in số lượng.
    #[test]
    #[ignore = "đọc kho chỉ mục thật của máy"]
    fn finds_real_files() {
        // SAFETY: Luồng test kết thúc ngay sau đó.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let searcher = Searcher::default();
        for typed in ["bao cao", "báo cáo", "hop", "task", "taskbar", "t"] {
            let start = std::time::Instant::now();
            let list = searcher.find(typed, (24, 48));
            let folders = list.iter().filter(|a| a.kind == Kind::Folder).count();
            let bare = list.iter().filter(|a| a.icon.is_none()).count();
            println!("{typed}: {} mục, {folders} thư mục, {bare} thiếu icon, {:?}", list.len(), start.elapsed());
        }
        assert!(connect().and_then(|s| query(&s, "System.ItemType='Directory'")).unwrap().iter().all(|r| r.1));
    }
}
