//! Updating from GitHub. Networking goes through the system `curl`, so as not to pull in an HTTP library.

use std::{io, process::Command};

use crate::lang::t;

const REPO: &str = "xelaand/screenshotter";

fn curl() -> Command {
    let mut c = Command::new("curl");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no flashing console
    }
    c.args(["-sfL", "-H", "User-Agent: screenshotter"]);
    c
}

/// The app this binary is run from, if it can be replaced in place.
/// A copy on a disk image and the temporary copy macOS moves a program into when it is
/// launched straight from Downloads are left alone.
#[cfg(target_os = "macos")]
fn bundle_of(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let app = exe.parent().filter(|d| d.ends_with("Contents/MacOS"))?.parent()?.parent()?;
    let fixed = !app.starts_with("/Volumes") && !app.components().any(|c| c.as_os_str() == "AppTranslocation");
    (fixed && app.extension().is_some_and(|e| e == "app")).then(|| app.to_path_buf())
}

/// We update only an installed copy: an app in a permanent folder.
#[cfg(target_os = "macos")]
pub fn installed() -> bool {
    std::env::current_exe().is_ok_and(|exe| bundle_of(&exe).is_some())
}

/// We update only an installed copy: the uninstaller sits next to it.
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

/// The version of the latest release, if it is newer than the current one.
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

/// Downloads the disk image of the latest release, replaces the app in place and launches the new version.
/// The caller then exits the program.
#[cfg(target_os = "macos")]
pub fn install() -> io::Result<()> {
    let run = |cmd: &mut Command, what: &str| match cmd.output() {
        Ok(o) if o.status.success() => Ok(()),
        _ => Err(io::Error::other(what.to_string())),
    };
    let app = std::env::current_exe()
        .ok()
        .and_then(|exe| bundle_of(&exe))
        .ok_or_else(|| io::Error::other(t("обновляется только приложение из папки «Программы»", "only an app in the Applications folder can be updated")))?;

    let tmp = std::env::temp_dir().join(format!("screenshotter-update-{}", std::process::id()));
    let (dmg, disk) = (tmp.join("Screenshotter.dmg"), tmp.join("disk"));
    std::fs::create_dir_all(&tmp)?;
    run(
        curl().args(["-m", "300", "-o"]).arg(&dmg).arg(format!(
            "https://github.com/{REPO}/releases/latest/download/Screenshotter.dmg"
        )),
        t("не удалось скачать обновление", "failed to download the update"),
    )?;

    // We put the new version next to the old one, not straight in its place:
    // if something goes wrong, the working program stays untouched.
    let (new, old) = (app.with_extension("app.new"), app.with_extension("app.old"));
    let _ = std::fs::remove_dir_all(&new);
    run(
        Command::new("hdiutil").args(["attach", "-nobrowse", "-readonly", "-mountpoint"]).arg(&disk).arg(&dmg),
        t("не удалось открыть скачанный образ", "failed to open the downloaded image"),
    )?;
    let copied = run(
        Command::new("ditto").arg(disk.join("Screenshotter.app")).arg(&new),
        t("не удалось скопировать новую версию (нет прав на папку с программой?)", "failed to copy the new version (no write access to the app's folder?)"),
    );
    let _ = Command::new("hdiutil").arg("detach").arg(&disk).arg("-force").output();
    let _ = std::fs::remove_dir_all(&tmp);
    copied.and_then(|_| {
        run(Command::new("codesign").args(["--verify", "--deep"]).arg(&new), t("скачанная версия повреждена", "the downloaded version is damaged"))
    })
    .inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&new);
    })?;

    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(&app, &old)?;
    if let Err(e) = std::fs::rename(&new, &app) {
        let _ = std::fs::rename(&old, &app); // put the old one back
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(&old);

    // launch the new version a bit later, once this one has closed
    Command::new("sh").args(["-c", "sleep 1; open \"$0\""]).arg(&app).spawn()?;
    Ok(())
}

/// Downloads the installer of the latest release and runs it without asking.
/// The installer itself closes the program and launches the new version.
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
        return Err(io::Error::other(t("не удалось скачать обновление", "failed to download the update")));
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
