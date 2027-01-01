//! Settings, and putting the app in its place the first time it runs.
use crate::SEND_FILES;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use toss::receive::save;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, w};

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Config {
    /// What the other person sees.
    pub name: String,
    pub folder: PathBuf,
    /// With Ctrl and Alt.
    pub shortcut: String,
    /// Where the circle sits: 0 is the top of the screen, 1 the bottom.
    pub height: f32,
    pub port: u16,
    pub peer: Option<SocketAddr>,
    pub peer_name: String,
    #[serde(skip)]
    pub home: PathBuf,
    #[serde(skip)]
    pub listen: Option<SocketAddr>,
    #[serde(skip)]
    pub testing: bool,
    #[serde(skip)]
    pub first: bool,
    #[serde(skip)]
    pub dark: bool,
    /// Animations are switched off in Windows.
    #[serde(skip)]
    pub calm: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            name: std::env::var("USERNAME").unwrap_or_else(|_| "Someone".into()),
            folder: downloads(),
            shortcut: "S".into(),
            height: 0.5,
            port: 48677,
            peer: None,
            peer_name: String::new(),
            home: PathBuf::new(),
            listen: None,
            testing: false,
            first: false,
            dark: false,
            calm: false,
        }
    }
}

fn downloads() -> PathBuf {
    unsafe {
        SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None)
            .ok()
            .and_then(|p| {
                let path = p.to_string().ok().map(PathBuf::from);
                CoTaskMemFree(Some(p.0 as _));
                path
            })
            .unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Downloads"))
    }
}

impl Config {
    fn load(home: &Path) -> Option<Config> {
        serde_json::from_slice(&std::fs::read(home.join("settings.json")).ok()?).ok()
    }

    /// Only what this window changes, so a name edited by hand is kept.
    pub fn save(&self) {
        let mut disk = Config::load(&self.home).unwrap_or_else(|| self.clone());
        disk.height = self.height;
        let _ = save(&self.home.join("settings.json"), &disk);
    }

    pub fn remember_peer(home: &Path, at: SocketAddr, name: &str) {
        if let Some(mut disk) = Config::load(home) {
            (disk.peer, disk.peer_name) = (Some(at), name.into());
            let _ = save(&home.join("settings.json"), &disk);
        }
    }

    /// Follows the Windows light or dark setting.
    pub fn look(&mut self) {
        let (mut light, mut size) = (1u32, 4u32);
        let mut animate = BOOL(1);
        unsafe {
            let _ = RegGetValueW(
                HKEY_CURRENT_USER, w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD, None, Some(&mut light as *mut u32 as _), Some(&mut size),
            );
            let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut animate as *mut BOOL as _), Default::default());
        }
        (self.dark, self.calm) = (light == 0, !animate.as_bool());
    }
}

const RUN: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");

pub fn starts_with_windows() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("Toss"), RRF_RT_REG_SZ, None, None, None).is_ok() }
}

pub fn start_with_windows(yes: bool) {
    unsafe {
        if yes {
            let exe = std::env::current_exe().unwrap_or_default();
            let line: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("Toss"), REG_SZ.0, Some(line.as_ptr() as _), line.len() as u32 * 2);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("Toss"));
        }
    }
}

fn running(home: &Path) -> Option<HWND> {
    unsafe { FindWindowW(w!("TossWindow"), &HSTRING::from(home)).ok() }
}

/// None when this start only had a small job, or moved into place and
/// started again from there.
pub fn begin() -> Option<Config> {
    let test_home = std::env::var_os("TOSS_HOME").map(PathBuf::from);
    let testing = test_home.is_some();
    let home = test_home.unwrap_or_else(|| PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Toss"));
    std::fs::create_dir_all(&home).ok()?;
    let log = home.join("crash.txt");
    std::panic::set_hook(Box::new(move |info| drop(std::fs::write(&log, info.to_string()))));

    let mut args = std::env::args_os().skip(1);
    let first_arg = args.next();
    let mut new_name = None;
    match first_arg.as_ref().and_then(|a| a.to_str()) {
        Some("--send") => {
            let files: Vec<PathBuf> = args.filter_map(|p| std::path::absolute(p).ok()).collect();
            let body = serde_json::to_vec(&files).ok()?;
            let data = COPYDATASTRUCT { dwData: SEND_FILES, cbData: body.len() as u32, lpData: body.as_ptr() as _ };
            unsafe { SendMessageW(running(&home)?, WM_COPYDATA, None, Some(LPARAM(&data as *const _ as isize))) };
            return None;
        }
        Some("--name") => new_name = args.next().and_then(|n| n.into_string().ok()),
        _ => {}
    }

    let exe = std::env::current_exe().ok()?;
    let place = home.join("toss.exe");
    let settings = home.join("settings.json");
    let installed = settings.exists();
    if !testing && !exe.to_string_lossy().eq_ignore_ascii_case(&place.to_string_lossy()) {
        // Run from Downloads or a USB stick: replace the older copy, if any.
        if let Some(old) = running(&home) {
            unsafe { drop(PostMessageW(Some(old), WM_CLOSE, WPARAM(0), LPARAM(0))) };
        }
        for _ in 0..50 {
            if std::fs::copy(&exe, &place).is_ok() {
                let mut next = std::process::Command::new(&place);
                if let Some(name) = new_name {
                    next.args(["--name", &name]);
                }
                let _ = next.spawn();
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        unsafe { MessageBoxW(None, w!("Toss could not copy itself into place. Please try again."), w!("Toss"), MB_ICONWARNING) };
        return None;
    }

    // Held until the program ends. A second start has nothing to do.
    unsafe {
        let key = format!("Toss-{}", blake3::hash(home.to_string_lossy().to_lowercase().as_bytes()).to_hex());
        let _held = CreateMutexW(None, false, &HSTRING::from(key)).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return None;
        }
    }

    let mut config = Config::load(&home).unwrap_or_else(|| {
        // Keep a file that cannot be read, rather than writing over it.
        let _ = std::fs::rename(&settings, home.join("settings.broken.json"));
        Config::default()
    });
    if let Some(name) = new_name.filter(|n| !n.trim().is_empty()) {
        config.name = name.trim().into();
    }
    let address = |name: &str| std::env::var(name).ok().and_then(|a| a.parse().ok());
    if testing {
        config.listen = address("TOSS_LISTEN");
        config.peer = address("TOSS_PEER");
        config.folder = home.join("Downloads");
        config.name = std::env::var("TOSS_NAME").unwrap_or(config.name);
    }
    (config.home, config.testing, config.first) = (home, testing, !installed);
    let _ = save(&settings, &config);
    if !testing && !installed {
        start_with_windows(true);
    }
    config.look();
    Some(config)
}
