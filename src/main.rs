#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
#[cfg(target_os = "macos")]
mod mac;
mod files;
mod marks;
mod overlay;
mod regions;
#[cfg(windows)]
mod record;
#[cfg(target_os = "macos")]
#[path = "record_mac.rs"]
mod record;
mod thumbs;
mod tray;
mod update;
mod viewer;

// Без аргументов — значок в трее. Трей запускает сам себя с аргументом:
// `capture` — один снимок, `video` — выбор цели и запись до закрытия stdin,
// `view` — окно просмотра папки снимков, `countdown` — отсчёт перед записью, `toast` — короткое оповещение, `update` — поставить последний релиз.
fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("capture") => {
            if let Err(e) = overlay::run(false) {
                eprintln!("{e}");
            }
        }
        Some("video") => video(),
        Some("view") => {
            if let Err(e) = viewer::run() {
                eprintln!("{e}");
            }
        }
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
    if std::env::var("SHOT_TEST").is_err() && !wait_countdown() {
        return;
    }
    // даём окну отсчёта исчезнуть с экрана
    std::thread::sleep(std::time::Duration::from_millis(200));
    // «стоп» сразу после последней цифры — тоже отмена, а не запись в долю секунды
    if CANCELLED.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    match record::run(target, config::flag("mic"), config::flag("sys")) {
        Ok(path) => {
            eprintln!("сохранено: {}", path.display());
            // показываем файл в папке
            #[cfg(windows)]
            let _ = {
                use std::os::windows::process::CommandExt;
                std::process::Command::new("explorer").raw_arg(select_arg(&path)).spawn()
            };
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

/// Параметр explorer «показать файл в папке». Путь в кавычках: без них запятая
/// в пути режет его на части, и открывается не та папка.
#[cfg(windows)]
fn select_arg(path: &std::path::Path) -> String {
    format!("/select,\"{}\"", path.display())
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn select_arg_quotes_path_with_comma() {
        let arg = super::select_arg(std::path::Path::new(r"C:\a,b\видео 1.mp4"));
        assert_eq!(arg, "/select,\"C:\\a,b\\видео 1.mp4\"");
    }
}

/// Трей закрыл stdin, пока запись ещё не началась.
#[cfg(any(windows, target_os = "macos"))]
static CANCELLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Показывает отсчёт перед записью и ждёт его конца. `false` — запись отменили:
/// трей закрыл stdin, не дожидаясь нуля.
#[cfg(any(windows, target_os = "macos"))]
fn wait_countdown() -> bool {
    use std::sync::atomic::Ordering;
    let child = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .arg("countdown")
            .stdin(std::process::Stdio::null())
            .spawn()
    });
    // отсчёт не запустился — пишем сразу, видео важнее
    let Ok(mut child) = child else { return true };
    std::thread::spawn(|| {
        let _ = std::io::stdin().read_line(&mut String::new());
        CANCELLED.store(true, Ordering::Relaxed);
    });
    loop {
        if CANCELLED.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        if !matches!(child.try_wait(), Ok(None)) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn video() {}
