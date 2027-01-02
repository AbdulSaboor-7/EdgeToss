//! Files going in and out of Windows: selection, clipboard, drag and open.
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, PCWSTR, Result, w};

fn dropped(files: HDROP) -> Vec<PathBuf> {
    unsafe {
        (0..DragQueryFileW(files, u32::MAX, None))
            .map(|n| {
                let mut name = vec![0; DragQueryFileW(files, n, None) as usize + 1];
                let length = DragQueryFileW(files, n, Some(&mut name)) as usize;
                PathBuf::from(std::ffi::OsString::from_wide(&name[..length]))
            })
            .collect()
    }
}

fn files_format() -> FORMATETC {
    FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}

pub fn has_files(data: &IDataObject) -> bool {
    unsafe { data.QueryGetData(&files_format()) == S_OK }
}

pub fn files_in(data: &IDataObject) -> Vec<PathBuf> {
    unsafe {
        let Ok(mut medium) = data.GetData(&files_format()) else { return vec![] };
        let files = dropped(HDROP(medium.u.hGlobal.0));
        ReleaseStgMedium(&mut medium);
        files
    }
}

fn class_of(window: HWND) -> String {
    let mut name = [0; 64];
    let length = unsafe { GetClassNameW(window, &mut name) } as usize;
    String::from_utf16_lossy(&name[..length])
}

/// What is selected in the File Explorer window or desktop in front.
/// None when something else is in front.
pub fn selected() -> Option<Vec<PathBuf>> {
    unsafe {
        let front = GetForegroundWindow();
        let desktop = match class_of(front).as_str() {
            "CabinetWClass" => false,
            "Progman" | "WorkerW" => true,
            _ => return None,
        };
        Some(selection(front, desktop).unwrap_or_default())
    }
}

/// What is selected on the desktop.
pub fn desktop_selection() -> Result<Vec<PathBuf>> {
    unsafe { selection(HWND::default(), true) }
}

unsafe fn selection(front: HWND, desktop: bool) -> Result<Vec<PathBuf>> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        let browser = |found: IDispatch| -> Result<IShellBrowser> {
            found.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)
        };
        if desktop {
            let (nowhere, mut handle) = (VARIANT::default(), 0);
            let found = windows.FindWindowSW(&nowhere, &nowhere, SWC_DESKTOP, &mut handle, SWFO_NEEDDISPATCH)?;
            return picked(&browser(found)?);
        }
        // Every tab is listed with the same window: the tab in front is the
        // first one of its kind inside that window.
        let tab = FindWindowExW(Some(front), None, w!("ShellTabWindowClass"), None).unwrap_or_default();
        for n in 0..windows.Count()? {
            let Ok(found) = windows.Item(&VARIANT::from(n)) else { continue };
            let Ok(at) = found.cast::<IWebBrowserApp>().and_then(|b| b.HWND()) else { continue };
            if at.0 != front.0 as isize {
                continue;
            }
            let Ok(browser) = browser(found) else { continue };
            if tab.is_invalid() || browser.GetWindow().is_ok_and(|w| w == tab) {
                return picked(&browser);
            }
        }
        Ok(vec![])
    }
}

unsafe fn picked(browser: &IShellBrowser) -> Result<Vec<PathBuf>> {
    unsafe {
        let view: IFolderView2 = browser.QueryActiveShellView()?.cast()?;
        let items = match view.GetSelection(false) {
            // One of the ways Windows says that nothing is selected.
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => return Ok(vec![]),
            items => items?,
        };
        let mut paths = vec![];
        for n in 0..items.GetCount()? {
            if let Ok(name) = items.GetItemAt(n)?.GetDisplayName(SIGDN_FILESYSPATH) {
                paths.push(PathBuf::from(std::ffi::OsString::from_wide(name.as_wide())));
                CoTaskMemFree(Some(name.0 as _));
            }
        }
        Ok(paths)
    }
}

pub enum Copied {
    Files(Vec<PathBuf>),
    /// A screenshot or copied picture, now a file in `folder`.
    Picture(PathBuf),
    Nothing,
}

pub fn copied(window: HWND, folder: &Path) -> Copied {
    unsafe {
        if OpenClipboard(Some(window)).is_err() {
            return Copied::Nothing;
        }
        let result = read_clipboard(folder);
        let _ = CloseClipboard();
        result
    }
}

unsafe fn read_clipboard(folder: &Path) -> Copied {
    unsafe {
        if let Ok(files) = GetClipboardData(CF_HDROP.0 as u32) {
            return Copied::Files(dropped(HDROP(files.0)));
        }
        let bytes = |format: u32| {
            let data = HGLOBAL(GetClipboardData(format).ok()?.0);
            let size = GlobalSize(data);
            let start = GlobalLock(data);
            if start.is_null() {
                return None;
            }
            let copy = std::slice::from_raw_parts(start as *const u8, size).to_vec();
            let _ = GlobalUnlock(data);
            Some(copy)
        };
        let (data, kind) = if let Some(png) = bytes(RegisterClipboardFormatW(w!("PNG"))) {
            (png, "png")
        } else if let Some(dib) = bytes(CF_DIB.0 as u32).filter(|d| d.len() > 40) {
            (bmp(&dib), "bmp")
        } else {
            return Copied::Nothing;
        };
        let _ = std::fs::create_dir_all(folder);
        let path = folder.join(format!("Picture {}.{kind}", &crate::outbox::new_id()[..6]));
        match std::fs::write(&path, data) {
            Ok(()) => Copied::Picture(path),
            Err(_) => Copied::Nothing,
        }
    }
}

/// A copied picture is a BMP file without its first 14 bytes.
pub fn bmp(dib: &[u8]) -> Vec<u8> {
    let int = |at: usize| u32::from_le_bytes(dib[at..at + 4].try_into().unwrap());
    let (header, bits, compression, used) = (int(0), int(12) >> 16, int(16), int(32));
    let colors = if used == 0 && bits <= 8 { 1 << bits } else { used };
    let masks = if header == 40 && compression == 3 { 12 } else { 0 };
    let mut out = b"BM".to_vec();
    out.extend((dib.len() as u32 + 14).to_le_bytes());
    out.extend([0; 4]);
    out.extend((14 + header + masks + colors * 4).to_le_bytes());
    out.extend(dib);
    out
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Opens exactly this file or folder. Given only a name, Windows may run
/// "Photos.exe" when asked for the folder "Photos" beside it.
pub fn open(path: &Path) -> bool {
    let item = Ids::of(&[path.to_path_buf()]);
    let Some(id) = item.0.first() else { return false };
    let mut what = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_IDLIST,
        lpVerb: w!("open"),
        nShow: SW_SHOWNORMAL.0,
        lpIDList: *id as _,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut what).is_ok() }
}

/// What `open` would open.
pub fn exact(path: &Path) -> Option<PathBuf> {
    let item = Ids::of(&[path.to_path_buf()]);
    let mut name = [0; 260];
    unsafe { SHGetPathFromIDListW(*item.0.first()?, &mut name).as_bool() }.then(|| {
        let length = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        PathBuf::from(std::ffi::OsString::from_wide(&name[..length]))
    })
}

struct Ids(Vec<*mut ITEMIDLIST>);

impl Ids {
    fn of(paths: &[PathBuf]) -> Ids {
        Ids(paths
            .iter()
            .filter_map(|p| unsafe {
                let mut id = std::ptr::null_mut();
                SHParseDisplayName(PCWSTR(wide(p).as_ptr()), None, &mut id, 0, None).ok().map(|_| id)
            })
            .collect())
    }
    fn all(&self) -> Vec<*const ITEMIDLIST> {
        self.0.iter().map(|p| *p as *const _).collect()
    }
}

impl Drop for Ids {
    fn drop(&mut self) {
        self.0.iter().for_each(|p| unsafe { CoTaskMemFree(Some(*p as _)) });
    }
}

/// Opens the folder with these files marked.
pub fn reveal(paths: &[PathBuf]) -> bool {
    let Some(folder) = paths.first().and_then(|p| p.parent()) else { return false };
    let (folder, files) = (Ids::of(&[folder.to_path_buf()]), Ids::of(paths));
    if folder.0.is_empty() || files.0.is_empty() {
        return false;
    }
    unsafe { SHOpenFolderAndSelectItems(folder.0[0], Some(&files.all()), 0).is_ok() }
}

pub fn data_object(paths: &[PathBuf]) -> Result<IDataObject> {
    let files = Ids::of(paths);
    unsafe { SHCreateShellItemArrayFromIDLists(&files.all())?.BindToHandler(None, &BHID_DataObject) }
}

/// Drags files out of our window, into a folder, WhatsApp or anything else.
pub fn drag_out(window: HWND, paths: &[PathBuf]) {
    if let Ok(data) = data_object(paths) {
        let _ = unsafe { SHDoDragDrop(Some(window), &data, None, DROPEFFECT_COPY) };
    }
}

pub fn free_space(path: &Path) -> Option<u64> {
    let mut free = 0;
    unsafe {
        windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&HSTRING::from(path), Some(&mut free), None, None).ok()?;
    }
    Some(free)
}

/// A game, film or presentation fills the screen: stay out of the way.
pub fn full_screen(screen: &RECT) -> bool {
    unsafe {
        let front = GetForegroundWindow();
        let mut area = RECT::default();
        if matches!(class_of(front).as_str(), "Progman" | "WorkerW" | "") || GetWindowRect(front, &mut area).is_err() {
            return false;
        }
        area.left <= screen.left && area.top <= screen.top && area.right >= screen.right && area.bottom >= screen.bottom
            && GetWindowLongW(front, GWL_STYLE) as u32 & WS_CAPTION.0 != WS_CAPTION.0
    }
}
