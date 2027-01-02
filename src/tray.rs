use std::process::{Child, ChildStdin, Command, Stdio};

use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use winit::{
    application::ApplicationHandler,
    event::{StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::WindowId,
};

use crate::{config, lang::{self, t}, update};

/// A menu item label with the Ctrl+Alt+key shortcut, written the way this system writes it.
fn label(text: &str, key: char) -> String {
    if cfg!(target_os = "macos") {
        format!("{text}  ⌃⌥{key}")
    } else {
        format!("{text}\tCtrl+Alt+{key}")
    }
}

fn tooltip(recording: bool) -> String {
    let keys = |k| if cfg!(target_os = "macos") { format!("⌃⌥{k}") } else { format!("Ctrl+Alt+{k}") };
    if recording {
        t("Идёт запись — {}, чтобы остановить", "Recording — {} to stop").replace("{}", &keys('R'))
    } else {
        t("Скриншот — клик или {}", "Screenshot — click or {}").replace("{}", &keys('S'))
    }
}

/// Whether video recording is available: always on Windows, on macOS since version 15.
fn has_video() -> bool {
    #[cfg(target_os = "macos")]
    return crate::mac::video_supported();
    #[cfg(not(target_os = "macos"))]
    cfg!(windows)
}

fn video_label(recording: bool) -> String {
    label(if recording { t("Остановить запись", "Stop recording") } else { t("Записать видео", "Record video") }, 'R')
}

enum Ev {
    Shot,
    Video,
    View,
    VideoDone,
    Update(String), // a new version was found
    UpdateFailed,
    Quit,
    Menu(String),
}

struct App {
    proxy: EventLoopProxy<Ev>,
    tray: Option<TrayIcon>,
    hotkeys: Option<GlobalHotKeyManager>,
    menu: Option<Menu>,
    video_item: Option<MenuItem>,
    update_item: Option<MenuItem>,
    shot: Option<Child>,
    viewer: Option<(Child, ChildStdin)>, // a line on stdin is a request to come to the front
    video_running: bool,
    video_stdin: Option<ChildStdin>, // closing it means stopping the recording
}

fn spawn(mode: &str) -> std::io::Result<Command> {
    let mut c = Command::new(std::env::current_exe()?);
    c.arg(mode);
    Ok(c)
}

impl App {
    fn shot(&mut self) {
        if let Some(c) = &mut self.shot {
            if matches!(c.try_wait(), Ok(None)) {
                return; // the previous shot is still open
            }
        }
        self.shot = spawn("capture").and_then(|mut c| c.spawn()).ok();
    }

    /// Opens the viewer window; if it is already open — asks it to come to the front.
    fn view(&mut self) {
        use std::io::Write;
        if let Some((child, stdin)) = &mut self.viewer
            && matches!(child.try_wait(), Ok(None))
            && stdin.write_all(b"\n").and_then(|()| stdin.flush()).is_ok()
        {
            return;
        }
        // there is no window or it has just closed — open it again
        self.viewer = spawn("view")
            .and_then(|mut c| c.stdin(Stdio::piped()).spawn())
            .ok()
            .and_then(|mut c| c.stdin.take().map(|stdin| (c, stdin)));
    }

    /// The first call starts the recording, the second one stops it.
    fn video(&mut self) {
        if self.video_running {
            self.video_stdin = None;
            return;
        }
        let Ok(mut child) = spawn("video").and_then(|mut c| c.stdin(Stdio::piped()).spawn()) else {
            return;
        };
        self.video_stdin = child.stdin.take();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = child.wait();
            let _ = proxy.send_event(Ev::VideoDone);
        });
        self.set_recording(true);
    }

    fn set_recording(&mut self, on: bool) {
        self.video_running = on;
        if let Some(t) = &self.tray {
            // on macOS the regular icon is a template one, while the red one during recording is not
            #[cfg(target_os = "macos")]
            let _ = if on { t.set_icon(Some(icon(on))) } else { t.set_icon_templated(Some(icon(on))) };
            #[cfg(not(target_os = "macos"))]
            let _ = t.set_icon(Some(icon(on)));
            let _ = t.set_tooltip(Some(tooltip(on)));
        }
        if let Some(i) = &self.video_item {
            i.set_text(video_label(on));
        }
    }
}

impl ApplicationHandler<Ev> for App {
    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if cause != StartCause::Init {
            return;
        }
        let menu = Menu::new();
        let _ = menu.append_items(&[
            &MenuItem::with_id("shot", label(t("Скриншот", "Screenshot"), 'S'), true, None),
            // the setting is stored as "editor enabled", so the checkmark is its negation
            &CheckMenuItem::with_id("editor", t("Без пометок — сразу в буфер", "No marks — straight to the clipboard"), true, !config::flag("editor"), None),
            &PredefinedMenuItem::separator(),
        ]);
        if has_video() {
            let video = MenuItem::with_id("video", video_label(false), true, None);
            let _ = menu.append_items(&[
                &video,
                &CheckMenuItem::with_id("mic", t("Писать микрофон", "Record microphone"), true, config::flag("mic"), None),
                &CheckMenuItem::with_id("sys", t("Писать звук системы", "Record system sound"), true, config::flag("sys"), None),
            ]);
            self.video_item = Some(video);
        }
        let _ = menu.append_items(&[
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("view", label(t("Просмотр снимков", "View screenshots"), 'V'), true, None),
            &MenuItem::with_id("open", t("Открыть папку", "Open folder"), true, None),
            &MenuItem::with_id("folder", t("Выбрать папку…", "Choose folder…"), true, None),
            &PredefinedMenuItem::separator(),
            // a greyed-out line: it only shows the version
            // switches to the other language; named in that language so that it can be found
            &MenuItem::with_id("lang", t("English", "Русский"), true, None),
            &MenuItem::new(format!("{} {}", t("Версия", "Version"), env!("CARGO_PKG_VERSION")), false, None),
            &MenuItem::with_id("quit", t("Выход", "Quit"), true, None),
        ]);
        let builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(false)
            .with_tooltip(tooltip(false));
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(icon(false));
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(icon(false));
        self.tray = builder.build().ok();

        self.menu = Some(menu);

        // Once a day we ask GitHub about a new version (only for an installed copy).
        if update::installed() {
            let proxy = self.proxy.clone();
            std::thread::spawn(move || {
                loop {
                    if let Some(v) = update::newer() {
                        let _ = proxy.send_event(Ev::Update(v));
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(24 * 3600));
                }
            });
        }

        // If the shortcut is taken by another program — clicking the icon and the menu still remain.
        if let Ok(m) = GlobalHotKeyManager::new() {
            let mods = Some(Modifiers::CONTROL | Modifiers::ALT);
            let (shot, video) = (HotKey::new(mods, Code::KeyS), HotKey::new(mods, Code::KeyR));
            let view = HotKey::new(mods, Code::KeyV);
            let _ = m.register(shot);
            let _ = m.register(view);
            if has_video() {
                let _ = m.register(video);
            }
            let proxy = self.proxy.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                if e.state == HotKeyState::Pressed {
                    let _ = proxy.send_event(if e.id == video.id() {
                        Ev::Video
                    } else if e.id == view.id() {
                        Ev::View
                    } else {
                        Ev::Shot
                    });
                }
            }));
            self.hotkeys = Some(m);
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: Ev) {
        // let the tray menu disappear from the screen before capturing anything
        let menu_gone = || std::thread::sleep(std::time::Duration::from_millis(250));
        match ev {
            Ev::Shot => self.shot(),
            Ev::Video => self.video(),
            Ev::View => self.view(),
            Ev::VideoDone => {
                self.video_stdin = None;
                self.set_recording(false);
            }
            Ev::Update(v) => {
                if self.update_item.is_none() {
                    let item = MenuItem::with_id("update", t("Обновить до {}", "Update to {}").replace("{}", &v), true, None);
                    if let Some(m) = &self.menu {
                        let _ = m.prepend_items(&[&item, &PredefinedMenuItem::separator()]);
                    }
                    self.update_item = Some(item);
                    let _ = spawn("toast")
                        .and_then(|mut c| c.arg(t("Есть обновление {} — в меню значка", "Update {} is available — see the icon menu").replace("{}", &v)).spawn());
                }
            }
            Ev::UpdateFailed => {
                if let Some(i) = &self.update_item {
                    i.set_text(t("Обновить (повторить)", "Update (retry)"));
                    i.set_enabled(true);
                }
            }
            Ev::Quit => el.exit(),
            Ev::Menu(id) => match id.as_str() {
                // install only on click: download the installer and make way for it
                "update" => {
                    if let Some(i) = &self.update_item {
                        i.set_text(t("Обновление скачивается…", "Downloading the update…"));
                        i.set_enabled(false);
                    }
                    let proxy = self.proxy.clone();
                    std::thread::spawn(move || match update::install() {
                        Ok(()) => {
                            let _ = proxy.send_event(Ev::Quit);
                        }
                        Err(e) => {
                            rfd::MessageDialog::new()
                                .set_title(t("Обновление не установлено", "The update was not installed"))
                                .set_description(e.to_string())
                                .show();
                            let _ = proxy.send_event(Ev::UpdateFailed);
                        }
                    });
                }
                "shot" => {
                    menu_gone();
                    self.shot();
                }
                "video" => {
                    menu_gone();
                    self.video();
                }
                "view" => self.view(),
                // the menu toggles the checkmark itself; we remember the new value
                "mic" | "sys" | "editor" => config::set_flag(&id, !config::flag(&id)),
                "open" => {
                    let dir = config::folder();
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = crate::viewer::open_in_system(&dir);
                }
                "folder" => {
                    if let Some(dir) = rfd::FileDialog::new()
                        .set_directory(config::folder())
                        .pick_folder()
                    {
                        config::set_folder(&dir);
                    }
                }
                // the menu is built once, so after a switch the tray starts itself anew
                "lang" => {
                    lang::switch();
                    self.video_stdin = None; // a recording in progress finishes by itself
                    let _ = spawn("restart").and_then(|mut c| c.spawn());
                    el.exit();
                }
                "quit" => {
                    self.video_stdin = None; // the recording, if running, will finish by itself
                    el.exit();
                }
                _ => {}
            },
        }
    }

    fn resumed(&mut self, _: &ActiveEventLoop) {}
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

pub fn run() {
    let mut builder = EventLoop::<Ev>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        // we live only in the menu bar: no Dock icon and no menu of our own at the top
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(false);
    }
    let el = builder.build().unwrap();
    el.set_control_flow(ControlFlow::Wait);

    let p = el.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |e| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = e
        {
            let _ = p.send_event(Ev::Shot);
        }
    }));
    let p = el.create_proxy();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
        let _ = p.send_event(Ev::Menu(e.id.0));
    }) as std::sync::Arc<dyn Fn(MenuEvent) + Send + Sync>));

    let mut app = App {
        proxy: el.create_proxy(),
        tray: None,
        hotkeys: None,
        menu: None,
        video_item: None,
        update_item: None,
        shot: None,
        viewer: None,
        video_running: false,
        video_stdin: None,
    };
    let _ = el.run_app(&mut app);
}

/// In the macOS menu bar the icon is a template one: the system itself colors it for the light and dark theme.
const TEMPLATE: bool = cfg!(target_os = "macos");

/// The icon side in pixels. In the macOS menu bar we draw it at 18 points — on Retina
/// that is 36 pixels, pixel for pixel. Without a scale given, the system treats
/// an image pixel as a point and stretches the image to the menu bar height.
const ICON: u32 = if cfg!(target_os = "macos") { 36 } else { 32 };

/// We draw the icon in code so as not to carry a file around: a red circle in a white ring,
/// during recording — solid red. The template one — the same drawing in black.
/// The edges are smoothed: a pixel's opacity is the share of it covered by the shape.
fn icon_px(recording: bool, template: bool) -> Vec<u8> {
    const RED: [u8; 3] = [230, 30, 30];
    let (dot, ring) = if template {
        ([0, 0, 0], [0, 0, 0])
    } else if recording {
        (RED, RED)
    } else {
        (RED, [255, 255, 255])
    };
    let n = ICON as f32;
    let u = n / 32.0; // the radii are given for a 32×32 icon
    let inside = |d: f32, r: f32| (r * u - d + 0.5).clamp(0.0, 1.0); // coverage by a circle of radius r
    let mut px = Vec::with_capacity((ICON * ICON * 4) as usize);
    for y in 0..ICON {
        for x in 0..ICON {
            let d = (x as f32 + 0.5 - n / 2.0).hypot(y as f32 + 0.5 - n / 2.0);
            let (a_dot, a_ring) = if recording {
                (inside(d, 15.0), 0.0)
            } else {
                (inside(d, 8.0), inside(d, 15.0) * (1.0 - inside(d, 11.0)))
            };
            let (rgb, a) = if a_dot >= a_ring { (dot, a_dot) } else { (ring, a_ring) };
            px.extend_from_slice(&[rgb[0], rgb[1], rgb[2], (a * 255.0).round() as u8]);
        }
    }
    px
}

fn icon(recording: bool) -> Icon {
    Icon::from_rgba_with_scale(icon_px(recording, TEMPLATE && !recording), ICON, ICON, 2.0).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_label_per_platform() {
        let l = label("Просмотр снимков", 'V');
        if cfg!(target_os = "macos") {
            assert_eq!(l, "Просмотр снимков  ⌃⌥V");
        } else {
            assert_eq!(l, "Просмотр снимков\tCtrl+Alt+V");
        }
    }

    #[test]
    fn label_per_platform() {
        let l = label("Скриншот", 'S');
        if cfg!(target_os = "macos") {
            assert_eq!(l, "Скриншот  ⌃⌥S");
        } else {
            assert_eq!(l, "Скриншот\tCtrl+Alt+S");
        }
    }

    #[test]
    fn template_icon_is_black_with_alpha() {
        let px = icon_px(false, true);
        assert_eq!(px.len(), (ICON * ICON * 4) as usize);
        assert!(px.chunks(4).all(|p| p[..3] == [0, 0, 0]));
        assert!(px.chunks(4).any(|p| p[3] == 255) && px.chunks(4).any(|p| p[3] == 0));
    }

    #[test]
    fn icon_edges_are_smoothed() {
        let px = icon_px(false, true);
        assert!(px.chunks(4).any(|p| p[3] > 0 && p[3] < 255));
    }

    #[test]
    fn recording_icon_is_red() {
        let px = icon_px(true, false);
        let mid = (ICON / 2 * ICON + ICON / 2) as usize;
        assert_eq!(&px[mid * 4..][..4], &[230, 30, 30, 255]);
    }
}
