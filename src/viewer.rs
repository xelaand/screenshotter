// Просмотрщик папки снимков: список, эскизы, одно изображение.

use std::{
    borrow::Cow,
    error::Error,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eframe::egui::{self, Align, Color32, Key, Layout, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::{
    config,
    files::{self, Entry},
    thumbs::{Thumb, Thumbs},
};

const CELL: egui::Vec2 = vec2(176.0, 150.0); // ячейка сетки эскизов
const ROW: f32 = 44.0; // строка списка
const TILE: Color32 = Color32::from_gray(40); // плитка на месте эскиза, которого нет

/// Папка, которую показываем. `SHOT_TEST_DIR` подменяет её для самопроверки.
fn folder() -> PathBuf {
    std::env::var_os("SHOT_TEST_DIR").map(PathBuf::from).unwrap_or_else(config::folder)
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Screenshotter")
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([480.0, 320.0]),
        event_loop_builder: regular_app(),
        ..Default::default()
    };
    eframe::run_native("screenshotter", opts, Box::new(|cc| Ok(Box::new(Viewer::new(cc)))))?;
    Ok(())
}

/// На macOS программа помечена как живущая без Dock; просмотрщик — обычное окно
/// со значком в Dock, пока открыт.
fn regular_app() -> Option<eframe::EventLoopBuilderHook> {
    #[cfg(target_os = "macos")]
    return Some(Box::new(|b| {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        b.with_activation_policy(ActivationPolicy::Regular)
            .with_activate_ignoring_other_apps(true);
    }));
    #[cfg(not(target_os = "macos"))]
    None
}

/// Движение выделения стрелками в сетке из `cols` столбцов (в списке `cols = 1`).
fn step(sel: Option<usize>, len: usize, cols: usize, key: Key) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let Some(i) = sel else { return Some(0) };
    let (last, cols) = (len - 1, cols.max(1));
    Some(match key {
        Key::ArrowLeft => i.saturating_sub(1),
        Key::ArrowRight => (i + 1).min(last),
        Key::ArrowUp if i >= cols => i - cols,
        Key::ArrowDown if i + cols <= last => i + cols,
        // из предпоследнего ряда под пустое место — на последний файл
        Key::ArrowDown if i / cols < last / cols => last,
        _ => i,
    })
}

/// После перечитывания папки выделение остаётся на том же файле.
fn reselect(old: Option<&Path>, entries: &[Entry]) -> Option<usize> {
    let old = old?;
    entries.iter().position(|e| e.path == old)
}

fn set_clipboard_image(img: &image::RgbaImage) -> Result<(), Box<dyn Error>> {
    arboard::Clipboard::new()?.set_image(arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: Cow::Borrowed(img.as_raw()),
    })?;
    Ok(())
}

fn copy_image(path: &Path) -> Result<(), Box<dyn Error>> {
    set_clipboard_image(&image::open(path)?.to_rgba8())
}

fn copy_path(path: &Path) -> Result<(), Box<dyn Error>> {
    arboard::Clipboard::new()?.set_text(path.to_string_lossy())?;
    Ok(())
}

/// Открывает файл программой по умолчанию (видео — системным проигрывателем).
fn open_in_system(path: &Path) -> std::io::Result<()> {
    let opener = if cfg!(windows) { "explorer" } else { "open" };
    std::process::Command::new(opener).arg(path).spawn().map(drop)
}

/// Путь для показа: домашняя папка сокращена до `~`.
fn short(path: &Path) -> String {
    match dirs::home_dir().and_then(|h| path.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) => Path::new("~").join(rest).to_string_lossy().into_owned(),
        None => path.to_string_lossy().into_owned(),
    }
}

fn name(e: &Entry) -> String {
    e.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Эскиз, вписанный в `area`; у видео поверх — значок ▶.
fn paint_thumb(p: &egui::Painter, area: Rect, thumb: Thumb<'_>, video: bool) {
    match thumb {
        Thumb::Ready(t) => {
            let size = t.size_vec2();
            let k = (area.width() / size.x).min(area.height() / size.y).min(1.0);
            let rect = Rect::from_center_size(area.center(), size * k);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            p.image(t.id(), rect, uv, Color32::WHITE);
            p.rect_stroke(rect, 0, Stroke::new(1.0, Color32::from_gray(90)), StrokeKind::Outside);
        }
        Thumb::Pending | Thumb::Failed => {
            p.rect_filled(area, 4, TILE);
        }
    }
    if video {
        let c = area.center();
        let r = (area.height() * 0.28).min(18.0);
        p.circle_filled(c, r, Color32::from_black_alpha(170));
        let tri = vec![
            c + vec2(-r * 0.35, -r * 0.5),
            c + vec2(r * 0.55, 0.0),
            c + vec2(-r * 0.35, r * 0.5),
        ];
        p.add(egui::Shape::convex_polygon(tri, Color32::WHITE, Stroke::NONE));
    }
}

/// Подпись, обрезанная многоточием; клики сквозь неё доходят до ячейки.
fn caption(ui: &mut egui::Ui, rect: Rect, text: String, size: f32, centered: bool) {
    let layout = if centered {
        Layout::top_down(Align::Center)
    } else {
        Layout::left_to_right(Align::Center)
    };
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    ui.add(egui::Label::new(egui::RichText::new(text).size(size)).truncate().selectable(false));
}

/// Открытая картинка.
struct Single {
    #[allow(dead_code)] // задача 5
    path: PathBuf,
}

enum Act {
    Select(usize),
    Open(usize),
    CopyImage,
    CopyPath,
    Close,
}

struct Viewer {
    dir: PathBuf,
    entries: Vec<Entry>,
    sel: Option<usize>,
    grid: bool,
    open: Option<Single>,
    thumbs: Thumbs,
    status: Option<(String, Instant)>,
    focused: bool,
    cols: usize, // столбцов в сетке на прошлом кадре
    reveal: bool, // прокрутить к выделенному
    scroll: (f32, f32), // прокрутка и высота видимой части на прошлом кадре
    started: Instant,
    test: Option<String>, // SHOT_TEST=файл: снять окно и закрыться
}

impl Viewer {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let test = std::env::var("SHOT_TEST").ok();
        let dir = folder();
        Self {
            entries: files::list(&dir),
            dir,
            sel: None,
            grid: if test.is_some() { std::env::var("SHOT_TEST_LIST").is_err() } else { config::view_grid() },
            open: None,
            thumbs: Thumbs::new(&cc.egui_ctx),
            status: None,
            focused: false,
            cols: 1,
            reveal: false,
            scroll: (0.0, 0.0),
            started: Instant::now(),
            test,
        }
    }

    fn rescan(&mut self) {
        let old = self.selected().map(|e| e.path.clone());
        self.dir = folder();
        self.entries = files::list(&self.dir);
        self.sel = reselect(old.as_deref(), &self.entries);
        self.thumbs.forget(&self.entries);
    }

    fn selected(&self) -> Option<&Entry> {
        self.sel.and_then(|i| self.entries.get(i))
    }

    fn say(&mut self, text: impl Into<String>) {
        self.status = Some((text.into(), Instant::now()));
    }

    /// Итог копирования — в нижнюю строку; после ошибки перечитываем папку:
    /// скорее всего, файл убрали снаружи.
    fn report(&mut self, r: Result<(), Box<dyn Error>>) {
        match r {
            Ok(()) => self.say("Скопировано"),
            Err(e) => {
                self.say(format!("Не скопировано: {e}"));
                self.rescan();
            }
        }
    }

    fn act(&mut self, act: Act, ctx: &egui::Context) {
        match act {
            Act::Select(i) => self.sel = Some(i),
            Act::Open(i) => {
                self.sel = Some(i);
                let Some(e) = self.entries.get(i) else { return };
                if e.video {
                    if let Err(err) = open_in_system(&e.path) {
                        self.say(format!("Не открылось: {err}"));
                    }
                } else {
                    self.open = Some(Single { path: e.path.clone() });
                }
            }
            Act::CopyImage => {
                if let Some(path) = self.selected().filter(|e| !e.video).map(|e| e.path.clone()) {
                    let r = copy_image(&path);
                    self.report(r);
                }
            }
            Act::CopyPath => {
                if let Some(path) = self.selected().map(|e| e.path.clone()) {
                    let r = copy_path(&path);
                    self.report(r);
                }
            }
            Act::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    /// Сетка эскизов или список; возвращает, что человек сделал.
    fn browse(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        if self.entries.is_empty() {
            ui.centered_and_justified(|ui| ui.label("Снимков пока нет"));
            return None;
        }
        let mut act = None;
        let len = self.entries.len();
        let cols = if self.grid { ((ui.available_width() / CELL.x).floor() as usize).max(1) } else { 1 };
        self.cols = cols;
        let row_h = if self.grid { CELL.y } else { ROW };
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

        let mut area = egui::ScrollArea::vertical().auto_shrink(false);
        if let Some(i) = self.sel.filter(|_| std::mem::take(&mut self.reveal)) {
            let (top, (offset, height)) = ((i / cols) as f32 * row_h, self.scroll);
            if top < offset {
                area = area.vertical_scroll_offset(top);
            } else if top + row_h > offset + height {
                area = area.vertical_scroll_offset(top + row_h - height);
            }
        }
        let out = area.show_rows(ui, row_h, len.div_ceil(cols), |ui, rows| {
            for row in rows {
                ui.horizontal(|ui| {
                    for i in (row * cols..(row + 1) * cols).take_while(|i| *i < len) {
                        let size = if self.grid { CELL } else { vec2(ui.available_width(), ROW) };
                        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                        if self.sel == Some(i) {
                            ui.painter().rect_filled(rect.shrink(2.0), 4, ui.visuals().selection.bg_fill);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect.shrink(2.0), 4, ui.visuals().faint_bg_color);
                        }
                        let e = &self.entries[i];
                        if self.grid {
                            let pic = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(160.0, 110.0));
                            paint_thumb(ui.painter(), pic, self.thumbs.get(e), e.video);
                            let text = Rect::from_min_max(pos2(rect.min.x + 6.0, pic.max.y + 6.0), rect.max - vec2(6.0, 4.0));
                            caption(ui, text, name(e), 11.5, true);
                        } else {
                            let pic = Rect::from_min_size(rect.min + vec2(8.0, 4.0), vec2(56.0, 36.0));
                            paint_thumb(ui.painter(), pic, self.thumbs.get(e), e.video);
                            let date = chrono::DateTime::<chrono::Local>::from(e.modified).format("%d.%m.%Y %H:%M");
                            let right = rect.max.x - 12.0;
                            let color = ui.visuals().text_color();
                            let font = egui::FontId::proportional(13.0);
                            ui.painter().text(pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, files::human_size(e.size), font.clone(), color);
                            ui.painter().text(pos2(right - 90.0, rect.center().y), egui::Align2::RIGHT_CENTER, date.to_string(), font, color);
                            let text = Rect::from_min_max(pos2(pic.max.x + 12.0, rect.min.y), pos2(right - 220.0, rect.max.y));
                            caption(ui, text, name(e), 13.0, false);
                        }
                        if resp.double_clicked() {
                            act = Some(Act::Open(i));
                        } else if resp.clicked() {
                            act = Some(Act::Select(i));
                        }
                    }
                });
            }
        });
        self.scroll = (out.state.offset.y, out.inner_rect.height());
        act
    }
}

impl eframe::App for Viewer {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Вернулись в окно — в папке могли появиться новые снимки.
        let focused = ctx.input(|i| i.focused);
        if focused && !self.focused {
            self.rescan();
        }
        self.focused = focused;

        let mut act = None;
        // ⌘C и ⌘⇧C приходят одним событием «копировать»; различаем по Shift
        let (copy, shift, enter, esc) = ctx.input(|i| {
            let copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
            (copy, i.modifiers.shift, i.key_pressed(Key::Enter), i.key_pressed(Key::Escape))
        });
        if copy {
            act = Some(if shift { Act::CopyPath } else { Act::CopyImage });
        } else if enter {
            act = self.sel.map(Act::Open);
        } else if esc {
            act = Some(Act::Close);
        }
        for key in [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown] {
            if ctx.input(|i| i.key_pressed(key)) {
                self.sel = step(self.sel, self.entries.len(), self.cols, key);
                self.reveal = true;
            }
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(short(&self.dir));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let was = self.grid;
                    ui.selectable_value(&mut self.grid, true, "Эскизы");
                    ui.selectable_value(&mut self.grid, false, "Список");
                    if was != self.grid {
                        self.reveal = true;
                        if self.test.is_none() {
                            config::set_view_grid(self.grid);
                        }
                    }
                });
            });
            ui.add_space(4.0);
        });

        egui::Panel::bottom("bottom").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let (any, image) = (self.selected().is_some(), self.selected().is_some_and(|e| !e.video));
                let keys = |k: &str| if cfg!(target_os = "macos") { format!("⌘{k}") } else { format!("Ctrl+{k}") };
                if ui.add_enabled(image, egui::Button::new("Копировать картинку")).on_hover_text(keys("C")).clicked() {
                    act = Some(Act::CopyImage);
                }
                let path_keys = if cfg!(target_os = "macos") { "⌘⇧C".to_string() } else { keys("Shift+C") };
                if ui.add_enabled(any, egui::Button::new("Копировать путь")).on_hover_text(path_keys).clicked() {
                    act = Some(Act::CopyPath);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some((text, at)) = &self.status {
                        if at.elapsed() < Duration::from_secs(2) {
                            ui.label(text);
                            ui.ctx().request_repaint_after(Duration::from_millis(200));
                        }
                    }
                });
            });
            ui.add_space(6.0);
        });

        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(a) = self.browse(ui) {
                act = Some(a);
            }
        });

        if let Some(act) = act {
            self.act(act, &ctx);
        }

        // Самопроверка: даём эскизам загрузиться, снимаем окно и закрываемся.
        if let Some(path) = &self.test {
            ctx.request_repaint();
            if self.sel.is_none() && self.entries.len() > 1 {
                self.sel = Some(1);
            }
            // просим на каждом кадре, пока не придёт: запрос теряется, если кадр не нарисовался
            if self.started.elapsed() > Duration::from_secs(3) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            let shot = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(im) = shot {
                let _ = image::save_buffer(path, im.as_raw(), im.width() as u32, im.height() as u32, image::ColorType::Rgba8);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn entry(path: &str) -> Entry {
        Entry { path: path.into(), modified: SystemTime::UNIX_EPOCH, size: 1, video: path.ends_with(".mp4") }
    }

    #[test]
    fn step_moves_by_one_and_by_row_and_stops_at_edges() {
        assert_eq!(step(None, 10, 4, Key::ArrowRight), Some(0));
        assert_eq!(step(Some(0), 10, 4, Key::ArrowRight), Some(1));
        assert_eq!(step(Some(0), 10, 4, Key::ArrowLeft), Some(0));
        assert_eq!(step(Some(1), 10, 4, Key::ArrowDown), Some(5));
        assert_eq!(step(Some(7), 10, 4, Key::ArrowDown), Some(9)); // неполный последний ряд
        assert_eq!(step(Some(9), 10, 4, Key::ArrowDown), Some(9));
        assert_eq!(step(Some(2), 10, 4, Key::ArrowUp), Some(2));
        assert_eq!(step(Some(3), 10, 1, Key::ArrowDown), Some(4));
        assert_eq!(step(None, 0, 4, Key::ArrowRight), None);
    }

    #[test]
    fn reselect_follows_file_and_drops_missing() {
        let entries = [entry("/d/c.png"), entry("/d/b.png"), entry("/d/a.png")];
        assert_eq!(reselect(Some(Path::new("/d/b.png")), &entries), Some(1));
        assert_eq!(reselect(Some(Path::new("/d/gone.png")), &entries), None);
        assert_eq!(reselect(None, &entries), None);
    }

    #[test]
    fn copy_image_of_missing_file_is_error_not_panic() {
        assert!(copy_image(Path::new("/нет/такого.png")).is_err());
    }
}
