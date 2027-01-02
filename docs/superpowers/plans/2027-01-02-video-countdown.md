# Обратный отсчёт перед записью видео: план реализации

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** между выбором цели и началом записи видео проходит 5 секунд с видимым отсчётом, который можно отменить.

**Architecture:** новый режим запуска `countdown` рисует маленькое окно без фокуса (по образцу `overlay::toast`). Процесс `video` запускает его как дочерний, ждёт завершения и одновременно следит за своим stdin: закрытие stdin во время отсчёта отменяет запись.

**Tech Stack:** Rust, eframe/egui, xcap (уже в проекте). Новых зависимостей нет.

**Spec:** `docs/superpowers/specs/2027-01-02-video-countdown-design.md`

## Global Constraints

- Отсчёт: цифры 5, 4, 3, 2, 1, по одной секунде каждая; на нуле окно закрывается.
- Окно отсчёта: без рамки, поверх всех окон, без значка в панели задач и Dock, фокус не забирает.
- Отсчёт включён всегда, настройки нет. `SHOT_TEST` отсчёт пропускает.
- Windows и macOS ведут себя одинаково; `src/tray.rs`, `src/record.rs`, `src/record_mac.rs` не меняются.
- Комментарии и сообщения коммитов на русском, в стиле проекта.

## Review Focus

- Отмена в последний момент отсчёта: запись не должна начаться и файл не должен появиться (покрыто ручной проверкой в задаче 2).
- Процесс отсчёта не запустился или упал: запись начинается сразу, видео не теряется (задача 2, шаг 3).
- Окно отсчёта не попадает в первые кадры видео: пауза 200 мс после отсчёта сохраняется (задача 2).
- Окно отсчёта не отбирает клавиатуру у окна, в котором человек работает (ручная проверка в задаче 1).
- Запуск `screenshotter video` вручную из терминала: первый Enter после отсчёта съедает поток слежения, для остановки нужен второй. Это осознанное допущение: штатный путь идёт через трей, где stdin только закрывается.

---

### Task 1: режим `countdown`

**Files:**
- Modify: `src/overlay.rs` (рядом с `toast`, строка ~693; тесты в существующем `mod tests` в конце файла)
- Modify: `src/main.rs:16-39` (комментарий о режимах и `match`)

**Interfaces:**
- Produces: `overlay::countdown() -> Result<(), Box<dyn Error>>`; аргумент командной строки `countdown`.

- [ ] **Step 1: падающий тест**

```rust
#[test]
fn countdown_digit_goes_from_5_to_1_then_ends() {
    assert_eq!(countdown_digit(0), Some(5));
    assert_eq!(countdown_digit(999), Some(5));
    assert_eq!(countdown_digit(1000), Some(4));
    assert_eq!(countdown_digit(4999), Some(1));
    assert_eq!(countdown_digit(5000), None);
}
```

- [ ] **Step 2:** `cargo test countdown_digit` → не компилируется: функции нет.

- [ ] **Step 3:** в `src/overlay.rs` добавить `fn countdown_digit(elapsed_ms: u128) -> Option<u32>`.

- [ ] **Step 4:** `cargo test countdown_digit` → PASS.

- [ ] **Step 5:** в `src/overlay.rs` добавить `pub fn countdown() -> Result<(), Box<dyn Error>>`.
  Окно строится так же, как в `toast` (те же флаги `ViewportBuilder`, `no_dock(false)`), отличия:
  размер 120×120, положение по центру монитора под курсором (та же поправка на масштаб, что в `toast`),
  фон `Color32::from_rgb(32, 32, 32)`, цифра из `countdown_digit` белым шрифтом `FontId::proportional(72.0)` по центру,
  при `None` — `ViewportCommand::Close`, перерисовка через `request_repaint_after(50 мс)`.

- [ ] **Step 6:** в `src/main.rs` добавить ветку `Some("countdown") => { let _ = overlay::countdown(); }` и дописать режим в комментарий над `main`.

- [ ] **Step 7: ручная проверка**

Run: `cargo run -- countdown`
Expected: по центру экрана цифры 5→1, через 5 секунд процесс завершается сам; набор текста в другом окне во время отсчёта не прерывается.

- [ ] **Step 8: коммит**

```bash
git add src/overlay.rs src/main.rs
git commit -m "Режим countdown: окошко с отсчётом 5…1"
```

### Task 2: отсчёт перед записью и отмена

**Files:**
- Modify: `src/main.rs:43-78` (функция `video`)
- Modify: `README.md` (описание записи видео)

**Interfaces:**
- Consumes: аргумент командной строки `countdown` из задачи 1.
- Produces: `fn wait_countdown() -> bool` в `src/main.rs` (`true` — можно писать, `false` — отменено).

- [ ] **Step 1:** добавить в `src/main.rs` `fn wait_countdown() -> bool` под тем же `cfg`, что и `video`:
  - запускает `std::env::current_exe()` с аргументом `countdown` и `stdin(Stdio::null())`; если запуск не удался — возвращает `true`;
  - в отдельном потоке один раз вызывает `std::io::stdin().read_line(..)` и по возврату выставляет `Arc<AtomicBool>`;
  - каждые 50 мс: если флаг выставлен — `child.kill()`, `child.wait()`, вернуть `false`; если `child.try_wait()` вернул завершение — вернуть `true`.

- [ ] **Step 2:** в `video()` после получения цели и перед паузой 200 мс: если `SHOT_TEST` не задан и `!wait_countdown()` — `return`. Пауза 200 мс и вызов `record::run` остаются как есть.

- [ ] **Step 3:** `cargo build && cargo test` → сборка без предупреждений, тесты проходят.

- [ ] **Step 4: ручная проверка через трей** (`cargo run`)

1. Ctrl+Shift+R, выбрать экран → отсчёт 5→1, затем запись; остановить → в файле нет окна отсчёта, первые кадры уже после него.
2. Ctrl+Shift+R, выбрать экран, во время отсчёта снова Ctrl+Shift+R → окно отсчёта исчезает, значок в трее снова обычный, нового файла в папке нет.
3. `SHOT_TEST=1 cargo run -- video` → запись начинается без отсчёта.

- [ ] **Step 5:** в `README.md` в описании записи видео добавить фразу об отсчёте 5 секунд и об отмене повторным нажатием.

- [ ] **Step 6: коммит**

```bash
git add src/main.rs README.md
git commit -m "Видео: отсчёт 5 секунд перед записью, повторное нажатие отменяет"
```
