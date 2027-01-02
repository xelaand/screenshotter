use std::{fs, path::PathBuf};

// Настройки — текстовый файл из строк `ключ=значение`.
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

/// Папка для снимков и видео: из настроек, иначе «Изображения/Screenshots».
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

/// Флажок (микрофон `mic`, звук системы `sys`); по умолчанию включён.
pub fn flag(key: &str) -> bool {
    get(key).as_deref() != Some("0")
}

pub fn set_flag(key: &str, on: bool) {
    set(key, if on { "1" } else { "0" });
}

/// Вид просмотрщика: эскизы (по умолчанию) или список.
pub fn view_grid() -> bool {
    get("view").as_deref() != Some("list")
}

pub fn set_view_grid(on: bool) {
    set("view", if on { "grid" } else { "list" });
}
