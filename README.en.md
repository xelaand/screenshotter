[Русский](README.md) | **English**

# Screenshotter

A lightweight screenshot and screen recording tool written in Rust. It lives in the tray and does only what is needed: capture, annotate, save.

The interface is in English or Russian. It follows the system language (Russian on a Russian system, English otherwise) and is switched with the «Русский» / "English" item in the tray menu.

## Features

- **Screenshot** of a region, a window or the whole screen with a single crosshair: drag for a region, click for whatever is highlighted under the cursor, Enter for the whole screen.
- **Regions inside a window** (panels, cards, pictures) are highlighted automatically: the program finds them by the edges in the screenshot, so this also works in an RDP session. The mouse wheel or the up/down arrows switch to a larger or smaller region, all the way up to the window and the screen.
- **Annotations** right on the spot: arrow, frame, fill (solid, so that what is hidden cannot be recovered).
- **The result** goes straight to the clipboard and to a PNG file in the folder you choose.
- **Quick mode** without annotations (a checkbox in the tray menu): select or click, and the screenshot is in the clipboard and in a file at once; a notification appears at the bottom of the screen for a second.
- **Screenshot viewer**: a window with the folder of screenshots and videos, shown as a list, as thumbnails or one picture at a time. From it a picture or a file path goes to the clipboard in one action. An open picture can be annotated with the same arrow, frame and fill; the result is saved as a new file and the original is not changed. Videos open in the system player.
- **Video recording** of a window or the screen to MP4 (H.264, 30 fps) with the microphone and system sound. Recording starts after a 5-second countdown, so you can clear the screen; pressing the shortcut again during the countdown cancels the recording.

## Controls

| Action | Windows | macOS |
|---|---|---|
| Screenshot | click the tray icon, the menu or `Ctrl+Alt+S` | click the menu bar icon, the menu (right click) or `⌃⌥S` |
| Start / stop recording | menu or `Ctrl+Alt+R` | menu or `⌃⌥R` (macOS 15+) |
| Screenshot viewer | menu or `Ctrl+Alt+V` | menu or `⌃⌥V` |
| Undo the last annotation | `Ctrl+Z` | `⌘Z` |
| Larger / smaller region | mouse wheel or `↑` / `↓` | mouse wheel or `↑` / `↓` |
| Select again | right click | right click |
| Done (to the clipboard and to a file) | `Enter` | `Enter` |
| Cancel | `Esc` | `Esc` |

In the viewer window:

| Action | Windows | macOS |
|---|---|---|
| Copy the picture | `Ctrl+C` | `⌘C` |
| Copy the file path | `Ctrl+Shift+C` | `⌘⇧C` |
| Open a picture or a video | double click or `Enter` | double click or `Enter` |
| Previous / next picture | `←` / `→` | `←` / `→` |
| Done: annotations to a new file and to the clipboard | `Enter` | `Enter` |
| Back to the list, close the window | `Esc` | `Esc` |

The folder for files, the microphone and system sound are set in the tray menu. By default files go to `Pictures/Screenshots`.

## Building

Rust 1.93 or newer is required.

```
cargo build --release
```

The resulting file is `target/release/screenshotter.exe`. It runs without installation.

On macOS the program is built into an application:

```
scripts/bundle-macos.sh
```

The result is `dist/Screenshotter.app`. With the `--universal` flag it is built for both Apple Silicon and Intel; with the `--dmg` flag a disk image `dist/Screenshotter.dmg` for distribution appears next to it.

## macOS

- **Installation.** Open `Screenshotter.dmg` and drag the program to Applications. Do not run it straight from the image: the screen recording permission is tied to the place where the program is located.
- **Microphone.** On the first recording with the microphone macOS asks for permission to use it.
- **Permission.** On the first screenshot the program asks you to enable it in System Settings → Privacy & Security → Screen Recording. Without this macOS returns a screenshot with no windows in it.
- **After a rebuild** you may have to grant the permission again: the application is signed without a certificate, and the system treats every build as a new program.
- **First launch of a downloaded build.** The application is not notarized, and macOS refuses to open it. After the first attempt go to System Settings → Privacy & Security and click "Open Anyway" (on macOS 14 and older a right click → Open is enough).
- **Updates.** Once a day the program checks GitHub for a new release. If there is one, it shows a notification, and the item "Update to …" appears in the icon menu; on click the new version is downloaded, replaces the application and starts. Only an application located in a permanent folder (for example, Applications) is updated, not one launched from the disk image. After an update macOS may ask for the screen recording and microphone permissions again: the build is signed without a certificate.
- **The icon** lives only in the menu bar; there is none in the Dock.
- The application icon is made from a 256×256 picture and is blurry at large sizes.

## Platforms

- **Windows 10/11**: screenshots and video work. Video recording was tested on Windows 11.
- **macOS 12.3+**: screenshots work; video recording needs macOS 15 (on older versions the video items are absent from the menu). Tested on Apple Silicon with a single display.
- **Linux**: not supported.

## How it works

A single executable with several modes: without arguments it is the tray icon, `capture` takes one screenshot with the editor, `video` picks a target and records, `view` opens the screenshot viewer. The tray launches itself in the required mode, so when idle it takes about 13 MB of memory.

- `src/tray.rs`: icon, menu, hotkeys
- `src/overlay.rs`: selection and the editor
- `src/marks.rs`: annotations (arrow, frame, fill)
- `src/viewer.rs`: the screenshot viewer window
- `src/files.rs`: the list of files in the screenshots folder
- `src/thumbs.rs`: thumbnails in a background thread
- `src/regions.rs`: finding regions inside windows from the screenshot
- `src/record.rs`: video recording and audio mixing (Windows)
- `src/record_mac.rs`: video recording on macOS; the system encodes and writes the file itself
- `src/mac.rs`: macOS system calls (cursor, always-on-top window, permission)
- `src/config.rs`: settings
- `src/lang.rs`: interface language
