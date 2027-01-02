// Viewer for the screenshots folder: list, thumbnails, single image.

use std::{
    borrow::Cow,
    error::Error,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eframe::egui::{self, Align, Color32, Key, Layout, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

use crate::{
    config,
    files::{self, Entry},
    lang::t,
    marks::{self, Mark, Tool},
    thumbs::{self, Thumb, Thumbs},
};

const CELL: egui::Vec2 = vec2(176.0, 150.0); // thumbnail grid cell
const ROW: f32 = 44.0; // list row
const TILE: Color32 = Color32::from_gray(40); // tile in place of a missing thumbnail

/// The folder being shown. `SHOT_TEST_DIR` overrides it for the self-test.
fn folder() -> PathBuf {
    std::env::var_os("SHOT_TEST_DIR").map(PathBuf::from).unwrap_or_else(config::folder)
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Screenshotter")
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([480.0, 320.0])
            // an empty icon means "keep the program's icon"; otherwise eframe sets its own
            .with_icon(egui::IconData::default()),
        event_loop_builder: regular_app(),
        ..Default::default()
    };
    eframe::run_native("screenshotter", opts, Box::new(|cc| Ok(Box::new(Viewer::new(cc)))))?;
    Ok(())
}

/// On macOS the program is marked as living without the Dock; the viewer is a regular window
/// with a Dock icon while it is open.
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

/// The icon in the window title bar is the same as the exe's. Without this Windows draws
/// its own generic "program" icon there, even though the taskbar icon is correct.
#[cfg(windows)]
fn set_title_icon(cc: &eframe::CreationContext<'_>) {
    use windows::{
        Win32::{
            Foundation::{HINSTANCE, HWND, LPARAM, WPARAM},
            UI::WindowsAndMessaging::{
                GWLP_HINSTANCE, GetSystemMetrics, GetWindowLongPtrW, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW,
                SM_CXSMICON, SM_CYSMICON, SendMessageW, WM_SETICON,
            },
        },
        core::PCWSTR,
    };
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = cc.window_handle() else { return };
    let RawWindowHandle::Win32(w) = handle.as_raw() else { return };
    unsafe {
        let hwnd = HWND(w.hwnd.get() as *mut _);
        let exe = HINSTANCE(GetWindowLongPtrW(hwnd, GWLP_HINSTANCE) as *mut _);
        // the icon is embedded in the exe as number 1 (see build.rs)
        let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        if let Ok(icon) = LoadImageW(Some(exe), PCWSTR(std::ptr::without_provenance(1)), IMAGE_ICON, cx, cy, LR_SHARED) {
            SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icon.0 as isize)));
        }
    }
}

/// The tray writes a line to our stdin when the window is asked to open again:
/// we restore and come to the front. End of stdin (the tray exited) does not close the window.
fn raise_on_request(ctx: egui::Context) {
    std::thread::spawn(move || {
        let mut line = String::new();
        while matches!(std::io::stdin().read_line(&mut line), Ok(n) if n > 0) {
            line.clear();
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
            // a minimized window does not take focus, and it does not restore immediately, so we ask again
            std::thread::sleep(Duration::from_millis(500));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        }
    });
}

/// Moves the selection with the arrow keys in a grid of `cols` columns (in the list `cols = 1`).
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
        // from the second-to-last row down into an empty spot: go to the last file
        Key::ArrowDown if i / cols < last / cols => last,
        _ => i,
    })
}

/// Whether "copy" was requested in this frame; `Some(true)` means with Shift, i.e. the path.
/// ⌘C and ⌘⇧C arrive as a single event without keys. Shift is taken from the keyboard state,
/// or, if everything is already released, from the event of the C key itself.
fn copy_request(events: &[egui::Event], now: egui::Modifiers) -> Option<bool> {
    if !events.iter().any(|e| matches!(e, egui::Event::Copy)) {
        return None;
    }
    let in_key = events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::C, modifiers, .. } if modifiers.shift));
    Some(now.shift || in_key)
}

/// After the folder is re-read the selection stays on the same file.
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
    // nobody needs a path to a file that no longer exists
    if !path.exists() {
        return Err(t("файла больше нет", "the file no longer exists").into());
    }
    arboard::Clipboard::new()?.set_text(path.to_string_lossy())?;
    Ok(())
}

/// The result of the last action and until when to show it.
#[derive(Clone)]
struct Status {
    text: String,
    until: Instant,
}

/// Whether the key was pressed in this frame. Auto-repeat does not count: a held Esc
/// must not first return to the list and then close the window.
fn pressed_once(events: &[egui::Event], wanted: Key) -> bool {
    events.iter().any(|e| matches!(e, egui::Event::Key { key, pressed: true, repeat: false, .. } if *key == wanted))
}

/// A drag shorter than two points is a click, not a mark.
fn too_small(a: Pos2, b: Pos2) -> bool {
    (b - a).length() < 2.0
}

/// Bottom line, on the right: the result of the last action.
fn status_ui(ui: &mut egui::Ui, status: &Option<Status>) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if let Some(st) = status
            && Instant::now() < st.until
        {
            ui.label(&st.text);
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
    });
}

/// Opens a file with the default program (a video with the system player),
/// a folder in Finder or Explorer.
#[cfg(not(windows))]
pub fn open_in_system(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("open").arg(path).spawn().map(drop)
}

/// On Windows this goes through the shell, not `explorer <path>`: the latter parses a path with
/// a comma as its own parameters and silently opens "Documents" instead of the file.
#[cfg(windows)]
pub fn open_in_system(path: &Path) -> std::io::Result<()> {
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::{HSTRING, PCWSTR},
    };
    let file = HSTRING::from(path.as_os_str());
    let r = unsafe { ShellExecuteW(None, PCWSTR::null(), &file, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    // success is a value greater than 32; otherwise the system has already recorded the error code
    if r.0 as usize > 32 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Path for display: the home folder is shortened to `~`.
fn short(path: &Path) -> String {
    match dirs::home_dir().and_then(|h| path.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) => Path::new("~").join(rest).to_string_lossy().into_owned(),
        None => path.to_string_lossy().into_owned(),
    }
}

fn name(e: &Entry) -> String {
    e.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// A thumbnail fitted into `area`; a video gets a ▶ icon on top.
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

/// A label truncated with an ellipsis; clicks pass through it to the cell.
fn caption(ui: &mut egui::Ui, rect: Rect, text: String, size: f32, centered: bool) {
    let layout = if centered {
        Layout::top_down(Align::Center)
    } else {
        Layout::left_to_right(Align::Center)
    };
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    ui.add(egui::Label::new(egui::RichText::new(text).size(size)).truncate().selectable(false));
}

/// Where the image is drawn: centered in `area`, in full, no larger than 1:1
/// (an image pixel is a screen pixel; `ppp` is screen pixels per point).
fn place(img: Vec2, area: Rect, ppp: f32) -> Rect {
    let native = img / ppp;
    let size = if native.x <= area.width() && native.y <= area.height() {
        native
    } else if area.width() / native.x <= area.height() / native.y {
        vec2(area.width(), native.y * area.width() / native.x)
    } else {
        vec2(native.x * area.height() / native.y, area.height())
    };
    Rect::from_center_size(area.center(), size)
}

/// Window point → pixel of the image shown in `shown`; never goes past the edge.
fn to_img(p: Pos2, shown: Rect, img: Vec2) -> Pos2 {
    let v = (p - shown.min) * img / shown.size();
    pos2(v.x.clamp(0.0, img.x), v.y.clamp(0.0, img.y))
}

/// Image pixel → window point.
fn to_screen(p: Pos2, shown: Rect, img: Vec2) -> Pos2 {
    shown.min + p.to_vec2() * shown.size() / img
}

/// The nearest image in the given direction; videos are skipped.
fn neighbour(entries: &[Entry], i: usize, forward: bool) -> Option<usize> {
    if forward {
        (i + 1..entries.len()).find(|j| !entries[*j].video)
    } else {
        (0..i.min(entries.len())).rev().find(|j| !entries[*j].video)
    }
}

/// A copy of the image with marks, written as a new file in `dir`. Does not touch the original.
fn save_marked(
    src: &image::RgbaImage,
    marks: &[Mark],
    s: f32,
    dir: &Path,
) -> Result<(PathBuf, image::RgbaImage), Box<dyn Error>> {
    let mut out = src.clone();
    marks::bake(&mut out, marks, |p| p, s);
    let path = files::save_png(&out, dir, chrono::Local::now())?;
    Ok((path, out))
}

/// The open image. Marks and the drag start are in image pixels.
struct Single {
    path: PathBuf,
    img: image::RgbaImage,
    tex: egui::TextureHandle,
    marks: Vec<Mark>,
    drag: Option<Pos2>,
}

impl Single {
    fn new(ctx: &egui::Context, path: PathBuf, img: image::RgbaImage) -> Self {
        // an image larger than the texture limit is shown downscaled; marks go onto the original
        let max = ctx.input(|i| i.max_texture_side) as u32;
        let (w, h) = thumbs::fit(img.width(), img.height(), max);
        let small;
        let shown = if (w, h) == img.dimensions() {
            &img
        } else {
            small = image::imageops::thumbnail(&img, w, h);
            &small
        };
        let pixels = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], shown.as_raw());
        let tex = ctx.load_texture("single", pixels, egui::TextureOptions::LINEAR);
        Self { path, img, tex, marks: Vec::new(), drag: None }
    }

    fn open(ctx: &egui::Context, path: &Path) -> Result<Self, Box<dyn Error>> {
        Ok(Self::new(ctx, path.to_path_buf(), image::open(path)?.to_rgba8()))
    }

    fn size(&self) -> Vec2 {
        vec2(self.img.width() as f32, self.img.height() as f32)
    }
}

enum Act {
    Select(usize),
    Open(usize),
    CopyImage,
    CopyPath,
    Close,
    // in the single-image view
    Back,
    Step(bool), // to the next (true) or previous image
    Undo,
    Done, // marks go to a new file and to the clipboard
}

struct Viewer {
    folder: Box<dyn Fn() -> PathBuf>,
    dir: PathBuf,
    entries: Vec<Entry>,
    sel: Option<usize>,
    grid: bool,
    open: Option<Single>,
    thumbs: Thumbs,
    status: Option<Status>,
    tool: Tool, // the selected marks tool; shared by all images
    focused: bool,
    cols: usize, // columns in the grid on the previous frame
    reveal: bool, // scroll to the selected item
    scroll: (f32, f32), // scroll offset and height of the visible part on the previous frame
    started: Instant,
    test: Option<String>, // SHOT_TEST=file: capture the window and close
}

impl Viewer {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(windows)]
        set_title_icon(cc);
        let test = std::env::var("SHOT_TEST").ok();
        if test.is_none() {
            raise_on_request(cc.egui_ctx.clone());
        }
        Self::at(&cc.egui_ctx, Box::new(folder), test)
    }

    /// `folder` is queried on every re-read: the folder may have been changed in the tray menu.
    fn at(ctx: &egui::Context, folder: Box<dyn Fn() -> PathBuf>, test: Option<String>) -> Self {
        let dir = folder();
        Self {
            folder,
            entries: files::list(&dir),
            dir,
            sel: None,
            grid: if test.is_some() { std::env::var("SHOT_TEST_LIST").is_err() } else { config::view_grid() },
            open: None,
            thumbs: Thumbs::new(ctx),
            status: None,
            tool: Tool::Arrow,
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
        self.dir = (self.folder)();
        self.entries = files::list(&self.dir);
        self.sel = reselect(old.as_deref(), &self.entries);
        self.thumbs.forget(&self.entries);
    }

    fn selected(&self) -> Option<&Entry> {
        self.sel.and_then(|i| self.entries.get(i))
    }

    fn say(&mut self, text: impl Into<String>) {
        self.status = Some(Status { text: text.into(), until: Instant::now() + Duration::from_secs(2) });
    }

    /// An error is kept longer: one still needs time to read it.
    fn fail(&mut self, text: impl Into<String>) {
        self.status = Some(Status { text: text.into(), until: Instant::now() + Duration::from_secs(5) });
    }

    /// Where the image with marks is written: to the folder that is shown right now
    /// (it may have been changed in the tray menu while the image was open).
    fn save_dir(&self) -> PathBuf {
        match std::env::var_os("SHOT_TEST_OUT").filter(|_| self.test.is_some()) {
            Some(d) => PathBuf::from(d),
            None => self.dir.clone(),
        }
    }

    /// The copy result goes to the bottom line; after an error we re-read the folder:
    /// most likely the file was removed from outside.
    fn report(&mut self, r: Result<(), Box<dyn Error>>) {
        match r {
            Ok(()) => self.say(t("Скопировано", "Copied")),
            Err(e) => {
                self.fail(format!("{}: {e}", t("Не скопировано", "Not copied")));
                self.rescan();
            }
        }
    }

    fn act(&mut self, act: Act, ctx: &egui::Context) {
        match act {
            Act::Select(i) => self.sel = Some(i),
            Act::Open(i) => {
                let Some(e) = self.entries.get(i) else { return };
                if e.video {
                    self.sel = Some(i);
                    if let Err(err) = open_in_system(&e.path) {
                        self.fail(format!("{}: {err}", t("Не открылось", "Could not open")));
                    }
                } else {
                    match Single::open(ctx, &e.path) {
                        Ok(s) => {
                            self.sel = Some(i);
                            self.open = Some(s);
                        }
                        // the selection stays on the same file: that is the one open, if any is
                        Err(err) => {
                            self.fail(format!("{}: {err}", t("Не открылось", "Could not open")));
                            self.rescan();
                        }
                    }
                }
            }
            Act::CopyImage => {
                // the open image is already in memory
                if let Some(s) = &self.open {
                    let r = set_clipboard_image(&s.img);
                    self.report(r);
                } else if let Some(path) = self.selected().filter(|e| !e.video).map(|e| e.path.clone()) {
                    let r = copy_image(&path);
                    self.report(r);
                }
            }
            Act::CopyPath => {
                let open = self.open.as_ref().map(|s| s.path.clone());
                if let Some(path) = open.or_else(|| self.selected().map(|e| e.path.clone())) {
                    let r = copy_path(&path);
                    self.report(r);
                }
            }
            Act::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Act::Step(forward) => {
                // an image that fails to open is stepped over: otherwise there is no getting past it
                let mut i = self.sel;
                while let Some(j) = i.and_then(|i| neighbour(&self.entries, i, forward)) {
                    if let Ok(s) = Single::open(ctx, &self.entries[j].path) {
                        self.sel = Some(j);
                        self.open = Some(s);
                        break;
                    }
                    i = Some(j);
                }
            }
            Act::Back => {
                self.open = None;
                self.reveal = true;
            }
            Act::Undo => {
                if let Some(s) = &mut self.open {
                    s.marks.pop();
                }
            }
            Act::Done => self.done(ctx),
        }
    }

    /// Marks are applied to a copy: a new file in the screenshots folder, which also goes to the clipboard and onto the screen.
    fn done(&mut self, ctx: &egui::Context) {
        let dir = self.save_dir();
        let Some(s) = &self.open else { return };
        // line thickness is the same as for a screenshot taken on this screen
        match save_marked(&s.img, &s.marks, ctx.pixels_per_point(), &dir) {
            Ok((path, out)) => {
                match set_clipboard_image(&out) {
                    Ok(()) => self.say(t("Скопировано", "Copied")),
                    Err(e) => self.fail(format!("{}: {e}", t("Сохранено, но не скопировано", "Saved, but not copied"))),
                }
                eprintln!("saved: {}", path.display());
                self.rescan();
                self.sel = reselect(Some(&path), &self.entries);
                self.open = Some(Single::new(ctx, path, out));
            }
            Err(e) => self.fail(format!("{}: {e}", t("Не сохранено", "Not saved"))),
        }
    }

    /// Single image: the image filling the whole window and the marks panel.
    fn single_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> Option<Act> {
        let mut act = None;
        let marked = self.open.as_ref().is_some_and(|s| !s.marks.is_empty());
        let copy_or_done = if marked { Act::Done } else { Act::CopyImage };

        let undo = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Z));
        let (copy, enter, esc, left, right) = ctx.input(|i| {
            (copy_request(&i.events, i.modifiers), pressed_once(&i.events, Key::Enter), pressed_once(&i.events, Key::Escape), i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight))
        });
        if copy == Some(true) {
            act = Some(Act::CopyPath);
        } else if copy.is_some() || enter {
            act = Some(if marked { Act::Done } else { Act::CopyImage });
        } else if esc {
            act = Some(Act::Back);
        } else if undo {
            act = Some(Act::Undo);
        } else if left || right {
            // unsaved marks are silently discarded when paging
            act = Some(Act::Step(right));
        }

        let images = |e: &[Entry]| e.iter().filter(|e| !e.video).count();
        let counter = self.sel.map(|i| format!("{} {} {}", images(&self.entries[..=i]), t("из", "of"), images(&self.entries)));
        let status = self.status.clone();
        let tool = &mut self.tool;
        let Some(s) = &mut self.open else { return act };

        egui::Panel::top("single-top").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button(t("⬅ Назад", "⬅ Back")).on_hover_text("Esc").clicked() {
                    act = Some(Act::Back);
                }
                ui.label(s.path.file_name().unwrap_or_default().to_string_lossy());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(c) = &counter {
                        ui.label(c);
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let mac = cfg!(target_os = "macos");
                marks::tool_buttons(ui, tool);
                ui.separator();
                if ui.add_enabled(marked, egui::Button::new(t("↩ Отменить", "↩ Undo"))).on_hover_text(if mac { "⌘Z" } else { "Ctrl+Z" }).clicked() {
                    act = Some(Act::Undo);
                }
                ui.separator();
                let (label, hint) = if marked {
                    (t("✔ Готово", "✔ Done"), t("Enter — в новый файл и в буфер", "Enter — to a new file and to the clipboard"))
                } else {
                    (t("📋 Копировать картинку", "📋 Copy picture"), if mac { "⌘C" } else { "Ctrl+C" })
                };
                if ui.button(label).on_hover_text(hint).clicked() {
                    act = Some(copy_or_done);
                }
                if ui.button(t("📋 Копировать путь", "📋 Copy path")).on_hover_text(if mac { "⌘⇧C" } else { "Ctrl+Shift+C" }).clicked() {
                    act = Some(Act::CopyPath);
                }
            });
            ui.add_space(6.0);
        });

        // at the bottom: only the result of the last action
        egui::Panel::bottom("single-bottom").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(""); // keeps the line height while there is no message
                status_ui(ui, &status);
            });
            ui.add_space(6.0);
        });

        egui::CentralPanel::default().show(ui, |ui| {
            let area = ui.available_rect_before_wrap().shrink(8.0);
            let size = s.size();
            let shown = place(size, area, ctx.pixels_per_point());
            let resp = ui.allocate_rect(area, Sense::drag());
            let p = ui.painter().with_clip_rect(shown);
            p.image(s.tex.id(), shown, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            // a line in the file is LINE × screen scale pixels; on screen it is thinner by the same factor the image is downscaled
            let z = ctx.pixels_per_point() * shown.width() / size.x;
            let on_screen = |m: &Mark| Mark { tool: m.tool, a: to_screen(m.a, shown, size), b: to_screen(m.b, shown, size) };
            for m in &s.marks {
                marks::paint(&p, &on_screen(m), z);
            }

            let (origin, ptr) = ctx.input(|i| (i.pointer.press_origin(), i.pointer.latest_pos()));
            if resp.drag_started_by(PointerButton::Primary) {
                s.drag = origin.filter(|o| shown.contains(*o)).map(|o| to_img(o, shown, size));
            }
            if let (Some(a), Some(ptr)) = (s.drag, ptr) {
                let m = Mark { tool: *tool, a, b: to_img(ptr, shown, size) };
                let seen = on_screen(&m);
                marks::paint(&p, &seen, z);
                if resp.drag_stopped() && !too_small(seen.a, seen.b) {
                    s.marks.push(m);
                }
            }
            // the button was released, so the drag is over, even if the pointer left the window
            if resp.drag_stopped() || !ctx.input(|i| i.pointer.primary_down()) {
                s.drag = None;
            }
        });
        act
    }

    /// Thumbnail grid or list; returns what the person did.
    fn browse(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        if self.entries.is_empty() {
            ui.centered_and_justified(|ui| ui.label(t("Снимков пока нет", "No screenshots yet")));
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
                            let date = chrono::DateTime::<chrono::Local>::from(e.modified).format(t("%d.%m.%Y %H:%M", "%Y-%m-%d %H:%M"));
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

        // Back in the window: new screenshots may have appeared in the folder.
        let focused = ctx.input(|i| i.focused);
        if focused && !self.focused {
            self.rescan();
        }
        self.focused = focused;

        if self.open.is_some() {
            if let Some(act) = self.single_ui(ui, &ctx) {
                self.act(act, &ctx);
            }
            self.self_test(&ctx);
            return;
        }

        let mut act = None;
        let (copy, enter, esc) = ctx.input(|i| {
            (copy_request(&i.events, i.modifiers), pressed_once(&i.events, Key::Enter), pressed_once(&i.events, Key::Escape))
        });
        if let Some(path) = copy {
            act = Some(if path { Act::CopyPath } else { Act::CopyImage });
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
                    ui.selectable_value(&mut self.grid, true, t("Эскизы", "Thumbnails"));
                    ui.selectable_value(&mut self.grid, false, t("Список", "List"));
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
                if ui.add_enabled(image, egui::Button::new(t("Копировать картинку", "Copy picture"))).on_hover_text(keys("C")).clicked() {
                    act = Some(Act::CopyImage);
                }
                let path_keys = if cfg!(target_os = "macos") { "⌘⇧C".to_string() } else { keys("Shift+C") };
                if ui.add_enabled(any, egui::Button::new(t("Копировать путь", "Copy path"))).on_hover_text(path_keys).clicked() {
                    act = Some(Act::CopyPath);
                }
                status_ui(ui, &self.status);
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

        self.self_test(&ctx);
    }
}

impl Viewer {
    /// Unattended self-test: let the thumbnails load, capture the window and close.
    /// `SHOT_TEST_OPEN` means open the first image, place marks and run "Done"
    /// (the file goes to `SHOT_TEST_OUT`).
    fn self_test(&mut self, ctx: &egui::Context) {
        let Some(path) = self.test.clone() else { return };
        ctx.request_repaint();
        let elapsed = self.started.elapsed();
        if self.sel.is_none() && self.entries.len() > 1 {
            self.sel = Some(1);
        }
        if std::env::var("SHOT_TEST_OPEN").is_ok() && self.open.is_none() && elapsed > Duration::from_secs(1) && elapsed < Duration::from_secs(2) {
            let found = self.entries.iter().enumerate().find_map(|(i, e)| Some((i, Single::open(ctx, &e.path).ok()?)));
            if let Some((i, mut s)) = found {
                let at = |x: f32, y: f32| pos2(s.size().x * x, s.size().y * y);
                s.marks = vec![
                    Mark { tool: Tool::Arrow, a: at(0.1, 0.1), b: at(0.4, 0.5) },
                    Mark { tool: Tool::Frame, a: at(0.45, 0.1), b: at(0.8, 0.45) },
                    Mark { tool: Tool::Fill, a: at(0.5, 0.6), b: at(0.9, 0.85) },
                ];
                self.sel = Some(i);
                self.open = Some(s);
            }
        }
        // we ask on every frame until it arrives: the request is lost if the frame was not drawn
        if elapsed > Duration::from_secs(3) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(im) = shot {
            let _ = image::save_buffer(&path, im.as_raw(), im.width() as u32, im.height() as u32, image::ColorType::Rgba8);
            if self.open.is_some() {
                self.done(ctx);
            }
            self.test = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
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
        assert_eq!(step(Some(7), 10, 4, Key::ArrowDown), Some(9)); // incomplete last row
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

    #[test]
    fn place_fits_large_and_keeps_small_at_native_size() {
        let area = Rect::from_min_size(pos2(0.0, 40.0), vec2(800.0, 500.0));
        // 2880×1800 at ppp=2: fitted by width → 800×500
        assert_eq!(place(vec2(2880.0, 1800.0), area, 2.0), Rect::from_min_size(pos2(0.0, 40.0), vec2(800.0, 500.0)));
        // 200×100 at ppp=2: 100×50 points, centered
        assert_eq!(place(vec2(200.0, 100.0), area, 2.0), Rect::from_center_size(area.center(), vec2(100.0, 50.0)));
    }

    #[test]
    fn to_img_and_to_screen_are_inverse_and_to_img_clamps() {
        let shown = Rect::from_min_size(pos2(100.0, 50.0), vec2(400.0, 200.0));
        let img = vec2(1600.0, 800.0);
        assert_eq!(to_img(pos2(300.0, 150.0), shown, img), pos2(800.0, 400.0));
        assert_eq!(to_screen(pos2(800.0, 400.0), shown, img), pos2(300.0, 150.0));
        assert_eq!(to_img(pos2(0.0, 999.0), shown, img), pos2(0.0, 800.0));
    }

    #[test]
    fn neighbour_skips_videos_and_stops_at_ends() {
        let e = [entry("/d/a.png"), entry("/d/b.mp4"), entry("/d/c.png"), entry("/d/d.mp4")];
        assert_eq!(neighbour(&e, 0, true), Some(2));
        assert_eq!(neighbour(&e, 2, true), None);
        assert_eq!(neighbour(&e, 2, false), Some(0));
        assert_eq!(neighbour(&e, 0, false), None);
    }

    #[test]
    fn save_marked_writes_new_file_and_leaves_source_pixels_alone() {
        use image::{Rgba, RgbaImage};
        let dir = crate::files::tests::tmp("save-marked");
        let src = RgbaImage::from_pixel(40, 40, Rgba([255, 255, 255, 255]));
        let m = Mark { tool: Tool::Fill, a: pos2(10.0, 10.0), b: pos2(20.0, 20.0) };
        let (path, out) = save_marked(&src, &[m], 2.0, &dir).unwrap();
        assert!(path.starts_with(&dir) && path.exists());
        assert_eq!(out.get_pixel(15, 15).0, [0, 0, 0, 255]);
        assert_eq!(src.get_pixel(15, 15).0, [255, 255, 255, 255]);
        assert_eq!(image::open(&path).unwrap().to_rgba8(), out);
    }

    #[test]
    fn save_marked_twice_in_a_second_keeps_both_files() {
        use image::RgbaImage;
        let dir = crate::files::tests::tmp("save-twice");
        let src = RgbaImage::new(4, 4);
        let (a, _) = save_marked(&src, &[], 1.0, &dir).unwrap();
        let (b, _) = save_marked(&src, &[], 1.0, &dir).unwrap();
        assert_ne!(a, b);
        assert!(a.exists() && b.exists());
    }

    #[test]
    fn marks_land_on_source_pixels_when_shown_downscaled() {
        // a 20000×100 image is shown in 1000×5 points: a click in the middle of the window → pixel 10000
        let shown = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 5.0));
        assert_eq!(to_img(pos2(500.0, 2.5), shown, vec2(20000.0, 100.0)), pos2(10000.0, 50.0));
    }

    #[test]
    fn copy_request_tells_path_from_image_by_shift() {
        use egui::{Event, Modifiers};
        let key = |modifiers| Event::Key { key: Key::C, physical_key: None, pressed: false, repeat: false, modifiers };
        assert_eq!(copy_request(&[], Modifiers::NONE), None);
        assert_eq!(copy_request(&[Event::Copy], Modifiers::COMMAND), Some(false));
        assert_eq!(copy_request(&[Event::Copy], Modifiers::COMMAND | Modifiers::SHIFT), Some(true));
        // the keys are released before the end of the frame: Shift is visible only in the event of the key itself
        assert_eq!(copy_request(&[Event::Copy, key(Modifiers::COMMAND | Modifiers::SHIFT)], Modifiers::NONE), Some(true));
        assert_eq!(copy_request(&[Event::Copy, key(Modifiers::COMMAND)], Modifiers::NONE), Some(false));
    }

    #[test]
    fn failed_open_keeps_current_picture_and_selection() {
        let dir = crate::files::tests::tmp("failed-open");
        image::RgbaImage::new(4, 4).save(dir.join("good.png")).unwrap();
        std::fs::write(dir.join("bad.png"), b"").unwrap();
        let ctx = egui::Context::default();
        let dir2 = dir.clone();
        let mut v = Viewer::at(&ctx, Box::new(move || dir2.clone()), Some(String::new()));
        let idx = |v: &Viewer, n: &str| v.entries.iter().position(|e| e.path.ends_with(n)).unwrap();
        v.act(Act::Open(idx(&v, "good.png")), &ctx);
        assert!(v.open.as_ref().is_some_and(|s| s.path.ends_with("good.png")));
        v.act(Act::Open(idx(&v, "bad.png")), &ctx);
        assert!(v.open.as_ref().is_some_and(|s| s.path.ends_with("good.png")));
        assert_eq!(v.sel, Some(idx(&v, "good.png")));
        let st = v.status.as_ref().unwrap();
        assert!(st.text.starts_with("Не открылось"));
        // an error is kept longer than "Copied"
        assert!(st.until > Instant::now() + Duration::from_secs(3));
        v.say("Скопировано");
        assert!(v.status.as_ref().unwrap().until < Instant::now() + Duration::from_secs(3));
    }

    #[test]
    fn copy_path_of_missing_file_is_error() {
        assert!(copy_path(Path::new("/нет/такого.png")).is_err());
    }

    // on any failure explorer silently opened "Documents" and returned no error
    #[cfg(windows)]
    #[test]
    fn open_in_system_reports_missing_file() {
        let dir = crate::files::tests::tmp("open-missing");
        assert!(open_in_system(&dir.join("нет,такого.mp4")).is_err());
    }

    #[test]
    fn arrows_step_over_picture_that_does_not_open() {
        use std::time::Duration;
        let dir = crate::files::tests::tmp("step-over");
        let put = |name: &str, secs: u64, good: bool| {
            let p = dir.join(name);
            if good { image::RgbaImage::new(4, 4).save(&p).unwrap() } else { std::fs::write(&p, b"").unwrap() }
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
        };
        put("a.png", 300, true);
        put("bad.png", 200, false);
        put("c.png", 100, true);
        let ctx = egui::Context::default();
        let dir2 = dir.clone();
        let mut v = Viewer::at(&ctx, Box::new(move || dir2.clone()), Some(String::new()));
        v.act(Act::Open(0), &ctx);
        v.tool = Tool::Fill;
        v.act(Act::Step(true), &ctx);
        assert!(v.tool == Tool::Fill); // the tool is not reset when paging
        assert!(v.open.as_ref().is_some_and(|s| s.path.ends_with("c.png")));
        assert_eq!(v.sel, Some(2));
        // no more images further on, so we stay in place
        v.act(Act::Step(true), &ctx);
        assert!(v.open.as_ref().is_some_and(|s| s.path.ends_with("c.png")));
        v.act(Act::Step(false), &ctx);
        assert!(v.open.as_ref().is_some_and(|s| s.path.ends_with("a.png")));
    }

    #[test]
    fn pressed_once_ignores_key_repeat() {
        let key = |pressed, repeat| egui::Event::Key { key: Key::Escape, physical_key: None, pressed, repeat, modifiers: egui::Modifiers::NONE };
        assert!(pressed_once(&[key(true, false)], Key::Escape));
        assert!(!pressed_once(&[key(true, true)], Key::Escape)); // the key is being held
        assert!(!pressed_once(&[key(false, false)], Key::Escape));
        assert!(!pressed_once(&[key(true, false)], Key::Enter));
    }

    #[test]
    fn too_small_mark_is_not_a_mark() {
        assert!(too_small(pos2(5.0, 5.0), pos2(6.0, 5.0)));
        assert!(!too_small(pos2(5.0, 5.0), pos2(5.0, 8.0)));
    }

    #[test]
    fn marked_copy_goes_to_folder_shown_now() {
        use std::{cell::RefCell, rc::Rc};
        let (a, b) = (crate::files::tests::tmp("save-dir-a"), crate::files::tests::tmp("save-dir-b"));
        image::RgbaImage::new(4, 4).save(a.join("a.png")).unwrap();
        let now = Rc::new(RefCell::new(a.clone()));
        let now2 = now.clone();
        let ctx = egui::Context::default();
        let mut v = Viewer::at(&ctx, Box::new(move || now2.borrow().clone()), Some(String::new()));
        v.act(Act::Open(0), &ctx);
        assert_eq!(v.save_dir(), a);
        // the folder was changed in the tray menu, and the window re-read it
        *now.borrow_mut() = b.clone();
        v.rescan();
        assert_eq!(v.save_dir(), b);
    }
}
