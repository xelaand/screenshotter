// Встраивает значок в exe, чтобы он был у ярлыка и в проводнике.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()
            .expect("не удалось встроить значок");
    }
}
