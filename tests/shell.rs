use std::path::PathBuf;
use edgetoss::shell;
use windows::Win32::System::Ole::OleInitialize;

#[test]
fn files_survive_a_drag() {
    unsafe { OleInitialize(None).unwrap() };
    let root = std::env::temp_dir().join(format!("edgetoss-shell-{}", std::process::id()));
    std::fs::create_dir_all(root.join("فولڈر")).unwrap();
    std::fs::write(root.join("a b.txt"), "x").unwrap();
    let paths: Vec<PathBuf> = vec![root.join("a b.txt"), root.join("فولڈر")];
    let data = shell::data_object(&paths).unwrap();
    assert!(shell::has_files(&data));
    let same = |p: &PathBuf| std::fs::canonicalize(p).unwrap();
    assert_eq!(shell::files_in(&data).iter().map(same).collect::<Vec<_>>(), paths.iter().map(same).collect::<Vec<_>>());
    assert!(shell::free_space(&root).unwrap() > 0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_copied_picture_becomes_a_file() {
    let mut dib = vec![0u8; 40 + 12 + 16];
    dib[0] = 40;
    dib[14] = 32;
    dib[16] = 3;
    let bmp = shell::bmp(&dib);
    assert_eq!(&bmp[..2], b"BM");
    assert_eq!(bmp.len(), dib.len() + 14);
    assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 14 + 40 + 12);
}

#[test]
fn reads_the_desktop_selection() {
    unsafe { OleInitialize(None).unwrap() };
    println!("{} selected on the desktop", shell::desktop_selection().unwrap().len());
}
