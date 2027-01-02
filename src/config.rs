use std::{fs, path::PathBuf};

// Settings are a text file of `key=value` lines.
fn file() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_default()
        .join("screenshotter")
        .join("config.txt")
}

fn get(key: &str) -> Option<String> {
    let text = fs::read_to_string(file()).ok()?;
    text.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn set(key: &str, val: &str) {
    let f = file();
    let old = fs::read_to_string(&f).unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|l| l.split_once('=').is_some_and(|(k, _)| k != key))
        .map(str::to_string)
        .collect();
    lines.push(format!("{key}={val}"));
    let _ = fs::create_dir_all(f.parent().unwrap());
    let _ = fs::write(f, lines.join("\n"));
}

/// Folder for screenshots and videos: from the settings, otherwise "Pictures/Screenshots".
pub fn folder() -> PathBuf {
    get("folder").map(PathBuf::from).unwrap_or_else(|| {
        dirs::picture_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default()
            .join("Screenshots")
    })
}

pub fn set_folder(p: &std::path::Path) {
    set("folder", &p.to_string_lossy());
}

/// A flag (microphone `mic`, system sound `sys`); on by default.
pub fn flag(key: &str) -> bool {
    get(key).as_deref() != Some("0")
}

pub fn set_flag(key: &str, on: bool) {
    set(key, if on { "1" } else { "0" });
}

/// Interface language chosen in the tray menu: `ru` or `en`; none while it follows the system.
pub fn lang() -> Option<String> {
    get("lang")
}

pub fn set_lang(tag: &str) {
    set("lang", tag);
}

/// Viewer mode: thumbnails (default) or list.
pub fn view_grid() -> bool {
    get("view").as_deref() != Some("list")
}

pub fn set_view_grid(on: bool) {
    set("view", if on { "grid" } else { "list" });
}
