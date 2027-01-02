#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
#[cfg(target_os = "macos")]
mod mac;
mod files;
mod lang;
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

// No arguments — the tray icon. The tray launches itself with an argument:
// `capture` — a single shot, `video` — picking the target and recording until stdin is closed,
// `view` — the viewer window for the screenshots folder, `countdown` — the countdown before recording, `toast` — a short toast, `update` — install the latest release.
use lang::t;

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
            let _ = overlay::toast(text.unwrap_or_else(|| t("Скопировано в буфер", "Copied to clipboard").into()));
        }
        Some("countdown") => {
            let _ = overlay::countdown();
        }
        // update right away, without the menu: the same as the "Update to …" item
        Some("update") => {
            if let Err(e) = update::install() {
                eprintln!("{e}");
            }
        }
        // the tray restarts itself after a language switch: give the old one time to exit and free the hotkeys
        Some("restart") => {
            std::thread::sleep(std::time::Duration::from_millis(700));
            tray::run();
        }
        _ => tray::run(),
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn video() {
    // SHOT_TEST — self-test: record the whole screen without asking.
    let target = if std::env::var("SHOT_TEST").is_ok() {
        // SHOT_TEST_WIN=window id — record that window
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
    // let the countdown window disappear from the screen
    std::thread::sleep(std::time::Duration::from_millis(200));
    // a "stop" right after the last digit is also a cancel, not a split-second recording
    if CANCELLED.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    match record::run(target, config::flag("mic"), config::flag("sys")) {
        Ok(path) => {
            eprintln!("saved: {}", path.display());
            // show the file in its folder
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
                .set_title(t("Видео не записано", "Video was not recorded"))
                .set_description(e.to_string())
                .show();
        }
    }
}

/// The explorer argument "show the file in its folder". The path is quoted: without quotes a comma
/// in the path splits it into parts, and the wrong folder opens.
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

/// The tray closed stdin before the recording had started.
#[cfg(any(windows, target_os = "macos"))]
static CANCELLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Shows the countdown before recording and waits for it to end. `false` — the recording was cancelled:
/// the tray closed stdin without waiting for zero.
#[cfg(any(windows, target_os = "macos"))]
fn wait_countdown() -> bool {
    use std::sync::atomic::Ordering;
    let child = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .arg("countdown")
            .stdin(std::process::Stdio::null())
            .spawn()
    });
    // the countdown didn't start — record right away, the video matters more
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
