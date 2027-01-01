//! Brings everything over from Toss 0.1.0. It can stop anywhere: nothing old
//! is deleted before the new copy is on disk, and doing it twice changes
//! nothing.
use crate::outbox::Item;
use crate::receive::{Arrival, save};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::Path;

/// None when there is no such file. One that cannot be understood is set
/// aside in `new`, so the rest can still come along.
fn load<T: DeserializeOwned>(path: &Path, new: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(value) => Ok(Some(value)),
            Err(_) => {
                let name = path.file_stem().unwrap_or_default().to_string_lossy();
                fs::write(new.join(format!("{name}.damaged.json")), bytes)?;
                Ok(None)
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Puts what is only in `old` before what is already in `new`.
fn merge<T>(old: Vec<T>, new: Vec<T>, id: impl Fn(&T) -> &str) -> Vec<T> {
    let mut all: Vec<T> = old.into_iter().filter(|o| !new.iter().any(|n| id(n) == id(o))).collect();
    all.extend(new);
    all
}

pub fn bring_over(old: &Path, new: &Path) -> io::Result<()> {
    if !old.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(new)?;
    let settings: Option<Value> = load(&old.join("settings.json"), new)?;
    // 0.1.0 wrote "100.101.102.103:48677" and the name that laptop gave.
    let text = |key: &str| settings.as_ref().and_then(|s| s[key].as_str()).unwrap_or_default().to_string();
    let address = text("peer").rsplit_once(':').map(|(ip, _)| ip.to_string());
    let (id, name) = (address.map(|ip| format!("at:{ip}")).unwrap_or_default(), text("peer_name"));

    if let Some(arrivals) = load::<Vec<Arrival>>(&old.join("received.json"), new)? {
        let kept = load(&new.join("received.json"), new)?.unwrap_or_default();
        save(&new.join("received.json"), &merge(arrivals, kept, |a| &a.id))?;
    }
    let pictures = old.join("pictures");
    if pictures.is_dir() {
        fs::create_dir_all(new.join("pictures"))?;
        for picture in fs::read_dir(&pictures)? {
            let picture = picture?;
            fs::copy(picture.path(), new.join("pictures").join(picture.file_name()))?;
        }
    }
    if let Some(mut items) = load::<Vec<Item>>(&old.join("outbox.json"), new)? {
        for item in &mut items {
            (item.to, item.to_name) = (id.clone(), name.clone());
            for path in &mut item.paths {
                if let Ok(rest) = path.strip_prefix(&pictures) {
                    *path = new.join("pictures").join(rest);
                }
            }
        }
        let kept = load(&new.join("outbox.json"), new)?.unwrap_or_default();
        save(&new.join("outbox.json"), &merge(items, kept, |i| &i.id))?;
    }
    if let (Some(Value::Object(mut settings)), false) = (settings, new.join("settings.json").exists()) {
        settings.remove("peer");
        settings.remove("peer_name");
        if !id.is_empty() {
            settings.insert("paired".into(), json!({ "id": id, "name": name, "machine": "" }));
        }
        save(&new.join("settings.json"), &settings)?;
    }

    // Everything is safe in its new place. The program goes first, so it
    // cannot be started again without its data.
    gone(fs::remove_file(old.join("toss.exe")))?;
    clear(old)
}

/// Deletes only files we made ourselves, then the folder if nothing is left.
pub fn clear(home: &Path) -> io::Result<()> {
    let names = [
        "outbox.json", "outbox.new", "received.json", "received.new", "settings.json", "settings.new", "settings.broken.json",
        "crash.txt", "settings.damaged.json", "outbox.damaged.json", "received.damaged.json",
    ];
    for name in names {
        gone(fs::remove_file(home.join(name)))?;
    }
    if let Ok(pictures) = fs::read_dir(home.join("pictures")) {
        for picture in pictures.flatten() {
            gone(fs::remove_file(picture.path()))?;
        }
        let _ = fs::remove_dir(home.join("pictures"));
    }
    let _ = fs::remove_dir(home);
    Ok(())
}

fn gone(result: io::Result<()>) -> io::Result<()> {
    result.or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
}
