// What is in the screenshots folder: images and videos, newest first.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::lang::t;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub modified: SystemTime,
    pub size: u64,
    pub video: bool,
}

/// `png` images and `mp4` videos directly in the folder, without subfolders; newest first.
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

/// Writes the screenshot as a new file `shot_<time>.png` in `dir` (the folder is created).
/// Does not overwrite an existing file: if the name is taken, it appends `_2`, `_3`…
/// The file is created with overwriting forbidden, so two saves within the same second
/// (from the crosshair overlay and from the viewer) get different names.
pub fn save_png(
    img: &image::RgbaImage,
    dir: &Path,
    now: chrono::DateTime<chrono::Local>,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    let stem = format!("shot_{}", now.format("%Y-%m-%d_%H-%M-%S"));
    let mut n = 1;
    let (path, file) = loop {
        let name = if n == 1 { format!("{stem}.png") } else { format!("{stem}_{n}.png") };
        let path = dir.join(name);
        match std::fs::File::options().write(true).create_new(true).open(&path) {
            Ok(file) => break (path, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e.into()),
        }
    };
    img.write_to(&mut std::io::BufWriter::new(file), image::ImageFormat::Png)?;
    Ok(path)
}

/// Human-readable file size: "512 B", "340 KB", "1.2 MB"; in Russian "1,2 МБ".
pub fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} {}", t("Б", "B"))
    } else if bytes < 1024 * 1024 {
        format!("{} {}", bytes / 1024, t("КБ", "KB"))
    } else {
        format!("{:.1} {}", bytes as f64 / (1024.0 * 1024.0), t("МБ", "MB")).replace('.', t(",", "."))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::TimeZone;
    use std::time::{Duration, SystemTime};

    /// An empty temporary folder for a single test.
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
    fn save_png_never_reuses_existing_name() {
        let dir = tmp("fresh").join("new-folder"); // the folder does not exist yet, so it gets created
        let now = chrono::Local.with_ymd_and_hms(2027, 1, 2, 14, 3, 12).unwrap();
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]));
        let names: Vec<_> = (0..3).map(|_| save_png(&img, &dir, now).unwrap()).collect();
        assert_eq!(names[0], dir.join("shot_2027-01-02_14-03-12.png"));
        assert_eq!(names[1], dir.join("shot_2027-01-02_14-03-12_2.png"));
        assert_eq!(names[2], dir.join("shot_2027-01-02_14-03-12_3.png"));
        assert_eq!(image::open(&names[0]).unwrap().to_rgba8(), img);
    }

    #[test]
    fn human_size_uses_russian_units() {
        assert_eq!(human_size(512), "512 Б");
        assert_eq!(human_size(348_160), "340 КБ");
        assert_eq!(human_size(1_258_291), "1,2 МБ");
    }
}
