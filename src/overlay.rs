use std::{
    borrow::Cow,
    error::Error,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use eframe::egui::{
    self, Color32, Key, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2,
};

use crate::config;

const RED: Color32 = Color32::from_rgb(230, 30, 30);
const LINE: f32 = 3.0; // толщина линий в экранных точках

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Arrow,
    Frame,
    Fill,
}

/// Одна пометка; координаты в экранных точках окна.
struct Mark {
    tool: Tool,
    a: Pos2,
    b: Pos2,
}

enum Phase {
    Select,
    Edit(Rect),
}

struct Overlay {
    img: image::RgbaImage,
    tiles: Vec<(egui::TextureHandle, Rect)>, // снимок плитками и место каждой в пикселях
    mon_pos: (i32, i32),
    wins: Vec<(Rect, u32)>, // окна (рамка в пикселях снимка, id), верхние первыми
    pick: Option<Arc<Mutex<Option<Target>>>>, // режим выбора цели для видео
    quick: bool, // без пометок: выделил — и сразу в буфер
    phase: Phase,
    drag: Option<Pos2>,
    tool: Tool,
    marks: Vec<Mark>,
    frame_no: u32,
    regions: crate::regions::Regions, // области внутри окон, найденные по снимку
    level: usize, // на сколько шагов выделение под курсором крупнее самой мелкой области
    level_base: Option<[usize; 4]>, // самая мелкая область, от которой отсчитан level
    scroll: f32, // накопленная прокрутка колёсика
    notch: f32, // высота полосы с вырезом камеры, в точках
    test: Option<String>, // SHOT_TEST=файл: самопроверка без участия человека
    finished: bool, // снимок уже сохранён, окно закрывается
    shape: Option<(Rect, image::RgbaImage)>, // форма выбранного кликом окна и его рамка
}

/// Что записывать на видео: окно (его id) или экран (его левый верхний угол).
#[derive(Clone, Copy, Debug)]
pub enum Target {
    Window(u32),
    Monitor(i32, i32),
}

/// `pick = false` — снимок с редактором. `pick = true` — только выбор цели для видео.
pub fn run(pick: bool) -> Result<Option<Target>, Box<dyn Error>> {
    #[cfg(target_os = "macos")]
    if !crate::mac::screen_access() {
        crate::mac::ask_screen_access();
        return Ok(None);
    }
    // Экран снимаем до создания окна: так оверлей точно не попадёт в кадр.
    let shot = grab()?;
    let picked = Arc::new(Mutex::new(None));
    let pick2 = pick.then(|| picked.clone());
    let vb = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_taskbar(false);
    // На macOS — обычное окно размером с экран (см. mac::raise_overlay).
    #[cfg(target_os = "macos")]
    let vb = vb
        .with_position([shot.mon_pos.0 as f32, shot.mon_pos.1 as f32])
        .with_inner_size(shot.mon_size)
        .with_resizable(false);
    #[cfg(not(target_os = "macos"))]
    let vb = vb.with_fullscreen(true);
    let opts = eframe::NativeOptions {
        viewport: vb,
        event_loop_builder: no_dock(true),
        ..Default::default()
    };
    eframe::run_native(
        "screenshotter",
        opts,
        Box::new(move |cc| Ok(Box::new(Overlay::new(cc, shot, pick2)))),
    )?;
    Ok(picked.lock().unwrap().take())
}

/// На macOS окна программы не должны заводить ей значок в Dock.
/// `activate` — становиться ли активной программой при запуске.
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
fn no_dock(activate: bool) -> Option<eframe::EventLoopBuilderHook> {
    #[cfg(target_os = "macos")]
    return Some(Box::new(move |b| {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        b.with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(activate);
    }));
    #[cfg(not(target_os = "macos"))]
    None
}

#[cfg(windows)]
fn cursor_pos() -> (i32, i32) {
    use windows_sys::Win32::{
        Foundation::POINT,
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            WindowsAndMessaging::GetCursorPos,
        },
    };
    let mut p = POINT { x: 0, y: 0 };
    unsafe {
        // без этого координаты на экранах с масштабом приходят «виртуальные»
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

#[cfg(target_os = "macos")]
fn cursor_pos() -> (i32, i32) {
    crate::mac::cursor_pos()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn cursor_pos() -> (i32, i32) {
    (0, 0)
}

struct Shot {
    img: image::RgbaImage,
    mon_pos: (i32, i32),
    #[cfg(target_os = "macos")]
    mon_size: [f32; 2], // в тех же единицах, что mon_pos
    wins: Vec<(Rect, u32)>,
}

/// Снимает экран, на котором сейчас курсор, и запоминает рамки окон на нём.
fn grab() -> Result<Shot, Box<dyn Error>> {
    let (cx, cy) = cursor_pos();
    let mon = match xcap::Monitor::from_point(cx, cy) {
        Ok(m) => m,
        Err(_) => xcap::Monitor::all()?
            .into_iter()
            .next()
            .ok_or("экран не найден")?,
    };
    let img = mon.capture_image()?;
    let (mx, my) = (mon.x()?, mon.y()?);
    // На macOS окна заданы в логических точках, снимок — в пикселях.
    let k = if cfg!(target_os = "macos") {
        mon.scale_factor()?
    } else {
        1.0
    };
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(img.width() as f32, img.height() as f32));
    #[cfg(target_os = "macos")]
    let normal = crate::mac::app_windows();
    let wins = xcap::Window::all()
        .unwrap_or_default()
        .iter()
        .filter(|w| !w.is_minimized().unwrap_or(true))
        .filter(|_w| {
            #[cfg(target_os = "macos")]
            return _w.id().is_ok_and(|id| normal.contains(&id));
            #[cfg(not(target_os = "macos"))]
            true
        })
        .filter(|w| !w.title().unwrap_or_default().is_empty())
        .filter_map(|w| {
            let min = pos2((w.x().ok()? - mx) as f32, (w.y().ok()? - my) as f32) * k;
            let size = vec2(w.width().ok()? as f32, w.height().ok()? as f32) * k;
            let r = Rect::from_min_size(min, size).intersect(bounds);
            (r.width() > 1.0 && r.height() > 1.0).then_some((r, w.id().ok()?))
        })
        .collect();
    Ok(Shot {
        img,
        mon_pos: (mx, my),
        #[cfg(target_os = "macos")]
        mon_size: [mon.width()? as f32, mon.height()? as f32],
        wins,
    })
}

impl Overlay {
    fn new(cc: &eframe::CreationContext<'_>, shot: Shot, pick: Option<Arc<Mutex<Option<Target>>>>) -> Self {
        let Shot { img, mon_pos, wins, .. } = shot;
        // Видеокарта может не принять текстуру во весь экран — режем на плитки.
        let max = cc.egui_ctx.input(|i| i.max_texture_side).min(2048) as u32;
        let mut tiles = Vec::new();
        for ty in (0..img.height()).step_by(max as usize) {
            for tx in (0..img.width()).step_by(max as usize) {
                let (tw, th) = (max.min(img.width() - tx), max.min(img.height() - ty));
                let sub = image::imageops::crop_imm(&img, tx, ty, tw, th).to_image();
                let tex = cc.egui_ctx.load_texture(
                    format!("shot{tx}_{ty}"),
                    egui::ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], sub.as_raw()),
                    egui::TextureOptions::LINEAR,
                );
                let px = Rect::from_min_size(pos2(tx as f32, ty as f32), vec2(tw as f32, th as f32));
                tiles.push((tex, px));
            }
        }
        Self {
            regions: crate::regions::Regions::new(&img),
            level: 0,
            level_base: None,
            scroll: 0.0,
            img,
            tiles,
            mon_pos,
            wins,
            pick,
            quick: !config::flag("editor"),
            phase: Phase::Select,
            drag: None,
            tool: Tool::Arrow,
            marks: Vec::new(),
            frame_no: 0,
            notch: 0.0,
            test: std::env::var("SHOT_TEST").ok(),
            finished: false,
            shape: None,
        }
    }

    /// Запоминает форму окна, выбранного кликом. У окон macOS скруглённые углы,
    /// и в прямоугольной вырезке в них виден фон. Окно система отдаёт отдельной
    /// картинкой с прозрачными углами — от неё берём только прозрачность.
    fn pick_window(&mut self, hover: Option<(Rect, Option<u32>)>) {
        self.shape = None;
        #[cfg(target_os = "macos")]
        if let Some((rect, Some(id))) = hover {
            self.shape = xcap::Window::all()
                .unwrap_or_default()
                .into_iter()
                .find(|w| w.id().is_ok_and(|i| i == id))
                .and_then(|w| w.capture_image().ok())
                .map(|img| (rect, img));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = hover;
    }

    /// Вырезает область, наносит пометки, кладёт в буфер и в файл.
    fn finish(&self, sel: Rect, k: f32) -> Result<PathBuf, Box<dyn Error>> {
        let (iw, ih) = (self.img.width(), self.img.height());
        let x0 = ((sel.min.x * k).round().max(0.0) as u32).min(iw - 1);
        let y0 = ((sel.min.y * k).round().max(0.0) as u32).min(ih - 1);
        let w = ((sel.width() * k).round() as u32).clamp(1, iw - x0);
        let h = ((sel.height() * k).round() as u32).clamp(1, ih - y0);
        let mut out = image::imageops::crop_imm(&self.img, x0, y0, w, h).to_image();
        // окно, выбранное кликом, — без фона в скруглённых углах
        if let Some((_, shape)) = self.shape.as_ref().filter(|(r, _)| *r == sel) {
            cut_shape(&mut out, shape);
        }

        {
            use tiny_skia as ts;
            let mut pm = ts::PixmapMut::from_bytes(&mut out, w, h).ok_or("пустой снимок")?;
            let id = ts::Transform::identity();
            let mut red = ts::Paint::default();
            red.set_color_rgba8(RED.r(), RED.g(), RED.b(), 255);
            red.anti_alias = true;
            let mut black = ts::Paint::default();
            black.set_color_rgba8(0, 0, 0, 255);
            let stroke = ts::Stroke {
                width: LINE * k,
                ..Default::default()
            };
            let px = |p: Pos2| pos2(p.x * k - x0 as f32, p.y * k - y0 as f32);

            for m in &self.marks {
                let (a, b) = (px(m.a), px(m.b));
                let rect = ts::Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y));
                match m.tool {
                    Tool::Arrow => {
                        let Some((end, head)) = arrow(a, b, k) else { continue };
                        let mut pb = ts::PathBuilder::new();
                        pb.move_to(a.x, a.y);
                        pb.line_to(end.x, end.y);
                        if let Some(p) = pb.finish() {
                            pm.stroke_path(&p, &red, &stroke, id, None);
                        }
                        let mut pb = ts::PathBuilder::new();
                        pb.move_to(head[0].x, head[0].y);
                        pb.line_to(head[1].x, head[1].y);
                        pb.line_to(head[2].x, head[2].y);
                        pb.close();
                        if let Some(p) = pb.finish() {
                            pm.fill_path(&p, &red, ts::FillRule::Winding, id, None);
                        }
                    }
                    Tool::Frame => {
                        if let Some(r) = rect {
                            let p = ts::PathBuilder::from_rect(r);
                            pm.stroke_path(&p, &red, &stroke, id, None);
                        }
                    }
                    Tool::Fill => {
                        if let Some(r) = rect {
                            pm.fill_rect(r, &black, id, None);
                        }
                    }
                }
            }
        }

        let dir = config::folder();
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!(
            "shot_{}.png",
            chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")
        ));
        out.save(&path)?;
        arboard::Clipboard::new()?.set_image(arboard::ImageData {
            width: w as usize,
            height: h as usize,
            bytes: Cow::Borrowed(out.as_raw()),
        })?;
        Ok(path)
    }
}

/// Геометрия стрелки: конец древка и треугольник наконечника. `s` — масштаб.
fn arrow(a: Pos2, b: Pos2, s: f32) -> Option<(Pos2, [Pos2; 3])> {
    let v = b - a;
    let len = v.length();
    if len < 2.0 {
        return None;
    }
    let dir = v / len;
    let l = (16.0 * s).min(len * 0.6);
    let base = b - dir * l;
    let n = vec2(-dir.y, dir.x) * (l * 0.45);
    Some((base, [b, base + n, base - n]))
}

fn paint_mark(p: &egui::Painter, m: &Mark) {
    let rect = Rect::from_two_pos(m.a, m.b);
    match m.tool {
        Tool::Arrow => {
            if let Some((end, head)) = arrow(m.a, m.b, 1.0) {
                p.line_segment([m.a, end], Stroke::new(LINE, RED));
                p.add(egui::Shape::convex_polygon(head.to_vec(), RED, Stroke::NONE));
            }
        }
        Tool::Frame => {
            p.rect_stroke(rect, 0, Stroke::new(LINE, RED), StrokeKind::Middle);
        }
        Tool::Fill => {
            p.rect_filled(rect, 0, Color32::BLACK);
        }
    }
}

/// Затемняет всё, кроме `hole`, и обводит его.
fn dim_around(p: &egui::Painter, screen: Rect, hole: Rect) {
    let dark = Color32::from_black_alpha(120);
    for r in [
        Rect::from_min_max(screen.min, pos2(screen.max.x, hole.min.y)),
        Rect::from_min_max(pos2(screen.min.x, hole.max.y), screen.max),
        Rect::from_min_max(pos2(screen.min.x, hole.min.y), pos2(hole.min.x, hole.max.y)),
        Rect::from_min_max(pos2(hole.max.x, hole.min.y), pos2(screen.max.x, hole.max.y)),
    ] {
        p.rect_filled(r, 0, dark);
    }
    p.rect_stroke(hole, 0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Outside);
}

impl eframe::App for Overlay {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frame_no += 1;

        // Первый кадр: переезжаем на экран, который сняли, и берём фокус.
        if self.frame_no == 1 {
            #[cfg(target_os = "macos")]
            if let Some(w) = frame.winit_window() {
                crate::mac::raise_overlay(w);
                self.notch = crate::mac::notch_height(w);
            }
            #[cfg(not(target_os = "macos"))]
            if let Some(w) = frame.winit_window() {
                let (mx, my) = self.mon_pos;
                let on_target = w
                    .current_monitor()
                    .is_some_and(|m| (m.position().x, m.position().y) == (mx, my));
                if !on_target {
                    if let Some(m) = w
                        .available_monitors()
                        .find(|m| (m.position().x, m.position().y) == (mx, my))
                    {
                        w.set_fullscreen(Some(winit::window::Fullscreen::Borderless(Some(m))));
                    }
                }
                w.focus_window();
            }
        }

        let screen = ctx.content_rect();
        let k = self.img.width() as f32 / screen.width(); // пикселей снимка на точку
        let painter = ui.painter().clone();
        for (tex, px) in &self.tiles {
            painter.image(
                tex.id(),
                Rect::from_min_max(screen.min + px.min.to_vec2() / k, screen.min + px.max.to_vec2() / k),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        let resp = ui.interact(screen, ui.id().with("bg"), Sense::click_and_drag());
        let (ptr, origin, esc, enter, undo) = ctx.input(|i| {
            (
                i.pointer.latest_pos(),
                i.pointer.press_origin(),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Enter),
                i.modifiers.command && i.key_pressed(Key::Z),
            )
        });
        let mut close = esc;
        let mut done = None;

        match self.phase {
            Phase::Select => {
                ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                // окно под курсором, иначе весь экран
                let hover = ptr.map(|p| {
                    self.wins
                        .iter()
                        .find(|(r, _)| r.contains(p * k))
                        .map_or((screen, None), |(r, id)| (Rect::from_min_max(r.min / k, r.max / k), Some(*id)))
                });
                if let Some(pick) = &self.pick {
                    // Видео: только окно или экран, без произвольной области.
                    if let Some((hole, _)) = hover {
                        dim_around(&painter, screen, hole);
                    }
                    let whole = Target::Monitor(self.mon_pos.0, self.mon_pos.1);
                    let choice = if resp.clicked() {
                        Some(hover.and_then(|h| h.1).map_or(whole, Target::Window))
                    } else if enter {
                        Some(whole)
                    } else {
                        None
                    };
                    if choice.is_some() {
                        *pick.lock().unwrap() = choice;
                        close = true;
                    }
                } else {
                    // Внутри окна ищем области по снимку. Под курсором — самая мелкая,
                    // колёсико или стрелки вверх/вниз ведут к более крупным и обратно к окну.
                    let hover = hover.map(|(win, id)| {
                        let p = ptr.unwrap_or_default();
                        let found = self.regions.around(p.x * k, p.y * k, k);
                        if found.first() != self.level_base.as_ref() {
                            self.level_base = found.first().copied();
                            self.level = 0;
                        }
                        let mut chain: Vec<(Rect, Option<u32>)> = found
                            .into_iter()
                            .map(|r| Rect::from_min_max(pos2(r[0] as f32, r[1] as f32) / k, pos2(r[2] as f32, r[3] as f32) / k))
                            .filter(|r| win.expand(1.0).contains_rect(*r) && r.area() < win.area() * 0.95)
                            .map(|r| (r, None))
                            .collect();
                        chain.push((win, id));
                        if id.is_some() {
                            chain.push((screen, None));
                        }
                        let (wheel, up, down) = ctx.input(|i| {
                            (i.smooth_scroll_delta().y, i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown))
                        });
                        self.scroll += wheel;
                        let mut step = up as i32 - down as i32;
                        if self.scroll.abs() >= 40.0 {
                            step += self.scroll.signum() as i32;
                            self.scroll = 0.0;
                        }
                        self.level = (self.level as i32 + step).clamp(0, chain.len() as i32 - 1) as usize;
                        chain[self.level]
                    });
                    if resp.drag_started_by(PointerButton::Primary) {
                        self.drag = origin;
                    }
                    let dragged = self.drag.zip(ptr).map(|(a, b)| Rect::from_two_pos(a, b));
                    if let Some(hole) = dragged.or(hover.map(|h| h.0)) {
                        dim_around(&painter, screen, hole);
                        painter.text(
                            hole.left_top() + vec2(4.0, 4.0),
                            egui::Align2::LEFT_TOP,
                            format!("{} × {}", (hole.width() * k).round(), (hole.height() * k).round()),
                            egui::FontId::proportional(13.0),
                            Color32::WHITE,
                        );
                    }
                    if resp.drag_stopped() {
                        self.drag = None;
                        if let Some(r) = dragged.filter(|r| r.width() > 4.0 && r.height() > 4.0) {
                            self.phase = Phase::Edit(r.intersect(screen));
                        }
                    } else if resp.clicked() {
                        self.pick_window(hover);
                        self.phase = Phase::Edit(hover.map_or(screen, |h| h.0));
                    } else if enter {
                        self.phase = Phase::Edit(screen);
                    }
                    if self.quick {
                        if let Phase::Edit(sel) = self.phase {
                            done = Some(sel);
                        }
                    }
                }

                let hint = if self.pick.is_some() {
                    "Запись видео: клик — окно · Enter — весь экран · Esc — отмена"
                } else {
                    "Потяните — область · Клик — область под курсором · Колёсико — крупнее/мельче · Enter — весь экран · Esc — отмена"
                };
                egui::Area::new("hint".into())
                    .anchor(egui::Align2::CENTER_TOP, vec2(0.0, self.notch + 12.0))
                    .interactable(false)
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.label(hint);
                        });
                    });
            }

            Phase::Edit(sel) => {
                dim_around(&painter, screen, sel);
                let clip = painter.with_clip_rect(sel);
                for m in &self.marks {
                    paint_mark(&clip, m);
                }

                if resp.drag_started_by(PointerButton::Primary) {
                    self.drag = origin.filter(|p| sel.contains(*p));
                }
                if let (Some(a), Some(p)) = (self.drag, ptr) {
                    let m = Mark {
                        tool: self.tool,
                        a,
                        b: sel.clamp(p),
                    };
                    paint_mark(&clip, &m);
                    if resp.drag_stopped() {
                        self.drag = None;
                        self.marks.push(m);
                    }
                }
                if undo {
                    self.marks.pop();
                }
                if resp.secondary_clicked() {
                    // правый клик — выделить заново
                    self.marks.clear();
                    self.phase = Phase::Select;
                    self.shape = None;
                }

                // Панель: под выделением, если не влезает — над ним, иначе внутри.
                let y = if sel.bottom() + 48.0 < screen.bottom() {
                    sel.bottom() + 8.0
                } else if sel.top() - 48.0 > screen.top() {
                    sel.top() - 44.0
                } else {
                    sel.bottom() - 48.0
                };
                let x = sel.left().clamp(8.0, (screen.right() - 460.0).max(8.0));
                egui::Area::new("tools".into())
                    .fixed_pos(pos2(x, y))
                    .order(egui::Order::Foreground)
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.selectable_value(&mut self.tool, Tool::Arrow, "Стрелка");
                                ui.selectable_value(&mut self.tool, Tool::Frame, "Рамка");
                                ui.selectable_value(&mut self.tool, Tool::Fill, "Закрасить");
                                ui.separator();
                                if ui.button("Отменить").on_hover_text(if cfg!(target_os = "macos") { "⌘Z" } else { "Ctrl+Z" }).clicked() {
                                    self.marks.pop();
                                }
                                ui.separator();
                                if ui.button("Готово").on_hover_text("Enter — в буфер и в файл").clicked() {
                                    done = Some(sel);
                                }
                                if ui.button("Закрыть").on_hover_text("Esc").clicked() {
                                    close = true;
                                }
                            });
                        });
                    });
                if enter {
                    done = Some(sel);
                }
            }
        }

        // Самопроверка: выделяем область, ставим пометки, сохраняем вид оверлея и результат.
        if let Some(path) = self.test.clone().filter(|_| !self.finished) {
            ctx.request_repaint();
            // SHOT_TEST_WIN — вместо области берём верхнее окно, как по клику
            if self.frame_no == 20 && std::env::var("SHOT_TEST_WIN").is_ok() {
                let top = self.wins.first().map(|(r, id)| (Rect::from_min_max(r.min / k, r.max / k), Some(*id)));
                self.pick_window(top);
                self.phase = Phase::Edit(top.map_or(screen, |t| t.0));
            } else if self.frame_no == 20 {
                let sel = Rect::from_min_size(pos2(200.0, 150.0), vec2(600.0, 320.0));
                self.phase = Phase::Edit(sel);
                for (tool, a, b) in [
                    (Tool::Arrow, pos2(240.0, 190.0), pos2(420.0, 300.0)),
                    (Tool::Frame, pos2(450.0, 180.0), pos2(640.0, 280.0)),
                    (Tool::Fill, pos2(480.0, 330.0), pos2(760.0, 400.0)),
                ] {
                    self.marks.push(Mark { tool, a, b });
                }
            }
            // просим на каждом кадре, пока не придёт: запрос теряется, если кадр не нарисовался
            if self.frame_no >= 30 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            let shot = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(im) = shot {
                let _ = image::save_buffer(
                    &path,
                    im.as_raw(),
                    im.width() as u32,
                    im.height() as u32,
                    image::ColorType::Rgba8,
                );
                eprintln!(
                    "экран {:?} mon {:?} k={k} окон {} верхнее {:?}",
                    screen,
                    self.mon_pos,
                    self.wins.len(),
                    self.wins.first().map(|w| w.0)
                );
                if let Phase::Edit(sel) = self.phase {
                    done = Some(sel);
                }
            }
        }

        if let Some(sel) = done.filter(|_| !self.finished) {
            self.finished = true;
            // Сначала прячем оверлей, потом пишем файл — так отклик мгновенный.
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            match self.finish(sel, k) {
                Ok(p) => {
                    eprintln!("сохранено: {}", p.display());
                    if self.quick && self.test.is_none() {
                        // оповещение — отдельным процессом: этот сейчас закроется
                        let _ = std::env::current_exe()
                            .and_then(|exe| std::process::Command::new(exe).arg("toast").spawn());
                    }
                }
                Err(e) => {
                    rfd::MessageDialog::new()
                        .set_title("Скриншот не сохранён")
                        .set_description(e.to_string())
                        .show();
                }
            }
            close = true;
        }
        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

/// Короткое оповещение внизу экрана: показывается секунду и исчезает само.
pub fn toast(text: String) -> Result<(), Box<dyn Error>> {
    #[allow(non_snake_case)]
    let SIZE = [60.0 + 9.5 * text.chars().count() as f32, 44.0];
    let (cx, cy) = cursor_pos();
    let mut vb = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_active(false) // не отбираем фокус у окна, в котором человек работает
        .with_resizable(false)
        .with_inner_size(SIZE);
    if let Ok(m) = xcap::Monitor::from_point(cx, cy) {
        // xcap на macOS отдаёт экран уже в логических точках, на Windows — в пикселях
        let s = if cfg!(target_os = "macos") { 1.0 } else { m.scale_factor()? };
        let (x, y, w, h) = (m.x()? as f32, m.y()? as f32, m.width()? as f32, m.height()? as f32);
        vb = vb.with_position([(x + w / 2.0) / s - SIZE[0] / 2.0, (y + h) / s - SIZE[1] - 90.0]);
    }

    struct Toast(std::time::Instant, String);
    impl eframe::App for Toast {
        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            let rect = ui.ctx().content_rect();
            ui.painter().rect_filled(rect, 0, Color32::from_rgb(32, 32, 32));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                &self.1,
                egui::FontId::proportional(16.0),
                Color32::WHITE,
            );
            // длинный текст держим дольше
            if self.0.elapsed().as_millis() > 800 + 40 * self.1.chars().count() as u128 {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    eframe::run_native(
        "screenshotter",
        eframe::NativeOptions {
            viewport: vb,
            event_loop_builder: no_dock(false), // не отбираем клавиатуру у чужого окна
            ..Default::default()
        },
        Box::new(move |_| Ok(Box::new(Toast(std::time::Instant::now(), text)))),
    )?;
    Ok(())
}

/// Цифра отсчёта перед записью видео: 5, 4, 3, 2, 1 — по секунде каждая, потом `None`.
fn countdown_digit(elapsed_ms: u128) -> Option<u32> {
    (elapsed_ms < 5000).then(|| 5 - (elapsed_ms / 1000) as u32)
}

/// Отсчёт перед записью видео: окошко с цифрой по центру экрана, закрывается само.
pub fn countdown() -> Result<(), Box<dyn Error>> {
    const SIZE: [f32; 2] = [120.0, 120.0];
    let (cx, cy) = cursor_pos();
    let mut vb = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_active(false) // человек в это время убирает лишнее с экрана — фокус не трогаем
        .with_resizable(false)
        .with_inner_size(SIZE);
    // Не узнали размеры экрана — окно встанет куда придётся, но отсчёт всё равно пройдёт.
    let center = || -> Result<[f32; 2], Box<dyn Error>> {
        let m = xcap::Monitor::from_point(cx, cy)?;
        // xcap на macOS отдаёт экран уже в логических точках, на Windows — в пикселях
        let s = if cfg!(target_os = "macos") { 1.0 } else { m.scale_factor()? };
        let (x, y, w, h) = (m.x()? as f32, m.y()? as f32, m.width()? as f32, m.height()? as f32);
        Ok([(x + w / 2.0) / s - SIZE[0] / 2.0, (y + h / 2.0) / s - SIZE[1] / 2.0])
    };
    if let Ok(pos) = center() {
        vb = vb.with_position(pos);
    }

    struct Countdown(std::time::Instant);
    impl eframe::App for Countdown {
        fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
            let rect = ui.ctx().content_rect();
            ui.painter().rect_filled(rect, 0, Color32::from_rgb(32, 32, 32));
            match countdown_digit(self.0.elapsed().as_millis()) {
                Some(n) => {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        n,
                        egui::FontId::proportional(72.0),
                        Color32::WHITE,
                    );
                }
                None => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
    eframe::run_native(
        "screenshotter",
        eframe::NativeOptions {
            viewport: vb,
            event_loop_builder: no_dock(false),
            ..Default::default()
        },
        Box::new(|_| Ok(Box::new(Countdown(std::time::Instant::now())))),
    )?;
    Ok(())
}

/// Делает прозрачным всё, что лежит за пределами окна в `shape`. Форма другого размера
/// (окно частично за краем экрана) не применяется.
fn cut_shape(out: &mut image::RgbaImage, shape: &image::RgbaImage) {
    if out.dimensions() != shape.dimensions() {
        return;
    }
    // Система отдаёт окно вместе с его тенью: в углах она слабая, но не нулевая.
    // Поэтому режем по порогу, а не переносим прозрачность как есть.
    for (o, s) in out.pixels_mut().zip(shape.pixels()) {
        if s.0[3] < 128 {
            o.0[3] = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn countdown_digit_goes_from_5_to_1_then_ends() {
        assert_eq!(countdown_digit(0), Some(5));
        assert_eq!(countdown_digit(999), Some(5));
        assert_eq!(countdown_digit(1000), Some(4));
        assert_eq!(countdown_digit(4999), Some(1));
        assert_eq!(countdown_digit(5000), None);
    }

    #[test]
    fn cut_shape_makes_pixels_outside_window_transparent() {
        let mut out = RgbaImage::from_pixel(2, 1, Rgba([10, 20, 30, 255]));
        let mut shape = RgbaImage::from_pixel(2, 1, Rgba([0, 0, 0, 255]));
        shape.put_pixel(0, 0, Rgba([0, 0, 0, 0])); // угол окна
        cut_shape(&mut out, &shape);
        assert_eq!(out.get_pixel(0, 0).0, [10, 20, 30, 0]);
        assert_eq!(out.get_pixel(1, 0).0, [10, 20, 30, 255]);
    }

    #[test]
    fn cut_shape_treats_faint_shadow_as_outside_and_translucent_body_as_inside() {
        let mut out = RgbaImage::from_pixel(2, 1, Rgba([10, 20, 30, 255]));
        let mut shape = RgbaImage::new(2, 1);
        shape.put_pixel(0, 0, Rgba([0, 0, 0, 33])); // тень окна в углу
        shape.put_pixel(1, 0, Rgba([0, 0, 0, 200])); // полупрозрачное окно
        cut_shape(&mut out, &shape);
        assert_eq!(out.get_pixel(0, 0).0[3], 0);
        assert_eq!(out.get_pixel(1, 0).0[3], 255);
    }

    #[test]
    fn cut_shape_ignores_shape_of_other_size() {
        let mut out = RgbaImage::from_pixel(2, 1, Rgba([10, 20, 30, 255]));
        cut_shape(&mut out, &RgbaImage::new(3, 1));
        assert!(out.pixels().all(|p| p.0[3] == 255));
    }
}
