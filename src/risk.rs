//! Files that can run something. They are never opened with a click, and they
//! carry the mark Windows uses for files that came from elsewhere.
use std::io;
use std::path::Path;
use windows::Win32::UI::Shell::AssocIsDangerous;
use windows::core::HSTRING;

/// Windows has its own list. These are missing from it, or only there on some
/// versions.
const RUNS: &str = " exe com scr pif cpl msi msp mst msu msix msixbundle appx appxbundle appinstaller jar jnlp dll ocx sys drv \
    bat cmd ps1 psm1 psd1 ps1xml psc1 cdxml vbs vbe js jse ws wsf wsc wsh hta sct reg inf py pyw pyc pyz pyzw sh pl rb php ahk au3 \
    lnk url scf website library-ms search-ms searchconnector-ms settingcontent-ms appref-ms application xbap rdp wsb chm hlp msc \
    ppkg appcontent-ms shb shs msh mshxml ps2 vb prg fxp ksh csh ins isp printerexport webpnp msstyles \
    diagcab diagpkg gadget theme themepack deskthemepack xll wll iqy oqy dqy rqy slk udl vsix mdb mde accde ade adp \
    iso img vhd vhdx udf ";

/// Safe to click, but what is inside may not be.
const HOLDS: &str = " zip zipx rar 7z tar gz tgz bz2 tbz tbz2 xz txz zst cab arj lzh lha ace wim vmdk \
    docm dotm xlsm xltm xlsb xlam pptm potm ppam ppsm sldm doc dot wbk xls xlt xla xlm xlw ppt pot pps ppa accdb one onepkg ";

fn ending(path: &Path) -> Option<String> {
    path.extension().map(|e| e.to_string_lossy().to_lowercase())
}

fn listed(list: &str, ending: &str) -> bool {
    !ending.contains(' ') && list.contains(&format!(" {ending} "))
}

/// A program, script, installer, shortcut or anything else that acts when
/// it is opened.
pub fn runs(path: &Path) -> bool {
    if path.is_dir() {
        // A folder called "x.{number}" opens a part of Windows instead.
        return path.file_name().is_some_and(|n| n.to_string_lossy().contains(".{"));
    }
    ending(path).is_some_and(|e| listed(RUNS, &e) || unsafe { AssocIsDangerous(&HSTRING::from(format!(".{e}"))) }.as_bool())
}

pub fn needs_mark(path: &Path) -> bool {
    runs(path) || ending(path).is_some_and(|e| listed(HOLDS, &e))
}

/// Says "this came from elsewhere", so Windows warns before running it. Fails
/// on disks that cannot store it, such as most USB sticks.
pub fn mark(path: &Path) -> io::Result<()> {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n")
}
