//! Запись видео (только Windows): кадры — Windows Graphics Capture,
//! кодирование — системный H.264/AAC в MP4, звук — микрофон и то, что играет в колонках.

use std::{
    collections::VecDeque,
    error::Error,
    ffi::c_void,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use windows_capture::{
    capture::{CaptureControl, Context, GraphicsCaptureApiHandler},
    encoder::{
        AudioSettingsBuilder, ContainerSettingsBuilder, VideoEncoder, VideoSettingsBuilder,
        VideoSettingsSubType,
    },
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        GraphicsCaptureItemType, MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
    window::Window,
};

use crate::{config, overlay::Target};

const RATE: u32 = 48_000; // звук в файле: 48 кГц, стерео, 16 бит
const FPS: u32 = 30;

type BoxErr = Box<dyn Error + Send + Sync>;
type Enc = Arc<Mutex<Option<VideoEncoder>>>;
type Queue = Arc<Mutex<VecDeque<f32>>>;

/// Получает кадры от системы и отдаёт их кодировщику.
struct Handler(Enc);

impl GraphicsCaptureApiHandler for Handler {
    type Flags = Enc;
    type Error = BoxErr;

    fn new(ctx: Context<Enc>) -> Result<Self, BoxErr> {
        Ok(Self(ctx.flags))
    }

    fn on_frame_arrived(&mut self, frame: &mut Frame, _: InternalCaptureControl) -> Result<(), BoxErr> {
        if let Some(enc) = self.0.lock().unwrap().as_mut() {
            enc.send_frame(frame)?;
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), BoxErr> {
        Ok(())
    }
}

fn start<T>(item: T, enc: Enc) -> Result<CaptureControl<Handler, BoxErr>, Box<dyn Error>>
where
    T: TryInto<GraphicsCaptureItemType> + Send + 'static,
{
    let settings = Settings::new(
        item,
        CursorCaptureSettings::WithCursor,
        DrawBorderSettings::WithoutBorder,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Custom(Duration::from_millis(1000 / FPS as u64)),
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        enc,
    );
    Handler::start_free_threaded(settings).map_err(|e| e.to_string().into())
}

/// Пишет видео, пока не закроется stdin (так трей командует «стоп»). Возвращает путь к файлу.
pub fn run(target: Target, mic: bool, sys: bool) -> Result<PathBuf, Box<dyn Error>> {
    let dir = config::folder();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!(
        "video_{}.mp4",
        chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")
    ));

    let window = |id: u32| Window::from_raw_hwnd(id as usize as *mut c_void);
    let monitor = |x: i32, y: i32| {
        use windows_sys::Win32::{
            Foundation::POINT,
            Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
        };
        let h = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTOPRIMARY) };
        Monitor::from_raw_hmonitor(h as *mut c_void)
    };
    let (w, h) = match target {
        Target::Window(id) => (window(id).width()? as u32, window(id).height()? as u32),
        Target::Monitor(x, y) => (monitor(x, y).width()?, monitor(x, y).height()?),
    };
    // H.264 требует чётных размеров
    let (w, h) = ((w & !1).max(16), (h & !1).max(16));

    let audio = mic || sys;
    let encoder = VideoEncoder::new(
        VideoSettingsBuilder::new(w, h)
            .sub_type(VideoSettingsSubType::H264)
            .frame_rate(FPS)
            .bitrate(10_000_000),
        AudioSettingsBuilder::default().disabled(!audio),
        ContainerSettingsBuilder::default(),
        &path,
    )?;
    let enc: Enc = Arc::new(Mutex::new(Some(encoder)));

    let stop = Arc::new(AtomicBool::new(false));
    let mixer = audio.then(|| {
        let (enc, stop) = (enc.clone(), stop.clone());
        std::thread::spawn(move || mix(enc, stop, mic, sys))
    });
    let control = match target {
        Target::Window(id) => start(window(id), enc.clone())?,
        Target::Monitor(x, y) => start(monitor(x, y), enc.clone())?,
    };

    if std::env::var("SHOT_TEST").is_ok() {
        std::thread::sleep(Duration::from_secs(5));
    } else {
        let _ = std::io::stdin().read_line(&mut String::new());
    }

    stop.store(true, Ordering::Relaxed);
    if let Some(m) = mixer {
        let _ = m.join();
    }
    let _ = control.stop();
    if let Some(e) = enc.lock().unwrap().take() {
        e.finish()?;
    }
    Ok(path)
}

/// Приводит звук одного устройства к 48 кГц стерео и складывает в очередь.
struct Feed {
    q: Queue,
    ch: usize,
    step: f64, // сколько входных отсчётов на один выходной
    pos: f64,
    prev: [f32; 2],
}

impl Feed {
    fn push(&mut self, data: &[f32]) {
        let ch = self.ch;
        let n = data.len() / ch;
        if n == 0 {
            return;
        }
        let at = |i: usize| [data[i * ch], data[i * ch + if ch > 1 { 1 } else { 0 }]];
        let mut q = self.q.lock().unwrap();
        // линейная интерполяция; отсчёт -1 — последний из прошлой порции
        while self.pos < (n - 1) as f64 {
            let i = self.pos.floor();
            let t = (self.pos - i) as f32;
            let a = if i < 0.0 { self.prev } else { at(i as usize) };
            let b = at((i + 1.0) as usize);
            q.push_back(a[0] + (b[0] - a[0]) * t);
            q.push_back(a[1] + (b[1] - a[1]) * t);
            self.pos += self.step;
        }
        self.pos -= n as f64;
        self.prev = at(n - 1);
        // если никто не забирает — не копим больше секунды
        let extra = q.len().saturating_sub(RATE as usize * 2);
        q.drain(..extra);
    }
}

fn open(dev: &cpal::Device, cfg: cpal::SupportedStreamConfig) -> Option<(cpal::Stream, Queue)> {
    let q = Queue::default();
    let mut feed = Feed {
        q: q.clone(),
        ch: cfg.channels() as usize,
        step: cfg.sample_rate() as f64 / RATE as f64,
        pos: 0.0,
        prev: [0.0; 2],
    };
    let err = |e| eprintln!("звук: {e}");
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => dev.build_input_stream(
            cfg.config(),
            move |d: &[f32], _: &cpal::InputCallbackInfo| feed.push(d),
            err,
            None,
        ),
        cpal::SampleFormat::I16 => dev.build_input_stream(
            cfg.config(),
            move |d: &[i16], _: &cpal::InputCallbackInfo| {
                let v: Vec<f32> = d.iter().map(|s| *s as f32 / 32768.0).collect();
                feed.push(&v)
            },
            err,
            None,
        ),
        _ => return None,
    }
    .ok()?;
    stream.play().ok()?;
    Some((stream, q))
}

/// Сводит источники в одну дорожку. Темп задают часы, а не устройства:
/// системный звук в тишине не присылает ничего, и тогда в файл идёт тишина.
fn mix(enc: Enc, stop: Arc<AtomicBool>, mic: bool, sys: bool) {
    let host = cpal::default_host();
    let mut sources = Vec::new();
    if mic {
        if let Some(d) = host.default_input_device() {
            sources.extend(d.default_input_config().ok().and_then(|c| open(&d, c)));
        }
    }
    if sys {
        // входной поток на устройстве вывода = запись того, что оно играет
        if let Some(d) = host.default_output_device() {
            sources.extend(d.default_output_config().ok().and_then(|c| open(&d, c)));
        }
    }
    eprintln!("источников звука: {}", sources.len());

    const LAG: u64 = RATE as u64 * 60 / 1000; // 60 мс запаса на неровную доставку
    let t0 = Instant::now();
    let mut sent = 0u64;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
        let due = (t0.elapsed().as_micros() as u64 * RATE as u64 / 1_000_000).saturating_sub(LAG);
        let n = (due - sent) as usize;
        if n == 0 {
            continue;
        }
        sent = due;
        let mut buf = vec![0f32; n * 2];
        for (_, q) in &sources {
            let mut q = q.lock().unwrap();
            for s in buf.iter_mut() {
                match q.pop_front() {
                    Some(v) => *s += v,
                    None => break,
                }
            }
        }
        let bytes: Vec<u8> = buf
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
            .collect();
        if let Some(e) = enc.lock().unwrap().as_mut() {
            if e.send_audio_buffer(&bytes, 0).is_err() {
                break;
            }
        }
    }
}
