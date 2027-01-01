# Screenshotter под macOS, этап 1 (снимки): план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Снимки с редактором работают на macOS так же, как на Windows, и программа собирается в `Screenshotter.app`.

**Architecture:** Всё специфичное для macOS живёт в новом модуле `src/mac.rs` под `cfg(target_os = "macos")`; общий код (`overlay.rs`, `tray.rs`) зовёт его через тонкие функции с парой для остальных систем. Windows-ветки кода не меняются.

**Tech Stack:** Rust 1.93+, eframe/egui 0.35, winit 0.30, tray-icon 0.29, xcap 0.11; для macOS `objc2` 0.6, `objc2-app-kit` 0.3, `objc2-foundation` 0.3, `objc2-core-graphics` 0.3 (те же версии, что уже в `Cargo.lock`).

**Spec:** `docs/superpowers/specs/2027-01-01-macos-screenshots-design.md`

## Global Constraints

- Поведение на Windows не меняется: любой новый код для macOS под `cfg(target_os = "macos")`, существующие `cfg(windows)` не трогаются.
- Новые зависимости только под `[target.'cfg(target_os = "macos")'.dependencies]` и только тех версий, что уже есть в `Cargo.lock`.
- Видео на macOS в этом этапе нет: пункты меню видео остаются скрытыми, `video()` остаётся заглушкой.
- Подпись только ad-hoc (`codesign -s -`).
- Комментарии и тексты интерфейса на русском, в стиле существующего кода.
- Сочетания клавиш физически те же: Control+Option+S.

## Review Focus

1. Нет разрешения «Запись экрана»: ожидается диалог с объяснением, а не снимок одних обоев (Задача 3).
2. Второй монитор слева или сверху от основного (отрицательные координаты) и с другим масштабом: снимается экран под курсором, рамки окон совпадают с картинкой (Задача 1).
3. Снимок, когда активное приложение в полноэкранном Space: окно выделения появляется поверх него, а не на другом рабочем столе (Задача 2).
4. Запуск бинарника не из `.app` (`cargo run`): значка в Dock всё равно нет (Задача 4).
5. Папка для снимков не существует или недоступна: диалог об ошибке, как на Windows (поведение общее; проверяется руками в Задаче 2).

Пункты 2, 3, 5 зависят от железа и состояния системы и автоматикой не покрываются: в соответствующих задачах они записаны как ручная проверка.

## Файлы

- Создать: `src/mac.rs` (курсор, уровень окна, разрешение, политика активации)
- Создать: `assets/Info.plist`, `scripts/bundle-macos.sh`, `.github/workflows/check.yml`
- Изменить: `Cargo.toml`, `src/main.rs`, `src/overlay.rs`, `src/tray.rs`, `.github/workflows/release.yml`, `README.md`, `.gitignore`

---

### Task 1: Позиция курсора и экран под курсором

**Files:**
- Create: `src/mac.rs`
- Modify: `Cargo.toml`, `src/main.rs` (объявить `#[cfg(target_os = "macos")] mod mac;`), `src/overlay.rs:97-100`

**Interfaces:**
- Produces: `mac::cursor_pos() -> (i32, i32)`: глобальные логические точки, начало в левом верхнем углу основного экрана, ось Y вниз (та же система, что у `xcap::Monitor::x()/y()` на macOS).

- [ ] **Step 1:** Добавить в `Cargo.toml` секцию `[target.'cfg(target_os = "macos")'.dependencies]` с `objc2`, `objc2-app-kit`, `objc2-foundation`, `objc2-core-graphics` (версии из `Cargo.lock`, только нужные features). `cargo check` не должен менять версии в `Cargo.lock`.
- [ ] **Step 2:** Реализовать `mac::cursor_pos()` через `CGEventCreate(None)` + `CGEventGetLocation` (эта система координат уже с осью Y вниз).
- [ ] **Step 3:** В `overlay.rs` заменить `#[cfg(not(windows))] fn cursor_pos` на две: для macOS вызывает `crate::mac::cursor_pos()`, для остальных остаётся `(0, 0)`.
- [ ] **Step 4:** Добавить в строку самопроверки (`eprintln!("экран …")`) позицию монитора `self.mon_pos`.
- [ ] **Step 5: Проверка.** `SHOT_TEST=<scratch>/t1.png cargo run -- capture` с курсором на основном экране: выводит `сохранено: …` и `экран … mon (0, 0)`. Если подключён второй монитор, повторить с курсором на нём: `mon` отличается от `(0, 0)`. Без второго монитора отметить пункт как непроверенный.
- [ ] **Step 6:** Commit: `macOS: снимается экран под курсором`.

### Task 2: Окно выделения без перехода в отдельный Space

**Files:**
- Modify: `src/overlay.rs:64-70` (параметры окна), `src/overlay.rs:308-324` (первый кадр), `src/mac.rs`

**Interfaces:**
- Consumes: `Shot.mon_pos`, размеры монитора из `xcap::Monitor`.
- Produces: `mac::raise_overlay(w: &winit::window::Window)`: поднимает окно выше строки меню и Dock и делает его ключевым.

- [ ] **Step 1: Разведка.** Запустить `cargo run -- capture` как есть и посмотреть, есть ли анимация перехода в отдельный Space. Если её нет, пропустить шаги 2–4 и записать это в коммите.
- [ ] **Step 2:** В `Shot` добавить `mon_size: (f32, f32)` в логических точках (`width()/height()` делённые на `scale_factor()`; проверить по документации xcap, в чём он отдаёт размеры на macOS).
- [ ] **Step 3:** В `run()` на macOS вместо `.with_fullscreen(true)`: `.with_position(mon_pos в точках)`, `.with_inner_size(mon_size)`, `.with_decorations(false)`, `.with_resizable(false)`. На остальных системах параметры прежние. Блок переезда на монитор в первом кадре на macOS не выполняется.
- [ ] **Step 4:** `mac::raise_overlay`: получить `NSWindow` через `raw-window-handle` (`AppKitWindowHandle.ns_view` → `window`), выставить `setLevel` выше `NSMainMenuWindowLevel` (значение `NSScreenSaverWindowLevel`), `setCollectionBehavior(CanJoinAllSpaces | FullScreenAuxiliary | Stationary)`, `setHasShadow(false)`, затем `NSApp.activate` и `makeKeyAndOrderFront`. Вызвать в первом кадре вместо `focus_window()`.
- [ ] **Step 5: Проверка автоматикой.** `SHOT_TEST=<scratch>/t2.png cargo run -- capture`: PNG оверлея `t2.png` имеет размер экрана в пикселях (`sips -g pixelWidth -g pixelHeight`), сохранённый снимок 600×320 точек, умноженных на масштаб.
- [ ] **Step 6: Проверка руками (человек).** Окно появляется без анимации и закрывает строку меню и Dock; работают Esc, Enter, ⌘Z, правый клик; клик по окну выделяет его рамку точно; снимок из приложения в полноэкранном режиме появляется поверх него; при недоступной папке показывается диалог.
- [ ] **Step 7:** Commit: `macOS: окно выделения поверх всего без отдельного Space`.

### Task 3: Разрешение «Запись экрана»

**Files:**
- Modify: `src/mac.rs`, `src/overlay.rs` (начало `run()`)

**Interfaces:**
- Produces: `mac::screen_access() -> bool` (`CGPreflightScreenCaptureAccess`), `mac::request_screen_access()` (`CGRequestScreenCaptureAccess`, регистрирует программу в списке настроек), `mac::open_screen_settings()` (`open "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"`).

- [ ] **Step 1:** Реализовать три функции.
- [ ] **Step 2:** В `overlay::run()` на macOS до `grab()`: если `!screen_access()`, вызвать `request_screen_access()`, показать `rfd::MessageDialog` с кнопками OK/Отмена, заголовок «Нужно разрешение на запись экрана», текст: «Без него macOS отдаёт снимок без окон. Включите Screenshotter в Настройках → Конфиденциальность и безопасность → Запись экрана и сделайте снимок ещё раз.»; по OK вызвать `open_screen_settings()`; вернуть `Ok(None)`, не показывая оверлей.
- [ ] **Step 3: Проверка.** `cargo check` без предупреждений от нового кода. При выданном разрешении `SHOT_TEST` из Задачи 2 проходит как раньше.
- [ ] **Step 4: Проверка руками (человек).** `tccutil reset ScreenCapture` сбрасывает разрешения всем программам, поэтому запускается только с согласия человека; после сброса снимок показывает диалог, OK открывает нужный раздел настроек.
- [ ] **Step 5:** Commit: `macOS: проверка разрешения на запись экрана`.

### Task 4: Только строка меню, подписи клавиш, значок

**Files:**
- Modify: `src/tray.rs`, `src/mac.rs`, `src/overlay.rs` (оверлей и оповещение тоже без значка в Dock)

**Interfaces:**
- Produces: `tray::label(text: &str, key: char) -> String`; `tray::icon_px(recording: bool, template: bool) -> Vec<u8>` (RGBA 32×32); `mac::accessory()` выставляет `NSApplicationActivationPolicy::Accessory`.

- [ ] **Step 1: Тесты (в `tray.rs`, `#[cfg(test)]`).**

```rust
#[test]
fn label_per_platform() {
    let l = label("Скриншот", 'S');
    if cfg!(target_os = "macos") { assert_eq!(l, "Скриншот  ⌃⌥S"); }
    else { assert_eq!(l, "Скриншот\tCtrl+Alt+S"); }
}

#[test]
fn template_icon_is_black_with_alpha() {
    let px = icon_px(false, true);
    assert_eq!(px.len(), 32 * 32 * 4);
    assert!(px.chunks(4).all(|p| p[..3] == [0, 0, 0]));
    assert!(px.chunks(4).any(|p| p[3] == 255) && px.chunks(4).any(|p| p[3] == 0));
}

#[test]
fn recording_icon_is_red() {
    let px = icon_px(true, false);
    assert_eq!(&px[(16 * 32 + 16) * 4..][..4], &[230, 30, 30, 255]);
}
```

- [ ] **Step 2:** `cargo test` падает: функций нет.
- [ ] **Step 3:** Реализовать `label` и `icon_px`; `icon()` строится поверх `icon_px`. Пункты меню и подсказка значка используют `label`; константы `VIDEO_START/STOP` заменить вызовами `label`. Подсказка на macOS: «Скриншот: клик или ⌃⌥S».
- [ ] **Step 4:** На macOS в обычном состоянии значок шаблонный (`icon_px(false, true)` + `TrayIconBuilder::with_icon_as_template(true)`), при записи красный с `set_icon_as_template(false)`.
- [ ] **Step 5:** Политика активации: в `tray::run()` через `EventLoopBuilderExtMacOS::with_activation_policy(ActivationPolicy::Accessory)`; в `overlay::run()` и `toast()` вызвать `mac::accessory()` до создания окна (или через `NativeOptions::event_loop_builder`, если eframe 0.35 его даёт).
- [ ] **Step 6: Проверка.** `cargo test` проходит. `cargo run`, затем `lsappinfo info -only ApplicationType $(lsappinfo find name=screenshotter)` выдаёт `"UIElement"`; то же во время открытого оверлея.
- [ ] **Step 7: Проверка руками (человек).** Значок виден в светлой и тёмной строке меню; левый клик делает снимок, правый открывает меню; ⌃⌥S срабатывает из другого приложения; быстрый режим показывает оповещение внизу экрана и не отбирает фокус.
- [ ] **Step 8:** Commit: `macOS: значок только в строке меню, подписи клавиш`.

### Task 5: Сборка Screenshotter.app

**Files:**
- Create: `assets/Info.plist`, `scripts/bundle-macos.sh`
- Modify: `.gitignore` (уже содержит `/dist`)

**Interfaces:**
- Produces: `scripts/bundle-macos.sh [--universal]` создаёт `dist/Screenshotter.app`; с флагом собирает `aarch64-apple-darwin` и `x86_64-apple-darwin` и склеивает `lipo`.

- [ ] **Step 1:** `assets/Info.plist`: `CFBundleIdentifier` = `com.xelaand.screenshotter`, `CFBundleName` = `Screenshotter`, `CFBundleExecutable` = `screenshotter`, `CFBundleIconFile` = `icon`, `CFBundlePackageType` = `APPL`, `LSUIElement` = true, `LSMinimumSystemVersion` = `11.0`, `NSHighResolutionCapable` = true, `CFBundleShortVersionString` и `CFBundleVersion` = `__VERSION__` (скрипт подставляет версию из `Cargo.toml`).
- [ ] **Step 2:** Скрипт (`set -euo pipefail`): `cargo build --release --locked`; собрать `icon.icns` из 32-пиксельного кадра `assets/icon.ico` через `sips` + `iconutil` (крупные размеры получаются увеличением; отметить в README как известное упрощение); разложить `Contents/{MacOS,Resources,Info.plist}`; `codesign --force -s - dist/Screenshotter.app`.
- [ ] **Step 3: Проверка.** `scripts/bundle-macos.sh` завершается с кодом 0; `codesign --verify --deep dist/Screenshotter.app` молчит; `plutil -lint dist/Screenshotter.app/Contents/Info.plist` выдаёт `OK`; `open dist/Screenshotter.app` запускает программу, `pgrep -x screenshotter` находит процесс. Завершить только этот процесс по его pid.
- [ ] **Step 4:** Commit: `macOS: сборка Screenshotter.app`.

### Task 6: CI, релиз, README

**Files:**
- Create: `.github/workflows/check.yml`
- Modify: `.github/workflows/release.yml`, `README.md`

- [ ] **Step 1:** `check.yml`: на `push` и `pull_request`, матрица `windows-latest` и `macos-latest`, шаги `cargo check --locked` и `cargo test --locked`. Это единственная проверка, что Windows не сломана: локально с Мака её не сделать (`winresource` в `build.rs` требует компилятор ресурсов).
- [ ] **Step 2:** В `release.yml` вынести создание релиза в отдельную задачу `release`, зависящую от `windows` и новой `macos`; `macos` на `macos-latest`: `rustup target add x86_64-apple-darwin`, `scripts/bundle-macos.sh --universal`, `ditto -c -k --keepParent dist/Screenshotter.app dist/Screenshotter-macos.zip`. Файлы между задачами передаются через `actions/upload-artifact` / `download-artifact`. Имена Windows-файлов в релизе не меняются (на них завязано обновление из меню).
- [ ] **Step 3:** README: в таблице управления колонка или строка для macOS (⌃⌥S, ⌘Z); раздел «Платформы» (macOS: снимки работают, видео нет); сборка на macOS; разрешение «Запись экрана» и что после пересборки оно может потребоваться заново; запуск неподписанной сборки (правый клик → Открыть).
- [ ] **Step 4: Проверка.** `python3 -c "import yaml,sys; [yaml.safe_load(open(f)) for f in sys.argv[1:]]" .github/workflows/*.yml` без ошибок (или `actionlint`, если установлен). Настоящая проверка: после `git push` задача `check` зелёная на обеих системах. Задача релиза остаётся непроверенной до первого тега.
- [ ] **Step 5:** Commit: `CI: проверка на Windows и macOS, релиз .app; README`.
