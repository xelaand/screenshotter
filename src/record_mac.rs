//! Video recording (macOS 15 and newer): the system itself captures the window or the screen,
//! encodes H.264/AAC and writes MP4 (ScreenCaptureKit, SCRecordingOutput).
//! It mixes the system audio and the microphone into one track.

use std::{
    error::Error,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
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
    SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
};

use crate::{config, lang::t, overlay::Target};

const FPS: i32 = 30;
const WAIT: Duration = Duration::from_secs(15); // how long we wait for the system to reply
const START_WAIT: Duration = Duration::from_secs(120); // the start may wait for the answer to the microphone prompt
const FINALIZE_WAIT: Duration = Duration::from_secs(10); // how long we give the system to finish writing the file

/// Frame size in pixels: H.264 requires even sides.
fn frame_px(w: f64, h: f64, scale: f64) -> (usize, usize) {
    let px = |v: f64| (((v * scale) as usize) & !1).max(16);
    (px(w), px(h))
}

enum Ev {
    Stop,           // the tray closed stdin
    Failed(String), // the recording or the stream broke off
    Finished,       // the system finished writing the file
}

define_class!(
    // The system reports here that the recording failed or the file is finished.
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

    unsafe impl SCStreamDelegate for Delegate {
        // the window was closed, the recording was stopped from the system indicator, etc.
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _: &SCStream, e: &NSError) {
            self.send(Ev::Failed(e.localizedDescription().to_string()));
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

/// Whether the MP4 is complete: at the end of the recording the system puts an index (`moov`) into the file,
/// without it the file will not open. We walk the top-level boxes.
fn has_moov(mut f: impl Read + Seek) -> bool {
    let Ok(len) = f.seek(SeekFrom::End(0)) else { return false };
    let mut pos = 0u64;
    while pos + 8 <= len {
        let mut head = [0u8; 16];
        if f.seek(SeekFrom::Start(pos)).is_err() || f.read_exact(&mut head[..8]).is_err() {
            return false;
        }
        let size = match u32::from_be_bytes(head[..4].try_into().unwrap()) {
            0 => len - pos, // the box runs to the end of the file
            1 => {
                if f.read_exact(&mut head[8..]).is_err() {
                    return false;
                }
                u64::from_be_bytes(head[8..].try_into().unwrap())
            }
            n => n as u64,
        };
        if size < 8 || pos + size > len {
            return false; // the box is truncated
        }
        if &head[4..8] == b"moov" {
            return true;
        }
        pos += size;
    }
    false
}

/// Outcome of the recording. A complete file matters more than a failure message: whatever got recorded is what we give the user.
fn outcome(finalized: bool, failure: Option<String>) -> Result<(), String> {
    if finalized {
        Ok(())
    } else {
        Err(failure.unwrap_or_else(|| t("файл не дописан", "the file was not finished").into()))
    }
}

/// A system object handed to us from the system's thread.
struct FromSystem<T>(Retained<T>);
unsafe impl<T> Send for FromSystem<T> {}

fn err_text(e: *mut NSError) -> Option<String> {
    unsafe { e.as_ref() }.map(|e| e.localizedDescription().to_string())
}

/// Everything that can be recorded right now: screens and windows.
fn content() -> Result<Retained<SCShareableContent>, Box<dyn Error>> {
    let (tx, rx) = mpsc::channel();
    let done = RcBlock::new(move |c: *mut SCShareableContent, e: *mut NSError| {
        let res = unsafe { Retained::retain(c) }
            .map(FromSystem)
            .ok_or_else(|| err_text(e).unwrap_or_else(|| t("система не дала список окон", "the system did not return the window list").into()));
        let _ = tx.send(res);
    });
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&done) };
    Ok(rx.recv_timeout(WAIT).map_err(|_| t("система не ответила", "the system did not respond"))??.0)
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
                    .ok_or(t("окно уже закрыто", "the window is already closed"))?;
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
                    .ok_or(t("экран не найден", "screen not found"))?;
                Ok(SCContentFilter::initWithDisplay_excludingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &NSArray::new(),
                ))
            }
        }
    }
}

/// Waits until the system confirms the start or the stop.
fn confirmed(
    what: &str,
    wait: Duration,
    call: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>),
) -> Result<(), Box<dyn Error>> {
    let (tx, rx) = mpsc::channel();
    let done = RcBlock::new(move |e: *mut NSError| {
        let _ = tx.send(err_text(e));
    });
    call(&done);
    match rx.recv_timeout(wait) {
        Ok(None) => Ok(()),
        Ok(Some(e)) => Err(format!("{what}: {e}").into()),
        Err(_) => Err(format!("{what}: {}", t("система не ответила", "the system did not respond")).into()),
    }
}

/// Records video until stdin is closed (that is how the tray says "stop") or the recording breaks off by itself.
/// Returns the file path.
pub fn run(target: Target, mic: bool, sys: bool) -> Result<PathBuf, Box<dyn Error>> {
    if !crate::mac::video_supported() {
        return Err(t("запись видео работает с macOS 15", "video recording requires macOS 15").into());
    }
    let dir = config::folder();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!(
        "video_{}.mp4",
        chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")
    ));

    // Without this, accessing the window fails if the app has not shown any windows of its own yet:
    // the connection to the window system is set up together with NSApplication.
    let _: *mut objc2::runtime::AnyObject =
        unsafe { msg_send![objc2::class!(NSApplication), sharedApplication] };

    let (tx, events) = mpsc::channel();
    // The system does not retain the delegate: it must outlive stream and output,
    // so it is declared before them (local variables are dropped in reverse order).
    let delegate = Delegate::new(tx.clone());
    let (stream, output) = unsafe {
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
        let stream = SCStream::initWithFilter_configuration_delegate(
            SCStream::alloc(),
            &filter,
            &cfg,
            Some(ProtocolObject::from_ref(&*delegate)),
        );

        let out = SCRecordingOutputConfiguration::new();
        out.setOutputURL(&NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy())));
        // the types are given as strings so as not to pull in the AVFoundation library for two constants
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
        (stream, output)
    };
    confirmed(t("запись не началась", "recording did not start"), START_WAIT, |done| unsafe {
        stream.startCaptureWithCompletionHandler(Some(done))
    })?;

    // We wait for "stop" in a separate thread so that a recording failure does not go unnoticed until the click.
    std::thread::spawn(move || {
        if std::env::var("SHOT_TEST").is_ok() {
            std::thread::sleep(Duration::from_secs(5));
        } else {
            let _ = std::io::stdin().read_line(&mut String::new());
        }
        let _ = tx.send(Ev::Stop);
    });

    let mut failure = None;
    let mut finished = false;
    match events.recv() {
        Ok(Ev::Failed(e)) => failure = Some(e),
        Ok(Ev::Finished) => finished = true,
        Ok(Ev::Stop) | Err(_) => {}
    }
    if failure.is_none() && !finished {
        // removing the output is an explicit command to the system to finish writing the file
        let _ = unsafe { stream.removeRecordingOutput_error(&output) };
        let _ = confirmed(t("запись не остановилась", "recording did not stop"), WAIT, |done| unsafe {
            stream.stopCaptureWithCompletionHandler(Some(done))
        });
    }
    // The system does not always send "file finished", so we judge by the file itself.
    let deadline = Instant::now() + FINALIZE_WAIT;
    let finalized = loop {
        if std::fs::File::open(&path).is_ok_and(has_moov) {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        if let Ok(Ev::Failed(e)) = events.recv_timeout(Duration::from_millis(200)) {
            failure.get_or_insert(e);
        }
    };
    outcome(finalized, failure)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_size_is_in_pixels_and_even() {
        assert_eq!(frame_px(1710.0, 1107.0, 2.0), (3420, 2214));
        assert_eq!(frame_px(865.5, 443.0, 1.0), (864, 442)); // H.264 requires even dimensions
    }

    fn atom(kind: &[u8; 4], body: usize) -> Vec<u8> {
        let mut a = ((body + 8) as u32).to_be_bytes().to_vec();
        a.extend_from_slice(kind);
        a.resize(body + 8, 0);
        a
    }

    #[test]
    fn finalized_file_has_moov_after_the_data() {
        let file = [atom(b"ftyp", 16), atom(b"mdat", 100), atom(b"moov", 40)].concat();
        assert!(has_moov(std::io::Cursor::new(file)));
    }

    #[test]
    fn file_cut_off_before_the_index_is_not_finalized() {
        let mut file = [atom(b"ftyp", 16), atom(b"mdat", 100)].concat();
        assert!(!has_moov(std::io::Cursor::new(file.clone())));
        file.truncate(60); // cut off in the middle of the data
        assert!(!has_moov(std::io::Cursor::new(file)));
        assert!(!has_moov(std::io::Cursor::new(Vec::new())));
    }

    #[test]
    fn good_file_wins_over_a_reported_failure() {
        assert_eq!(outcome(true, Some("сбой".into())), Ok(()));
        assert_eq!(outcome(true, None), Ok(()));
    }

    #[test]
    fn broken_file_reports_the_failure_or_says_it_is_unfinished() {
        assert_eq!(outcome(false, Some("диск полон".into())), Err("диск полон".to_string()));
        assert_eq!(outcome(false, None), Err("файл не дописан".to_string()));
    }

    #[test]
    fn frame_size_has_a_floor() {
        assert_eq!(frame_px(3.0, 0.0, 2.0), (16, 16));
    }
}
