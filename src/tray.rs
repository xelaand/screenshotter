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

use crate::{config, update};

/// Подпись пункта меню с сочетанием Ctrl+Alt+клавиша, как его пишут в этой системе.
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
        format!("Идёт запись — {}, чтобы остановить", keys('R'))
    } else {
        format!("Скриншот — клик или {}", keys('S'))
    }
}

/// Есть ли запись видео: на Windows всегда, на macOS с 15-й версии.
fn has_video() -> bool {
    #[cfg(target_os = "macos")]
    return crate::mac::video_supported();
    #[cfg(not(target_os = "macos"))]
    cfg!(windows)
}

fn video_label(recording: bool) -> String {
    label(if recording { "Остановить запись" } else { "Записать видео" }, 'R')
}

enum Ev {
    Shot,
    Video,
    View,
    VideoDone,
    Update(String), // найдена новая версия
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
    viewer: Option<(Child, ChildStdin)>, // строка в stdin — просьба выйти вперёд
    video_running: bool,
    video_stdin: Option<ChildStdin>, // закрыть — значит остановить запись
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
                return; // предыдущий снимок ещё открыт
            }
        }
        self.shot = spawn("capture").and_then(|mut c| c.spawn()).ok();
    }

    /// Открывает окно просмотра снимков; если оно уже открыто — просит его выйти вперёд.
    fn view(&mut self) {
        use std::io::Write;
        if let Some((child, stdin)) = &mut self.viewer
            && matches!(child.try_wait(), Ok(None))
            && stdin.write_all(b"\n").and_then(|()| stdin.flush()).is_ok()
        {
            return;
        }
        // окна нет или оно только что закрылось — открываем заново
        self.viewer = spawn("view")
            .and_then(|mut c| c.stdin(Stdio::piped()).spawn())
            .ok()
            .and_then(|mut c| c.stdin.take().map(|stdin| (c, stdin)));
    }

    /// Первый вызов начинает запись, второй — останавливает.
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
            // на macOS обычный значок шаблонный, а красный при записи — нет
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
            &MenuItem::with_id("shot", label("Скриншот", 'S'), true, None),
            // настройка хранится как «редактор включён», поэтому галочка — её отрицание
            &CheckMenuItem::with_id("editor", "Без пометок — сразу в буфер", true, !config::flag("editor"), None),
            &PredefinedMenuItem::separator(),
        ]);
        if has_video() {
            let video = MenuItem::with_id("video", video_label(false), true, None);
            let _ = menu.append_items(&[
                &video,
                &CheckMenuItem::with_id("mic", "Писать микрофон", true, config::flag("mic"), None),
                &CheckMenuItem::with_id("sys", "Писать звук системы", true, config::flag("sys"), None),
            ]);
            self.video_item = Some(video);
        }
        let _ = menu.append_items(&[
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("view", label("Просмотр снимков", 'V'), true, None),
            &MenuItem::with_id("open", "Открыть папку", true, None),
            &MenuItem::with_id("folder", "Выбрать папку…", true, None),
            &PredefinedMenuItem::separator(),
            // серая строка: только показывает версию
            &MenuItem::new(concat!("Версия ", env!("CARGO_PKG_VERSION")), false, None),
            &MenuItem::with_id("quit", "Выход", true, None),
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

        // Раз в сутки спрашиваем GitHub о новой версии (только у установленной копии).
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

        // Если сочетание занято другой программой — остаются клик по значку и меню.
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
        // даём меню трея исчезнуть с экрана, прежде чем что-то снимать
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
                    let item = MenuItem::with_id("update", format!("Обновить до {v}"), true, None);
                    if let Some(m) = &self.menu {
                        let _ = m.prepend_items(&[&item, &PredefinedMenuItem::separator()]);
                    }
                    self.update_item = Some(item);
                    let _ = spawn("toast")
                        .and_then(|mut c| c.arg(format!("Есть обновление {v} — в меню значка")).spawn());
                }
            }
            Ev::UpdateFailed => {
                if let Some(i) = &self.update_item {
                    i.set_text("Обновить (повторить)");
                    i.set_enabled(true);
                }
            }
            Ev::Quit => el.exit(),
            Ev::Menu(id) => match id.as_str() {
                // ставим только по клику: скачиваем установщик и уступаем ему место
                "update" => {
                    if let Some(i) = &self.update_item {
                        i.set_text("Обновление скачивается…");
                        i.set_enabled(false);
                    }
                    let proxy = self.proxy.clone();
                    std::thread::spawn(move || match update::install() {
                        Ok(()) => {
                            let _ = proxy.send_event(Ev::Quit);
                        }
                        Err(e) => {
                            rfd::MessageDialog::new()
                                .set_title("Обновление не установлено")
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
                // галочку меню переключает само; запоминаем новое значение
                "mic" | "sys" | "editor" => config::set_flag(&id, !config::flag(&id)),
                "open" => {
                    let dir = config::folder();
                    let _ = std::fs::create_dir_all(&dir);
                    let opener = if cfg!(windows) { "explorer" } else { "open" };
                    let _ = Command::new(opener).arg(dir).spawn();
                }
                "folder" => {
                    if let Some(dir) = rfd::FileDialog::new()
                        .set_directory(config::folder())
                        .pick_folder()
                    {
                        config::set_folder(&dir);
                    }
                }
                "quit" => {
                    self.video_stdin = None; // запись, если идёт, завершится сама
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
        // живём только в строке меню: без значка в Dock и своего меню сверху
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

/// В строке меню macOS значок шаблонный: система сама красит его под светлую и тёмную тему.
const TEMPLATE: bool = cfg!(target_os = "macos");

/// Сторона значка в пикселях. В строке меню macOS рисуем его в 18 точек — на ретине
/// это 36 пикселей, пиксель в пиксель. Без указания масштаба система считает
/// пиксель картинки точкой и растягивает её до высоты строки меню.
const ICON: u32 = if cfg!(target_os = "macos") { 36 } else { 32 };

/// Значок рисуем кодом, чтобы не таскать файл: красный круг в белом кольце,
/// во время записи — сплошной красный. Шаблонный — тот же рисунок чёрным.
/// Края сглажены: прозрачность пикселя — доля, на которую его накрывает фигура.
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
    let u = n / 32.0; // радиусы заданы для значка 32×32
    let inside = |d: f32, r: f32| (r * u - d + 0.5).clamp(0.0, 1.0); // покрытие кругом радиуса r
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
