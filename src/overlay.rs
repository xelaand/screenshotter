use std::{
    borrow::Cow,
    error::Error,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use eframe::egui::{
    self, Color32, Key, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2,
};

use crate::{
    config,
    lang::t,
    marks::{self, Mark, Tool},
};

enum Phase {
    Select,
    Edit(Rect),
}

struct Overlay {
    img: image::RgbaImage,
    tiles: Vec<(egui::TextureHandle, Rect)>, // the shot as tiles and each tile's place in pixels
    mon_pos: (i32, i32),
    wins: Vec<(Rect, u32)>, // windows (bounds in shot pixels, id), topmost first
    pick: Option<Arc<Mutex<Option<Target>>>>, // target-picking mode for video
    quick: bool, // no marks: select — and straight to the clipboard
    phase: Phase,
    drag: Option<Pos2>,
    tool: Tool,
    marks: Vec<Mark>,
    frame_no: u32,
    regions: crate::regions::Regions, // regions inside windows, found from the shot
    level: usize, // how many steps the selection under the cursor is larger than the smallest region
    level_base: Option<[usize; 4]>, // the smallest region that level is counted from
    scroll: f32, // accumulated mouse wheel scroll
    notch: f32, // height of the strip with the camera notch, in points
    test: Option<String>, // SHOT_TEST=file: self-test with no human involved
    finished: bool, // the shot is already saved, the window is closing
    shape: Option<(Rect, image::RgbaImage)>, // shape of the window picked by click and its bounds
}

/// What to record on video: a window (its id) or a screen (its top-left corner).
#[derive(Clone, Copy, Debug)]
pub enum Target {
    Window(u32),
    Monitor(i32, i32),
}

/// `pick = false` — a shot with the editor. `pick = true` — only picking the target for video.
pub fn run(pick: bool) -> Result<Option<Target>, Box<dyn Error>> {
    #[cfg(target_os = "macos")]
    if !crate::mac::screen_access() {
        crate::mac::ask_screen_access();
        return Ok(None);
    }
    // Capture the screen before creating the window: this way the overlay surely won't get into the frame.
    let shot = grab()?;
    let picked = Arc::new(Mutex::new(None));
    let pick2 = pick.then(|| picked.clone());
    let vb = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_taskbar(false);
    // On macOS — a regular window the size of the screen (see mac::raise_overlay).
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

/// On macOS the program's windows must not give it a Dock icon.
/// `activate` — whether to become the active program on launch.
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
        // without this, coordinates on scaled screens come in as "virtual" ones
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
    mon_size: [f32; 2], // in the same units as mon_pos
    wins: Vec<(Rect, u32)>,
}

/// Captures the screen the cursor is on now and remembers the bounds of the windows on it.
fn grab() -> Result<Shot, Box<dyn Error>> {
    let (cx, cy) = cursor_pos();
    let mon = match xcap::Monitor::from_point(cx, cy) {
        Ok(m) => m,
        Err(_) => xcap::Monitor::all()?
            .into_iter()
            .next()
            .ok_or(t("экран не найден", "screen not found"))?,
    };
    let img = mon.capture_image()?;
    let (mx, my) = (mon.x()?, mon.y()?);
    // On macOS windows are given in logical points, the shot — in pixels.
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
        // The GPU may not accept a full-screen texture — cut it into tiles.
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

    /// Remembers the shape of the window picked by click. macOS windows have rounded corners,
    /// and in a rectangular crop the background shows in them. The system returns the window as
    /// a separate image with transparent corners — from it we take only the transparency.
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

    /// Crops the region, applies the marks, puts it on the clipboard and into a file.
    fn finish(&self, sel: Rect, k: f32) -> Result<PathBuf, Box<dyn Error>> {
        let (iw, ih) = (self.img.width(), self.img.height());
        let x0 = ((sel.min.x * k).round().max(0.0) as u32).min(iw - 1);
        let y0 = ((sel.min.y * k).round().max(0.0) as u32).min(ih - 1);
        let w = ((sel.width() * k).round() as u32).clamp(1, iw - x0);
        let h = ((sel.height() * k).round() as u32).clamp(1, ih - y0);
        let mut out = image::imageops::crop_imm(&self.img, x0, y0, w, h).to_image();
        // a window picked by click — without the background in the rounded corners
        if let Some((_, shape)) = self.shape.as_ref().filter(|(r, _)| *r == sel) {
            cut_shape(&mut out, shape);
        }

        marks::bake(&mut out, &self.marks, |p| pos2(p.x * k - x0 as f32, p.y * k - y0 as f32), k);

        let path = crate::files::save_png(&out, &config::folder(), chrono::Local::now())?;
        arboard::Clipboard::new()?.set_image(arboard::ImageData {
            width: w as usize,
            height: h as usize,
            bytes: Cow::Borrowed(out.as_raw()),
        })?;
        Ok(path)
    }
}

/// Dims everything except `hole` and outlines it.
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

        // First frame: move to the screen we captured and take focus.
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
        let k = self.img.width() as f32 / screen.width(); // shot pixels per point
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
                // the window under the cursor, otherwise the whole screen
                let hover = ptr.map(|p| {
                    self.wins
                        .iter()
                        .find(|(r, _)| r.contains(p * k))
                        .map_or((screen, None), |(r, id)| (Rect::from_min_max(r.min / k, r.max / k), Some(*id)))
                });
                if let Some(pick) = &self.pick {
                    // Video: only a window or a screen, no arbitrary region.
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
                    // Inside the window we look for regions in the shot. Under the cursor — the smallest one,
                    // the wheel or the up/down arrows lead to larger ones and back to the window.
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
                    t("Запись видео: клик — окно · Enter — весь экран · Esc — отмена", "Video recording: click — window · Enter — whole screen · Esc — cancel")
                } else {
                    t("Потяните — область · Клик — область под курсором · Колёсико — крупнее/мельче · Enter — весь экран · Esc — отмена", "Drag — region · Click — region under the cursor · Wheel — larger/smaller · Enter — whole screen · Esc — cancel")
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
                    marks::paint(&clip, m, 1.0);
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
                    marks::paint(&clip, &m, 1.0);
                    if resp.drag_stopped() {
                        self.drag = None;
                        self.marks.push(m);
                    }
                }
                if undo {
                    self.marks.pop();
                }
                if resp.secondary_clicked() {
                    // right click — select again
                    self.marks.clear();
                    self.phase = Phase::Select;
                    self.shape = None;
                }

                // Toolbar: below the selection, if it doesn't fit — above it, otherwise inside.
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
                                marks::tool_buttons(ui, &mut self.tool);
                                ui.separator();
                                if ui.button(t("↩ Отменить", "↩ Undo")).on_hover_text(if cfg!(target_os = "macos") { "⌘Z" } else { "Ctrl+Z" }).clicked() {
                                    self.marks.pop();
                                }
                                ui.separator();
                                if ui.button(t("✔ Готово", "✔ Done")).on_hover_text(t("Enter — в буфер и в файл", "Enter — to the clipboard and to a file")).clicked() {
                                    done = Some(sel);
                                }
                                if ui.button(t("✖ Закрыть", "✖ Close")).on_hover_text("Esc").clicked() {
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

        // Self-test: select a region, place marks, save the overlay's look and the result.
        if let Some(path) = self.test.clone().filter(|_| !self.finished) {
            ctx.request_repaint();
            // SHOT_TEST_WIN — instead of a region take the topmost window, as if by click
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
            // ask on every frame until it arrives: the request is lost if the frame wasn't drawn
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
                    "screen {:?} mon {:?} k={k} windows {} top {:?}",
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
            // First hide the overlay, then write the file — this way the response is instant.
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            match self.finish(sel, k) {
                Ok(p) => {
                    eprintln!("saved: {}", p.display());
                    if self.quick && self.test.is_none() {
                        // the toast — as a separate process: this one is about to close
                        let _ = std::env::current_exe()
                            .and_then(|exe| std::process::Command::new(exe).arg("toast").spawn());
                    }
                }
                Err(e) => {
                    rfd::MessageDialog::new()
                        .set_title(t("Скриншот не сохранён", "Screenshot was not saved"))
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

/// A short toast at the bottom of the screen: shown for a second and disappears by itself.
pub fn toast(text: String) -> Result<(), Box<dyn Error>> {
    #[allow(non_snake_case)]
    let SIZE = [60.0 + 9.5 * text.chars().count() as f32, 44.0];
    let (cx, cy) = cursor_pos();
    let mut vb = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_active(false) // don't take focus from the window the person is working in
        .with_resizable(false)
        .with_inner_size(SIZE);
    if let Ok(m) = xcap::Monitor::from_point(cx, cy) {
        // xcap on macOS returns the screen already in logical points, on Windows — in pixels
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
            // keep long text up longer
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
            event_loop_builder: no_dock(false), // don't take the keyboard from another program's window
            ..Default::default()
        },
        Box::new(move |_| Ok(Box::new(Toast(std::time::Instant::now(), text)))),
    )?;
    Ok(())
}

/// The countdown digit before video recording: 5, 4, 3, 2, 1 — a second each, then `None`.
fn countdown_digit(elapsed_ms: u128) -> Option<u32> {
    (elapsed_ms < 5000).then(|| 5 - (elapsed_ms / 1000) as u32)
}

/// The countdown before video recording: a small window with a digit in the center of the screen, closes by itself.
pub fn countdown() -> Result<(), Box<dyn Error>> {
    const SIZE: [f32; 2] = [120.0, 120.0];
    let (cx, cy) = cursor_pos();
    let mut vb = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_always_on_top()
        .with_taskbar(false)
        .with_active(false) // meanwhile the person is clearing clutter off the screen — leave focus alone
        .with_resizable(false)
        .with_inner_size(SIZE);
    // Couldn't get the screen size — the window will land wherever, but the countdown will still run.
    let center = || -> Result<[f32; 2], Box<dyn Error>> {
        let m = xcap::Monitor::from_point(cx, cy)?;
        // xcap on macOS returns the screen already in logical points, on Windows — in pixels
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

/// Makes transparent everything that lies outside the window in `shape`. A shape of a different size
/// (the window is partly off the screen edge) is not applied.
fn cut_shape(out: &mut image::RgbaImage, shape: &image::RgbaImage) {
    if out.dimensions() != shape.dimensions() {
        return;
    }
    // The system returns the window together with its shadow: in the corners it is faint but not zero.
    // So we cut by a threshold instead of copying the transparency as is.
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
        shape.put_pixel(0, 0, Rgba([0, 0, 0, 0])); // window corner
        cut_shape(&mut out, &shape);
        assert_eq!(out.get_pixel(0, 0).0, [10, 20, 30, 0]);
        assert_eq!(out.get_pixel(1, 0).0, [10, 20, 30, 255]);
    }

    #[test]
    fn cut_shape_treats_faint_shadow_as_outside_and_translucent_body_as_inside() {
        let mut out = RgbaImage::from_pixel(2, 1, Rgba([10, 20, 30, 255]));
        let mut shape = RgbaImage::new(2, 1);
        shape.put_pixel(0, 0, Rgba([0, 0, 0, 33])); // window shadow in the corner
        shape.put_pixel(1, 0, Rgba([0, 0, 0, 200])); // translucent window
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
