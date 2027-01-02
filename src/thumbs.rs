// Эскизы снимков и видео: считаются в фоновом потоке, живут только в памяти.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, mpsc},
    time::SystemTime,
};

use eframe::egui;
use image::RgbaImage;

use crate::files::Entry;

/// Большая сторона эскиза в пикселях.
pub const SIDE: u32 = 256;

/// Вписывает `w`×`h` в квадрат `max`, сохраняя пропорции; мелкое не увеличивает.
pub fn fit(w: u32, h: u32, max: u32) -> (u32, u32) {
    let big = w.max(h);
    if big <= max {
        return (w.max(1), h.max(1));
    }
    let side = |v: u32| ((v as u64 * max as u64 + big as u64 / 2) / big as u64).max(1) as u32;
    (side(w), side(h))
}

/// Эскиз файла; `None` — файл не читается или у видео нет миниатюры.
pub fn load(path: &Path, video: bool) -> Option<RgbaImage> {
    let img = if video { video_thumb(path)? } else { image::open(path).ok()?.to_rgba8() };
    let (w, h) = fit(img.width(), img.height(), SIDE);
    if (w, h) == img.dimensions() {
        return Some(img);
    }
    Some(image::imageops::thumbnail(&img, w, h))
}

/// Запускает команду и ждёт её не дольше `limit`; зависшую убивает, чтобы она
/// не остановила всю очередь эскизов. `true` — команда завершилась сама и успешно.
#[cfg(target_os = "macos")]
fn run_limited(cmd: &mut std::process::Command, limit: std::time::Duration) -> bool {
    let Ok(mut child) = cmd.spawn() else { return false };
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Сбой декодера на одном файле не должен убить поток эскизов: остальные
/// файлы остались бы без эскизов до перезапуска окна.
fn guarded(load: impl FnOnce() -> Option<RgbaImage>) -> Option<RgbaImage> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(load)).ok().flatten()
}

/// Системная миниатюра видео — та же, что в Finder.
#[cfg(target_os = "macos")]
fn video_thumb(path: &Path) -> Option<RgbaImage> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "screenshotter-thumb-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).ok()?;
    run_limited(
        std::process::Command::new("qlmanage")
            .args(["-t", "-s", &SIDE.to_string(), "-o"])
            .arg(&dir)
            .arg(path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
        std::time::Duration::from_secs(10),
    );
    // qlmanage кладёт рядом `<имя файла>.png`
    let mut name = path.file_name()?.to_owned();
    name.push(".png");
    let img = image::open(dir.join(name)).ok().map(|i| i.to_rgba8());
    let _ = std::fs::remove_dir_all(&dir);
    img
}

#[cfg(windows)]
#[path = "thumbs_win.rs"]
mod win;

/// Системная миниатюра видео — та же, что в Проводнике.
#[cfg(windows)]
fn video_thumb(path: &Path) -> Option<RgbaImage> {
    win::video_thumb(path, SIDE)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn video_thumb(_: &Path) -> Option<RgbaImage> {
    None
}

/// Очередь запросов: последний запрошенный отдаётся первым — то, что человек видит
/// сейчас, важнее того, что он уже прокрутил.
pub struct Queue<K>(Vec<K>);

impl<K> Default for Queue<K> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<K: PartialEq> Queue<K> {
    /// Повторный запрос переносит ключ наверх.
    pub fn push(&mut self, k: K) {
        self.0.retain(|x| *x != k);
        self.0.push(k);
    }

    pub fn pop(&mut self) -> Option<K> {
        self.0.pop()
    }
}

/// Сколько эскизов держим в памяти (около 160 КБ каждый).
const KEEP: usize = 600;

/// `n` ключей, к которым не обращались дольше всего.
fn oldest<K>(stamps: impl Iterator<Item = (K, u64)>, n: usize) -> Vec<K> {
    let mut all: Vec<(K, u64)> = stamps.collect();
    all.sort_by_key(|(_, t)| *t);
    all.into_iter().take(n).map(|(k, _)| k).collect()
}

pub enum Thumb<'a> {
    Pending,
    Ready(&'a egui::TextureHandle),
    Failed,
}

enum State {
    Pending,
    Ready(egui::TextureHandle),
    Failed,
}

/// Файл и время его изменения: переписанный файл получает новый эскиз.
type Id = (PathBuf, SystemTime);
type Job = (Id, bool);

pub struct Thumbs {
    ctx: egui::Context,
    cache: HashMap<Id, (State, u64)>, // эскиз и когда его спрашивали в последний раз
    clock: u64,
    jobs: Arc<(Mutex<Queue<Job>>, Condvar)>,
    done: mpsc::Receiver<(Id, Option<RgbaImage>)>,
}

impl Thumbs {
    pub fn new(ctx: &egui::Context) -> Self {
        let jobs: Arc<(Mutex<Queue<Job>>, Condvar)> = Default::default();
        let (tx, done) = mpsc::channel();
        let (jobs2, ctx2) = (jobs.clone(), ctx.clone());
        std::thread::spawn(move || {
            loop {
                let (id, video) = {
                    let mut q = jobs2.0.lock().unwrap();
                    loop {
                        match q.pop() {
                            Some(job) => break job,
                            None => q = jobs2.1.wait(q).unwrap(),
                        }
                    }
                };
                let img = guarded(|| load(&id.0, video));
                if tx.send((id, img)).is_err() {
                    return; // окно закрылось
                }
                ctx2.request_repaint();
            }
        });
        Self { ctx: ctx.clone(), cache: HashMap::new(), clock: 0, jobs, done }
    }

    /// Эскиз файла; первый вызов ставит файл в очередь.
    pub fn get(&mut self, e: &Entry) -> Thumb<'_> {
        while let Ok((id, img)) = self.done.try_recv() {
            // эскиз файла, которого уже нет в папке, не нужен
            let Some(slot) = self.cache.get_mut(&id) else { continue };
            slot.0 = match img {
                Some(img) => {
                    let size = [img.width() as usize, img.height() as usize];
                    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                    let name = id.0.to_string_lossy().into_owned();
                    State::Ready(self.ctx.load_texture(name, pixels, egui::TextureOptions::LINEAR))
                }
                None => State::Failed,
            };
        }
        let id = (e.path.clone(), e.modified);
        self.clock += 1;
        if let Some(slot) = self.cache.get_mut(&id) {
            slot.1 = self.clock;
        } else {
            // при прокрутке большой папки память не растёт без конца: давно не виденное выбрасываем
            if self.cache.len() >= KEEP {
                for old in oldest(self.cache.iter().map(|(k, v)| (k.clone(), v.1)), KEEP / 4) {
                    self.cache.remove(&old);
                }
            }
            self.cache.insert(id.clone(), (State::Pending, self.clock));
            self.jobs.0.lock().unwrap().push((id.clone(), e.video));
            self.jobs.1.notify_one();
        }
        match &self.cache[&id].0 {
            State::Pending => Thumb::Pending,
            State::Ready(t) => Thumb::Ready(t),
            State::Failed => Thumb::Failed,
        }
    }

    /// Выбрасывает эскизы файлов, которых больше нет в папке.
    pub fn forget(&mut self, keep: &[Entry]) {
        let keep: std::collections::HashSet<(&Path, SystemTime)> =
            keep.iter().map(|e| (e.path.as_path(), e.modified)).collect();
        self.cache.retain(|(p, t), _| keep.contains(&(p.as_path(), *t)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::tmp;
    use image::RgbaImage;

    #[test]
    fn fit_keeps_ratio_and_never_upscales() {
        assert_eq!(fit(2880, 1800, 256), (256, 160));
        assert_eq!(fit(100, 400, 256), (64, 256));
        assert_eq!(fit(120, 80, 256), (120, 80));
        assert_eq!(fit(5000, 1, 256), (256, 1));
    }

    #[test]
    fn load_shrinks_png_to_side() {
        let path = tmp("thumb-big").join("big.png");
        RgbaImage::new(1024, 512).save(&path).unwrap();
        let t = load(&path, false).unwrap();
        assert_eq!(t.dimensions(), (256, 128));
    }

    #[test]
    fn load_of_broken_or_empty_png_is_none() {
        let dir = tmp("thumb-broken");
        let (empty, garbage) = (dir.join("empty.png"), dir.join("garbage.png"));
        std::fs::write(&empty, b"").unwrap();
        std::fs::write(&garbage, b"not a png").unwrap();
        assert!(load(&empty, false).is_none());
        assert!(load(&garbage, false).is_none());
        assert!(load(&dir.join("missing.png"), false).is_none());
    }

    #[test]
    fn queue_serves_latest_request_first() {
        let mut q = Queue::default();
        q.push('a');
        q.push('b');
        q.push('c');
        q.push('a');
        assert_eq!([q.pop(), q.pop(), q.pop(), q.pop()], [Some('a'), Some('c'), Some('b'), None]);
    }

    #[test]
    fn oldest_picks_least_recently_used() {
        assert_eq!(oldest([('a', 5), ('b', 1), ('c', 3)].into_iter(), 2), ['b', 'c']);
        assert!(oldest([('a', 5)].into_iter(), 0).is_empty());
    }

    #[test]
    fn guarded_turns_panic_into_none() {
        assert!(guarded(|| panic!("декодер упал")).is_none());
        assert!(guarded(|| Some(RgbaImage::new(1, 1))).is_some());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn run_limited_kills_command_that_hangs() {
        use std::{process::Command, time::{Duration, Instant}};
        let t = Instant::now();
        assert!(!run_limited(Command::new("sleep").arg("5"), Duration::from_millis(200)));
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(run_limited(&mut Command::new("true"), Duration::from_secs(5)));
    }
}
