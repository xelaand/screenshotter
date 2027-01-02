// Что лежит в папке снимков: картинки и видео, новые первыми.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub modified: SystemTime,
    pub size: u64,
    pub video: bool,
}

/// Картинки `png` и видео `mp4` прямо в папке, без подпапок; новые первыми.
pub fn list(dir: &Path) -> Vec<Entry> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<Entry> = rd
        .flatten()
        .filter_map(|f| {
            let path = f.path();
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            let video = match ext.as_str() {
                "png" => false,
                "mp4" => true,
                _ => return None,
            };
            let meta = f.metadata().ok().filter(|m| m.is_file())?;
            Some(Entry {
                modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                size: meta.len(),
                path,
                video,
            })
        })
        .collect();
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.path.cmp(&a.path)));
    out
}

/// Имя для нового снимка; существующий файл не затирает — дописывает `_2`, `_3`…
pub fn fresh_shot_path(dir: &Path, now: chrono::DateTime<chrono::Local>) -> PathBuf {
    let stem = format!("shot_{}", now.format("%Y-%m-%d_%H-%M-%S"));
    let mut path = dir.join(format!("{stem}.png"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.png"));
        n += 1;
    }
    path
}

/// Размер файла по-человечески: «512 Б», «340 КБ», «1,2 МБ».
pub fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} Б")
    } else if bytes < 1024 * 1024 {
        format!("{} КБ", bytes / 1024)
    } else {
        format!("{:.1} МБ", bytes as f64 / (1024.0 * 1024.0)).replace('.', ",")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::time::{Duration, SystemTime};

    /// Пустая временная папка под один тест.
    pub fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("shot-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(dir: &Path, name: &str, secs: u64) {
        let p = dir.join(name);
        std::fs::write(&p, b"x").unwrap();
        let f = std::fs::File::options().write(true).open(&p).unwrap();
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
    }

    #[test]
    fn list_keeps_only_png_and_mp4_newest_first() {
        let dir = tmp("list");
        put(&dir, "a.png", 100);
        put(&dir, "b.MP4", 300);
        put(&dir, "c.txt", 400);
        put(&dir, "d.png", 200);
        std::fs::create_dir(dir.join("sub")).unwrap();
        put(&dir.join("sub"), "e.png", 500);
        std::fs::create_dir(dir.join("folder.png")).unwrap();
        let got = list(&dir);
        let names: Vec<_> = got.iter().map(|e| e.path.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(names, ["b.MP4", "d.png", "a.png"]);
        assert!(got[0].video && !got[1].video);
        assert_eq!(got[0].size, 1);
    }

    #[test]
    fn list_breaks_time_ties_by_name_descending() {
        let dir = tmp("ties");
        put(&dir, "shot_1.png", 100);
        put(&dir, "shot_2.png", 100);
        let got = list(&dir);
        assert_eq!(got[0].path.file_name().unwrap(), "shot_2.png");
    }

    #[test]
    fn list_of_missing_folder_is_empty() {
        assert!(list(Path::new("/нет/такой/папки")).is_empty());
    }

    #[test]
    fn fresh_shot_path_never_points_at_existing_file() {
        let dir = tmp("fresh");
        let now = chrono::Local.with_ymd_and_hms(2027, 1, 2, 14, 3, 12).unwrap();
        assert_eq!(fresh_shot_path(&dir, now), dir.join("shot_2027-01-02_14-03-12.png"));
        std::fs::write(dir.join("shot_2027-01-02_14-03-12.png"), b"x").unwrap();
        assert_eq!(fresh_shot_path(&dir, now), dir.join("shot_2027-01-02_14-03-12_2.png"));
        std::fs::write(dir.join("shot_2027-01-02_14-03-12_2.png"), b"x").unwrap();
        assert_eq!(fresh_shot_path(&dir, now), dir.join("shot_2027-01-02_14-03-12_3.png"));
    }

    #[test]
    fn human_size_uses_russian_units() {
        assert_eq!(human_size(512), "512 Б");
        assert_eq!(human_size(348_160), "340 КБ");
        assert_eq!(human_size(1_258_291), "1,2 МБ");
    }
}
