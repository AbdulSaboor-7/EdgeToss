mod common;
use common::temp;
use edgetoss::moving::{bring_over, clear};
use edgetoss::outbox::{Item, State};
use edgetoss::receive::Arrival;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// The files exactly as 0.1.0 writes them.
fn toss(root: &Path) -> (PathBuf, PathBuf) {
    let (old, new) = (root.join("Toss"), root.join("EdgeToss"));
    fs::create_dir_all(old.join("pictures")).unwrap();
    let put = |name: &str, text: String| fs::write(old.join(name), text).unwrap();
    put("toss.exe", "program".into());
    put("crash.txt", "x".into());
    put("pictures/Picture 1.png", "png".into());
    put("settings.json", r#"{"name":"Sam","folder":"D:\\Stuff","shortcut":"X","height":0.25,"port":48677,"peer":"100.101.102.103:48677","peer_name":"Ali"}"#.into());
    put("received.json", r#"[{"id":"r1","from":"Ali","paths":["D:\\Stuff\\From Ali\\a.pdf"],"at":5,"opened":true}]"#.into());
    let picture = serde_json::to_string(&old.join("pictures/Picture 1.png")).unwrap();
    put("outbox.json", format!(r#"[{{"id":"w1","title":"a.txt","paths":["C:\\a.txt"],"state":"Waiting","at":7,"ours":false}},
        {{"id":"w2","title":"Picture 1.png","paths":[{picture}],"state":{{"Stuck":"why"}},"at":8,"ours":true}}]"#));
    (old, new)
}

fn read<T: serde::de::DeserializeOwned>(path: PathBuf) -> T {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn check(old: &Path, new: &Path) {
    assert!(!old.exists(), "the old folder is still there");
    let settings: Value = read(new.join("settings.json"));
    assert_eq!((settings["name"].as_str(), settings["folder"].as_str(), settings["height"].as_f64()), (Some("Sam"), Some("D:\\Stuff"), Some(0.25)));
    assert_eq!((settings["paired"]["id"].as_str(), settings["paired"]["name"].as_str()), (Some("at:100.101.102.103"), Some("Ali")));
    let arrivals: Vec<Arrival> = read(new.join("received.json"));
    assert!(arrivals.len() == 1 && arrivals[0].id == "r1" && arrivals[0].opened);
    let items: Vec<Item> = read(new.join("outbox.json"));
    assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["w1", "w2"]);
    assert!(items.iter().all(|i| i.to == "at:100.101.102.103" && i.to_name == "Ali"));
    assert!(items[0].state == State::Waiting && matches!(items[1].state, State::Stuck(_)));
    assert_eq!(items[1].paths, [new.join("pictures/Picture 1.png")]);
    assert_eq!(fs::read(&items[1].paths[0]).unwrap(), b"png");
}

#[test]
fn everything_comes_along() {
    let root = temp("moving");
    let (old, new) = toss(&root);
    bring_over(&old, &new).unwrap();
    check(&old, &new);
    bring_over(&old, &new).unwrap();
    check(&old, &new);
    fs::remove_dir_all(root).unwrap();
}

/// Stops at every step by making one file impossible to write or delete,
/// then lets it finish.
#[test]
fn stopping_halfway_loses_nothing() {
    for blocked in ["received.new", "pictures", "outbox.new", "settings.new"] {
        let root = temp("halfway");
        let (old, new) = toss(&root);
        fs::create_dir_all(&new).unwrap();
        // A folder where a file belongs, or the other way round.
        if blocked == "pictures" { fs::write(new.join(blocked), "").unwrap() } else { fs::create_dir(new.join(blocked)).unwrap() }
        assert!(bring_over(&old, &new).is_err(), "{blocked}");
        for name in ["toss.exe", "settings.json", "outbox.json", "received.json", "pictures/Picture 1.png"] {
            assert!(old.join(name).exists(), "{name} gone after stopping at {blocked}");
        }
        if blocked == "pictures" { fs::remove_file(new.join(blocked)).unwrap() } else { fs::remove_dir(new.join(blocked)).unwrap() }
        bring_over(&old, &new).unwrap();
        check(&old, &new);
        fs::remove_dir_all(root).unwrap();
    }
    for left in ["toss.exe", "outbox.json", "received.json", "settings.json"] {
        let root = temp("delete");
        let (old, new) = toss(&root);
        use std::os::windows::fs::OpenOptionsExt;
        // Open without sharing, as a virus scanner might: it cannot be deleted.
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(old.join(left)).unwrap();
        assert!(bring_over(&old, &new).is_err(), "{left}");
        drop(held);
        bring_over(&old, &new).unwrap();
        if left == "settings.json" {
            // By then the other files were already moved and deleted.
            assert!(!old.exists());
        }
        check(&old, &new);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_damaged_list_is_kept_and_other_files_are_never_touched() {
    let root = temp("damaged");
    let (old, new) = toss(&root);
    fs::write(old.join("outbox.json"), "{ half").unwrap();
    bring_over(&old, &new).unwrap();
    assert_eq!(fs::read(new.join("outbox.damaged.json")).unwrap(), b"{ half");
    assert_eq!(read::<Vec<Arrival>>(new.join("received.json")).len(), 1);
    assert_eq!(read::<Value>(new.join("settings.json"))["paired"]["name"], "Ali");

    fs::write(new.join("my own notes.txt"), "keep").unwrap();
    clear(&new).unwrap();
    assert_eq!(fs::read_dir(&new).unwrap().count(), 1);
    fs::remove_dir_all(root).unwrap();
}
