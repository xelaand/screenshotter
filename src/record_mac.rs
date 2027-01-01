//! Запись видео (macOS 15 и новее): система сама снимает окно или экран,
//! кодирует H.264/AAC и пишет MP4 (ScreenCaptureKit, SCRecordingOutput).
//! Звук системы и микрофон она сводит в одну дорожку.

use std::{
    error::Error,
    path::PathBuf,
    sync::{Mutex, mpsc},
    time::Duration,
};

use block2::RcBlock;
use objc2::{
    AllocAnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_core_media::{CMTime, CMTimeFlags};
use objc2_foundation::{NSArray, NSError, NSString, NSURL};
use objc2_screen_capture_kit::{
    SCContentFilter, SCRecordingOutput, SCRecordingOutputConfiguration, SCRecordingOutputDelegate,
    SCShareableContent, SCStream, SCStreamConfiguration,
};

use crate::{config, overlay::Target};

const FPS: i32 = 30;
const WAIT: Duration = Duration::from_secs(15); // сколько ждём ответа системы

/// Размер кадра в пикселях: H.264 требует чётных сторон.
fn frame_px(w: f64, h: f64, scale: f64) -> (usize, usize) {
    let px = |v: f64| (((v * scale) as usize) & !1).max(16);
    (px(w), px(h))
}

enum Ev {
    Failed(String),
    Finished,
}

define_class!(
    // Система сообщает сюда, что запись сорвалась или файл дописан.
    #[unsafe(super(NSObject))]
    #[name = "ScreenshotterRecordingDelegate"]
    #[ivars = Mutex<mpsc::Sender<Ev>>]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl SCRecordingOutputDelegate for Delegate {
        #[unsafe(method(recordingOutput:didFailWithError:))]
        fn failed(&self, _: &SCRecordingOutput, e: &NSError) {
            self.send(Ev::Failed(e.localizedDescription().to_string()));
        }

        #[unsafe(method(recordingOutputDidFinishRecording:))]
        fn finished(&self, _: &SCRecordingOutput) {
            self.send(Ev::Finished);
        }
    }
);

impl Delegate {
    fn new(tx: mpsc::Sender<Ev>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Mutex::new(tx));
        unsafe { msg_send![super(this), init] }
    }

    fn send(&self, ev: Ev) {
        let _ = self.ivars().lock().unwrap().send(ev);
    }
}

/// Объект системы, который отдали нам из её потока.
struct FromSystem<T>(Retained<T>);
unsafe impl<T> Send for FromSystem<T> {}

fn err_text(e: *mut NSError) -> Option<String> {
    unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string())
}

/// Всё, что сейчас можно записать: экраны и окна.
fn content() -> Result<Retained<SCShareableContent>, Box<dyn Error>> {
    let (tx, rx) = mpsc::channel();
    let done = RcBlock::new(move |c: *mut SCShareableContent, e: *mut NSError| {
        let res = unsafe { Retained::retain(c) }
            .map(FromSystem)
            .ok_or_else(|| err_text(e).unwrap_or_else(|| "система не дала список окон".into()));
        let _ = tx.send(res);
    });
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&done) };
    Ok(rx.recv_timeout(WAIT).map_err(|_| "система не ответила")??.0)
}

fn filter(target: Target) -> Result<Retained<SCContentFilter>, Box<dyn Error>> {
    let content = content()?;
    unsafe {
        match target {
            Target::Window(id) => {
                let win = content
                    .windows()
                    .iter()
                    .find(|w| w.windowID() == id)
                    .ok_or("окно уже закрыто")?;
                Ok(SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &win))
            }
            Target::Monitor(x, y) => {
                let displays = content.displays();
                let at = |d: &Retained<objc2_screen_capture_kit::SCDisplay>| {
                    let o = d.frame().origin;
                    (o.x as i32, o.y as i32) == (x, y)
                };
                let display = displays
                    .iter()
                    .find(at)
                    .or_else(|| displays.iter().next())
                    .ok_or("экран не найден")?;
                Ok(SCContentFilter::initWithDisplay_excludingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &NSArray::new(),
                ))
            }
        }
    }
}

/// Ждёт, пока система подтвердит запуск или остановку.
fn confirmed(what: &str, call: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<(), Box<dyn Error>> {
    let (tx, rx) = mpsc::channel();
    let done = RcBlock::new(move |e: *mut NSError| {
        let _ = tx.send(err_text(e));
    });
    call(&done);
    match rx.recv_timeout(WAIT) {
        Ok(None) => Ok(()),
        Ok(Some(e)) => Err(format!("{what}: {e}").into()),
        Err(_) => Err(format!("{what}: система не ответила").into()),
    }
}

/// Пишет видео, пока не закроется stdin (так трей командует «стоп»). Возвращает путь к файлу.
pub fn run(target: Target, mic: bool, sys: bool) -> Result<PathBuf, Box<dyn Error>> {
    let dir = config::folder();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!(
        "video_{}.mp4",
        chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")
    ));

    // Без этого обращение к окну падает, если программа ещё не показывала своих окон:
    // соединение с оконной системой заводится вместе с NSApplication.
    let _: *mut objc2::runtime::AnyObject =
        unsafe { msg_send![objc2::class!(NSApplication), sharedApplication] };

    let (tx, events) = mpsc::channel();
    let delegate = Delegate::new(tx);
    let stream = unsafe {
        let filter = filter(target)?;
        let rect = filter.contentRect();
        let (w, h) = frame_px(rect.size.width, rect.size.height, filter.pointPixelScale() as f64);

        let cfg = SCStreamConfiguration::new();
        cfg.setWidth(w);
        cfg.setHeight(h);
        cfg.setMinimumFrameInterval(CMTime {
            value: 1,
            timescale: FPS,
            flags: CMTimeFlags::Valid,
            epoch: 0,
        });
        cfg.setShowsCursor(true);
        cfg.setCapturesAudio(sys);
        cfg.setCaptureMicrophone(mic);
        let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &cfg, None);

        let out = SCRecordingOutputConfiguration::new();
        out.setOutputURL(&NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy())));
        // типы задаём строками, чтобы не тянуть ради двух констант библиотеку AVFoundation
        let _: () = msg_send![&out, setOutputFileType: &*NSString::from_str("public.mpeg-4")];
        let _: () = msg_send![&out, setVideoCodecType: &*NSString::from_str("avc1")];
        let output = SCRecordingOutput::initWithConfiguration_delegate(
            SCRecordingOutput::alloc(),
            &out,
            ProtocolObject::from_ref(&*delegate),
        );
        stream
            .addRecordingOutput_error(&output)
            .map_err(|e| e.localizedDescription().to_string())?;
        stream
    };
    confirmed("запись не началась", |done| unsafe {
        stream.startCaptureWithCompletionHandler(Some(done))
    })?;

    if std::env::var("SHOT_TEST").is_ok() {
        std::thread::sleep(Duration::from_secs(5));
    } else {
        let _ = std::io::stdin().read_line(&mut String::new());
    }

    let stopped = confirmed("запись не остановилась", |done| unsafe {
        stream.stopCaptureWithCompletionHandler(Some(done))
    });
    // «Файл дописан» система присылает не всегда, поэтому ждём недолго и смотрим на сам файл.
    let mut failed = None;
    while let Ok(ev) = events.recv_timeout(Duration::from_secs(3)) {
        match ev {
            Ev::Finished => break,
            Ev::Failed(e) => failed = Some(e),
        }
    }
    if let Some(e) = failed {
        return Err(e.into());
    }
    if !std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
        stopped?;
        return Err("файл не записан".into());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_size_is_in_pixels_and_even() {
        assert_eq!(frame_px(1710.0, 1107.0, 2.0), (3420, 2214));
        assert_eq!(frame_px(865.5, 443.0, 1.0), (864, 442)); // H.264 требует чётных размеров
    }

    #[test]
    fn frame_size_has_a_floor() {
        assert_eq!(frame_px(3.0, 0.0, 2.0), (16, 16));
    }
}
