#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
#[cfg(target_os = "macos")]
mod mac;
mod overlay;
mod regions;
#[cfg(windows)]
mod record;
#[cfg(target_os = "macos")]
#[path = "record_mac.rs"]
mod record;
mod tray;
mod update;

// Без аргументов — значок в трее. Трей запускает сам себя с аргументом:
// `capture` — один снимок, `video` — выбор цели и запись до закрытия stdin,
// `countdown` — отсчёт перед записью, `toast` — короткое оповещение, `update` — поставить последний релиз.
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("capture") => {
            if let Err(e) = overlay::run(false) {
                eprintln!("{e}");
            }
        }
        Some("video") => video(),
        Some("toast") => {
            let text = std::env::args().nth(2);
            let _ = overlay::toast(text.unwrap_or_else(|| "Скопировано в буфер".into()));
        }
        Some("countdown") => {
            let _ = overlay::countdown();
        }
        // обновление сразу, без меню: то же, что пункт «Обновить до …»
        Some("update") => {
            if let Err(e) = update::install() {
                eprintln!("{e}");
            }
        }
        _ => tray::run(),
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn video() {
    // SHOT_TEST — самопроверка: пишем весь экран без вопросов.
    let target = if std::env::var("SHOT_TEST").is_ok() {
        // SHOT_TEST_WIN=номер окна — пишем это окно
        match std::env::var("SHOT_TEST_WIN").ok().and_then(|id| id.parse().ok()) {
            Some(id) => overlay::Target::Window(id),
            None => overlay::Target::Monitor(0, 0),
        }
    } else {
        match overlay::run(true) {
            Ok(Some(t)) => t,
            _ => return,
        }
    };
    // даём оверлею исчезнуть с экрана
    std::thread::sleep(std::time::Duration::from_millis(200));
    match record::run(target, config::flag("mic"), config::flag("sys")) {
        Ok(path) => {
            eprintln!("сохранено: {}", path.display());
            // показываем файл в папке
            #[cfg(windows)]
            let _ = std::process::Command::new("explorer")
                .arg(format!("/select,{}", path.display()))
                .spawn();
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open").arg("-R").arg(&path).spawn();
        }
        Err(e) => {
            eprintln!("{e}");
            rfd::MessageDialog::new()
                .set_title("Видео не записано")
                .set_description(e.to_string())
                .show();
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn video() {}
