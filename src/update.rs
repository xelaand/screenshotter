//! Обновление с GitHub. Сеть — через системный `curl`, чтобы не тащить HTTP-библиотеку.

use std::{io, process::Command};

const REPO: &str = "xelaand/screenshotter";

fn curl() -> Command {
    let mut c = Command::new("curl");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: без мелькающей консоли
    }
    c.args(["-sfL", "-H", "User-Agent: screenshotter"]);
    c
}

/// Приложение, из которого запущен этот файл, если его можно заменить на месте.
/// Копию на образе диска и временную копию, в которую macOS переносит программу,
/// запущенную прямо из «Загрузок», не трогаем.
#[cfg(target_os = "macos")]
fn bundle_of(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let app = exe.parent().filter(|d| d.ends_with("Contents/MacOS"))?.parent()?.parent()?;
    let fixed = !app.starts_with("/Volumes") && !app.components().any(|c| c.as_os_str() == "AppTranslocation");
    (fixed && app.extension().is_some_and(|e| e == "app")).then(|| app.to_path_buf())
}

/// Обновляем только установленную копию: приложение в постоянной папке.
#[cfg(target_os = "macos")]
pub fn installed() -> bool {
    std::env::current_exe().is_ok_and(|exe| bundle_of(&exe).is_some())
}

/// Обновляем только установленную копию: рядом с ней лежит деинсталлятор.
#[cfg(not(target_os = "macos"))]
pub fn installed() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.join("unins000.exe").exists()))
        .unwrap_or(false)
}

fn parse(v: &str) -> Vec<u32> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// Версия последнего релиза, если она новее текущей.
pub fn newer() -> Option<String> {
    let out = curl()
        .args(["-m", "15"])
        .arg(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // ... "tag_name": "v0.2.0", ...
    let rest = text.split("\"tag_name\"").nth(1)?;
    let tag = rest.split('"').nth(1)?;
    let ver = tag.trim_start_matches('v');
    (parse(ver) > parse(env!("CARGO_PKG_VERSION"))).then(|| ver.to_string())
}

/// Скачивает образ диска последнего релиза, заменяет приложение на месте и запускает новую версию.
/// Вызывающий после этого завершает программу.
#[cfg(target_os = "macos")]
pub fn install() -> io::Result<()> {
    let run = |cmd: &mut Command, what: &str| match cmd.output() {
        Ok(o) if o.status.success() => Ok(()),
        _ => Err(io::Error::other(what.to_string())),
    };
    let app = std::env::current_exe()
        .ok()
        .and_then(|exe| bundle_of(&exe))
        .ok_or_else(|| io::Error::other("обновляется только приложение из папки «Программы»"))?;

    let tmp = std::env::temp_dir().join(format!("screenshotter-update-{}", std::process::id()));
    let (dmg, disk) = (tmp.join("Screenshotter.dmg"), tmp.join("disk"));
    std::fs::create_dir_all(&tmp)?;
    run(
        curl().args(["-m", "300", "-o"]).arg(&dmg).arg(format!(
            "https://github.com/{REPO}/releases/latest/download/Screenshotter.dmg"
        )),
        "не удалось скачать обновление",
    )?;

    // Новую версию кладём рядом со старой, а не сразу на её место:
    // если что-то пойдёт не так, рабочая программа останется нетронутой.
    let (new, old) = (app.with_extension("app.new"), app.with_extension("app.old"));
    let _ = std::fs::remove_dir_all(&new);
    run(
        Command::new("hdiutil").args(["attach", "-nobrowse", "-readonly", "-mountpoint"]).arg(&disk).arg(&dmg),
        "не удалось открыть скачанный образ",
    )?;
    let copied = run(
        Command::new("ditto").arg(disk.join("Screenshotter.app")).arg(&new),
        "не удалось скопировать новую версию (нет прав на папку с программой?)",
    );
    let _ = Command::new("hdiutil").arg("detach").arg(&disk).arg("-force").output();
    let _ = std::fs::remove_dir_all(&tmp);
    copied.and_then(|_| {
        run(Command::new("codesign").args(["--verify", "--deep"]).arg(&new), "скачанная версия повреждена")
    })
    .inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&new);
    })?;

    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(&app, &old)?;
    if let Err(e) = std::fs::rename(&new, &app) {
        let _ = std::fs::rename(&old, &app); // возвращаем старую на место
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&old);

    // запускаем новую версию чуть позже, когда эта уже закроется
    Command::new("sh").args(["-c", "sleep 1; open \"$0\""]).arg(&app).spawn()?;
    Ok(())
}

/// Скачивает установщик последнего релиза и запускает его без вопросов.
/// Установщик сам закроет программу и запустит новую версию.
#[cfg(not(target_os = "macos"))]
pub fn install() -> io::Result<()> {
    let setup = std::env::temp_dir().join("screenshotter-setup.exe");
    let ok = curl()
        .args(["-m", "300", "-o"])
        .arg(&setup)
        .arg(format!(
            "https://github.com/{REPO}/releases/latest/download/screenshotter-setup.exe"
        ))
        .status()?
        .success();
    if !ok {
        return Err(io::Error::other("не удалось скачать обновление"));
    }
    Command::new(setup)
        .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
        .spawn()?;
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn finds_the_app_the_binary_runs_from() {
        let exe = Path::new("/Applications/Screenshotter.app/Contents/MacOS/screenshotter");
        assert_eq!(bundle_of(exe), Some("/Applications/Screenshotter.app".into()));
    }

    #[test]
    fn bare_binary_is_not_updated() {
        assert_eq!(bundle_of(Path::new("/Users/me/screenshotter/target/release/screenshotter")), None);
    }

    #[test]
    fn app_run_from_the_disk_image_or_a_temporary_copy_is_not_updated() {
        let dmg = Path::new("/Volumes/Screenshotter/Screenshotter.app/Contents/MacOS/screenshotter");
        assert_eq!(bundle_of(dmg), None);
        let moved = Path::new(
            "/private/var/folders/ab/T/AppTranslocation/1F2E/d/Screenshotter.app/Contents/MacOS/screenshotter",
        );
        assert_eq!(bundle_of(moved), None);
    }
}
