//! Settings, and putting the app in its place: installing, updating, coming
//! from Toss 0.1.0, and removing it again.
use crate::SEND_FILES;
use edgetoss::moving;
use edgetoss::pairing::Paired;
use edgetoss::receive::save;
use serde::{Deserialize, Serialize};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, w};

pub const CLASS: PCWSTR = w!("EdgeTossWindow");
const OLD_CLASS: PCWSTR = w!("TossWindow");
const PROGRAM: &str = "edgetoss.exe";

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
    pub paired: Option<Paired>,
    #[serde(skip)]
    pub home: PathBuf,
    /// A pretend network and folders, for tests. Holds `tailnet.json`.
    #[serde(skip)]
    pub test: Option<PathBuf>,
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
            paired: None,
            home: PathBuf::new(),
            test: None,
            dark: false,
            calm: false,
        }
    }
}

fn downloads() -> PathBuf {
    if let Some(test) = test() {
        return test.join("Downloads");
    }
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

fn test() -> Option<PathBuf> {
    std::env::var_os("EDGETOSS_TEST").map(PathBuf::from)
}

impl Config {
    fn load(home: &Path) -> Option<Config> {
        serde_json::from_slice(&std::fs::read(home.join("settings.json")).ok()?).ok()
    }

    /// Changes one thing on disk, so a name edited by hand is kept.
    pub fn change(home: &Path, change: impl FnOnce(&mut Config)) {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock();
        if let Some(mut disk) = Config::load(home) {
            change(&mut disk);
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

/// The list of programs Windows starts when you sign in.
struct Startup(HSTRING);

impl Startup {
    fn list() -> Startup {
        Startup(match test() {
            Some(root) => format!(r"Software\EdgeTossTest\{}", root.file_name().unwrap_or_default().to_string_lossy()).into(),
            None => r"Software\Microsoft\Windows\CurrentVersion\Run".into(),
        })
    }

    fn has(&self, name: PCWSTR) -> bool {
        unsafe { RegGetValueW(HKEY_CURRENT_USER, &self.0, name, RRF_RT_REG_SZ, None, None, None).is_ok() }
    }

    fn add(&self, name: PCWSTR, program: &Path) {
        let line: Vec<u16> = format!("\"{}\"", program.display()).encode_utf16().chain([0]).collect();
        let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &self.0, name, REG_SZ.0, Some(line.as_ptr() as _), line.len() as u32 * 2) };
    }

    fn remove(&self, name: PCWSTR) {
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &self.0, name) };
    }
}

pub fn starts_with_windows() -> bool {
    Startup::list().has(w!("EdgeToss"))
}

pub fn start_with_windows(yes: bool, home: &Path) {
    if yes { Startup::list().add(w!("EdgeToss"), &home.join(PROGRAM)) } else { Startup::list().remove(w!("EdgeToss")) }
}

fn running(class: PCWSTR, home: &Path) -> Option<HWND> {
    unsafe { FindWindowW(class, &HSTRING::from(home)).ok() }
}

/// Closes a running copy and waits until it is really gone.
fn stop(class: PCWSTR, home: &Path) -> bool {
    let Some(window) = running(class, home) else { return true };
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, id) else { return running(class, home).is_none() };
        let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        let gone = WaitForSingleObject(process, 15_000) == WAIT_OBJECT_0;
        let _ = CloseHandle(process);
        gone
    }
}

fn patiently(mut job: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    // A virus scanner can hold a file for a moment.
    for _ in 0..20 {
        if job().is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    job()
}

fn complain(text: PCWSTR) {
    unsafe { MessageBoxW(None, text, w!("EdgeToss"), MB_ICONWARNING) };
}

/// Starts the removal from a separate program, because this one is in use.
pub fn uninstall(home: &Path) {
    let _ = std::process::Command::new(home.join(PROGRAM)).arg("--uninstall").spawn();
}

/// Removes the program, its settings and its lists. Never received files.
fn remove(home: &Path) {
    if !stop(CLASS, home) {
        return complain(w!("EdgeToss is still busy. Quit it first, then uninstall again."));
    }
    Startup::list().remove(w!("EdgeToss"));
    let _ = patiently(|| moving::clear(home));
    // A program cannot delete itself, so Windows does it a moment later.
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let _ = std::process::Command::new(format!(r"{windows}\System32\cmd.exe"))
        .raw_arg(format!(
            "/d /c (for /l %i in (1,1,20) do @if exist {PROGRAM} (del /q {PROGRAM} 2>nul & ping -n 2 127.0.0.1 >nul)) & cd .. & rmdir EdgeToss"
        ))
        .current_dir(home)
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn();
}

/// None when this start only had a small job, or moved into place and
/// started again from there.
pub fn begin() -> Option<Config> {
    let test = test();
    let local = match &test {
        Some(root) => root.join("local"),
        None => PathBuf::from(std::env::var_os("LOCALAPPDATA")?),
    };
    let (home, old) = (local.join("EdgeToss"), local.join("Toss"));
    let place = home.join(PROGRAM);
    let exe = std::env::current_exe().ok()?;

    let mut args = std::env::args_os().skip(1);
    let first_arg = args.next();
    let mut new_name = None;
    match first_arg.as_ref().and_then(|a| a.to_str()) {
        Some("--send") => {
            let files: Vec<PathBuf> = args.filter_map(|p| std::path::absolute(p).ok()).collect();
            let body = serde_json::to_vec(&files).ok()?;
            let data = COPYDATASTRUCT { dwData: SEND_FILES, cbData: body.len() as u32, lpData: body.as_ptr() as _ };
            unsafe { SendMessageW(running(CLASS, &home)?, WM_COPYDATA, None, Some(LPARAM(&data as *const _ as isize))) };
            return None;
        }
        Some("--uninstall") => {
            if home.is_dir() {
                remove(&home);
            }
            return None;
        }
        Some("--name") => new_name = args.next().and_then(|n| n.into_string().ok()),
        _ => {}
    }

    std::fs::create_dir_all(&home).ok()?;
    let log = home.join("crash.txt");
    std::panic::set_hook(Box::new(move |info| drop(std::fs::write(&log, info.to_string()))));

    // The same folder can be written in several ways, so compare the real ones.
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    if real(&place).is_none() || real(&exe) != real(&place) {
        // Run from Downloads or a USB stick: replace the older copy, if any.
        if !stop(CLASS, &home) || !stop(OLD_CLASS, &old) {
            complain(w!("An older copy is still running. Quit it first, then start EdgeToss again."));
            return None;
        }
        // Copied under another name first, so there is always a whole program.
        let fresh = home.join("edgetoss.new");
        if patiently(|| std::fs::copy(&exe, &fresh).map(drop)).is_err() || patiently(|| std::fs::rename(&fresh, &place)).is_err() {
            complain(w!("EdgeToss could not copy itself into place. Please try again."));
            return None;
        }
        let mut next = std::process::Command::new(&place);
        if let Some(name) = new_name {
            next.args(["--name", &name]);
        }
        let _ = next.spawn();
        return None;
    }

    // Held until the program ends. A second start has nothing to do.
    unsafe {
        let key = format!("EdgeToss-{}", blake3::hash(home.to_string_lossy().to_lowercase().as_bytes()).to_hex());
        let _held = CreateMutexW(None, false, &HSTRING::from(key)).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return None;
        }
    }

    let settings = home.join("settings.json");
    let startup = Startup::list();
    let new_here = !settings.exists() && !old.join("settings.json").exists();
    // Before anything old is removed, so one of the two always starts. Whoever
    // had switched this off in Toss keeps it off.
    if startup.has(w!("Toss")) || new_here {
        startup.add(w!("EdgeToss"), &place);
    }
    if old.is_dir() {
        if !stop(OLD_CLASS, &old) {
            complain(w!("Toss is still running. Quit it first, then start EdgeToss again."));
            return None;
        }
        // If something is in the way it is tried again at the next start.
        let _ = patiently(|| moving::bring_over(&old, &home));
    }
    startup.remove(w!("Toss"));

    let mut config = Config::load(&home).unwrap_or_else(|| {
        // Keep a file that cannot be read, rather than writing over it.
        let _ = std::fs::rename(&settings, home.join("settings.broken.json"));
        Config::default()
    });
    if let Some(name) = new_name.filter(|n| !n.trim().is_empty()) {
        config.name = name.trim().into();
    }
    (config.home, config.test) = (home, test);
    let _ = save(&settings, &config);
    config.look();
    Some(config)
}
