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

const VIDEO_START: &str = "Записать видео\tCtrl+Alt+R";
const VIDEO_STOP: &str = "Остановить запись\tCtrl+Alt+R";

enum Ev {
    Shot,
    Video,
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
            let _ = t.set_icon(Some(icon(on)));
            let _ = t.set_tooltip(Some(if on {
                "Идёт запись — Ctrl+Alt+R, чтобы остановить"
            } else {
                "Скриншот — клик или Ctrl+Alt+S"
            }));
        }
        if let Some(i) = &self.video_item {
            i.set_text(if on { VIDEO_STOP } else { VIDEO_START });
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
            &MenuItem::with_id("shot", "Скриншот\tCtrl+Alt+S", true, None),
            // настройка хранится как «редактор включён», поэтому галочка — её отрицание
            &CheckMenuItem::with_id("editor", "Без пометок — сразу в буфер", true, !config::flag("editor"), None),
            &PredefinedMenuItem::separator(),
        ]);
        if cfg!(windows) {
            let video = MenuItem::with_id("video", VIDEO_START, true, None);
            let _ = menu.append_items(&[
                &video,
                &CheckMenuItem::with_id("mic", "Писать микрофон", true, config::flag("mic"), None),
                &CheckMenuItem::with_id("sys", "Писать звук системы", true, config::flag("sys"), None),
            ]);
            self.video_item = Some(video);
        }
        let _ = menu.append_items(&[
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("open", "Открыть папку", true, None),
            &MenuItem::with_id("folder", "Выбрать папку…", true, None),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("quit", "Выход", true, None),
        ]);
        self.tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(false)
            .with_tooltip("Скриншот — клик или Ctrl+Alt+S")
            .with_icon(icon(false))
            .build()
            .ok();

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
            let _ = m.register(shot);
            let _ = m.register(video);
            let proxy = self.proxy.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                if e.state == HotKeyState::Pressed {
                    let _ = proxy.send_event(if e.id == video.id() { Ev::Video } else { Ev::Shot });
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
    let el = EventLoop::<Ev>::with_user_event().build().unwrap();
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
        video_running: false,
        video_stdin: None,
    };
    let _ = el.run_app(&mut app);
}

/// Значок рисуем кодом, чтобы не таскать файл: красный круг в белом кольце,
/// во время записи — сплошной красный.
fn icon(recording: bool) -> Icon {
    const N: i32 = 32;
    const RED: [u8; 4] = [230, 30, 30, 255];
    let mut px = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let d = (((x - N / 2).pow(2) + (y - N / 2).pow(2)) as f32).sqrt();
            px.extend_from_slice(&match d {
                d if d < 8.0 => RED,
                d if d < 11.0 && !recording => [0, 0, 0, 0],
                d if d < 15.0 => if recording { RED } else { [255, 255, 255, 255] },
                _ => [0, 0, 0, 0],
            });
        }
    }
    Icon::from_rgba(px, N as u32, N as u32).unwrap()
}
