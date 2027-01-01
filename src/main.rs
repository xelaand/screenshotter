#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
#[cfg(target_os = "macos")]
mod mac;
mod overlay;
#[cfg(windows)]
mod record;
mod tray;
mod update;

// Без аргументов — значок в трее. Трей запускает сам себя с аргументом:
// `capture` — один снимок, `video` — выбор цели и запись до закрытия stdin,
// `toast` — короткое оповещение.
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
        _ => tray::run(),
    }
}

#[cfg(windows)]
fn video() {
    // SHOT_TEST — самопроверка: пишем весь экран без вопросов.
    let target = if std::env::var("SHOT_TEST").is_ok() {
        overlay::Target::Monitor(0, 0)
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
            let _ = std::process::Command::new("explorer")
                .arg(format!("/select,{}", path.display()))
                .spawn();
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

#[cfg(not(windows))]
fn video() {} // TODO(mac): запись через ScreenCaptureKit
