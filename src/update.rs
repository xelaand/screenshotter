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

/// Обновляем только установленную копию: рядом с ней лежит деинсталлятор.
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

/// Скачивает установщик последнего релиза и запускает его без вопросов.
/// Установщик сам закроет программу и запустит новую версию.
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
