//! Global session & input state shared between ArkTS/NAPI and XComponent.

use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use parking_lot::Mutex;
use pippin_core::Startup;
use pippin_core::keymap::ModifierMap;
use pippin_core::proto::handshake::SessionMode;
use pippin_core::proto::messages::{
    BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, BTN_SCROLL_DOWN, BTN_SCROLL_UP, DisplayRequest,
};
use pippin_core::rtp::assembler::HoldMode;
use pippin_core::rtp::rtcp::Recovery;
use pippin_core::session::{
    AfterLoss, Config, ConnectionStep, Event, EventSink, Fps, FrameStore, OperatingPoint, Session,
    SharedOp,
};
use pippin_core::video::decoder::{Decoder, DecoderKind, DecoderOptions, split_access_units};

use crate::keymap::KeyTracker;
use crate::render::{RenderCmd, RenderShared, spawn_render_thread};

const RESIZE_DEBOUNCE: Duration = Duration::from_millis(500);
const SCROLL_POINTS_PER_LINE: f64 = 32.0;
const SCROLL_MAX_CLICKS_PER_EVENT: f64 = 200.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConnState {
    Idle,
    Connecting,
    Connected,
    Error,
}

impl ConnState {
    fn as_str(self) -> &'static str {
        match self {
            ConnState::Idle => "idle",
            ConnState::Connecting => "connecting",
            ConnState::Connected => "connected",
            ConnState::Error => "error",
        }
    }
}

#[derive(Clone)]
struct LastConnect {
    host: String,
    user: String,
    password: String,
    port: u16,
    session_mode: SessionMode,
    auto_resize: bool,
    swap_ctrl_cmd: bool,
}

struct SessionSlot {
    generation: u64,
    session: Option<Session>,
    last_connect: Option<LastConnect>,
    state: ConnState,
    step: Option<ConnectionStep>,
    error: Option<String>,
    wrong_password: bool,
    canvas: Option<(u32, u32)>,
    last_request: Option<DisplayRequest>,
    auto_resize: bool,
    density: f64,
    op: SharedOp,
    modifiers: ModifierMap,
    buttons: u8,
    scroll_accum: f64,
    keys: KeyTracker,
    resize_due: Option<Instant>,
    connecting_abort: Arc<AtomicBool>,
}

impl Default for SessionSlot {
    fn default() -> Self {
        Self {
            generation: 0,
            session: None,
            last_connect: None,
            state: ConnState::Idle,
            step: None,
            error: None,
            wrong_password: false,
            canvas: None,
            last_request: None,
            auto_resize: true,
            density: 2.0,
            op: Arc::new(Mutex::new(OperatingPoint {
                render_scale: 1.0,
                fps: Fps::Sixty,
                recovery: Recovery::FirPli,
                hold: HoldMode::Auto,
                ltr: true,
                after_loss: AfterLoss::Idr,
            })),
            modifiers: ModifierMap::default(),
            buttons: 0,
            scroll_accum: 0.0,
            keys: KeyTracker::default(),
            resize_due: None,
            connecting_abort: Arc::new(AtomicBool::new(false)),
        }
    }
}

struct OhosSink {
    app: Arc<AppState>,
    generation: u64,
}

impl EventSink for OhosSink {
    fn emit(&self, event: Event) {
        self.app.on_session_event(self.generation, event);
    }
}

pub struct AppState {
    render_tx: Sender<RenderCmd>,
    render_shared: Arc<RenderShared>,
    inner: Mutex<SessionSlot>,
    next_gen: AtomicU64,
    demo_result: Mutex<String>,
    demo_abort: Mutex<Arc<AtomicBool>>,
}

pub fn app() -> &'static Arc<AppState> {
    static APP: OnceLock<Arc<AppState>> = OnceLock::new();
    APP.get_or_init(|| {
        let render_shared = Arc::new(RenderShared::default());
        let render_tx = spawn_render_thread(render_shared.clone());
        let state = Arc::new(AppState {
            render_tx,
            render_shared,
            inner: Mutex::new(SessionSlot::default()),
            next_gen: AtomicU64::new(1),
            demo_result: Mutex::new(String::new()),
            demo_abort: Mutex::new(Arc::new(AtomicBool::new(false))),
        });
        let weak = Arc::downgrade(&state);
        thread::Builder::new()
            .name("ohos-resize".into())
            .spawn(move || {
                while let Some(s) = weak.upgrade() {
                    thread::sleep(Duration::from_millis(100));
                    s.poll_resize();
                }
            })
            .expect("spawn resize timer");
        state
    })
}

fn display_request(
    surface_size: (u32, u32),
    density: f64,
    render_scale: f64,
) -> DisplayRequest {
    let (w, h) = (surface_size.0.max(640), surface_size.1.max(400));
    let backing = if density >= 1.5 { 2.0 } else { 1.0 };
    let px = |v: u32| (v as f64 * render_scale).round().max(1.0) as u32;
    DisplayRequest::for_pixels(px(w), px(h), (backing * render_scale).max(1.0))
}

fn resolve_ipv4(host: &str, port: u16) -> anyhow::Result<Ipv4Addr> {
    use anyhow::Context;
    (host, port)
        .to_socket_addrs()
        .with_context(|| format!("resolving {host}"))?
        .find_map(|a| match a {
            SocketAddr::V4(v4) => Some(*v4.ip()),
            SocketAddr::V6(_) => None,
        })
        .with_context(|| format!("{host} has no IPv4 address"))
}

impl AppState {
    pub fn on_surface_created(&self, window: usize, width: u32, height: u32) {
        let _ = self
            .render_tx
            .send(RenderCmd::SurfaceCreated { window, width, height });
        self.schedule_resize();
    }

    pub fn on_surface_changed(&self, width: u32, height: u32) {
        let _ = self.render_tx.send(RenderCmd::SurfaceResized { width, height });
        self.schedule_resize();
    }

    pub fn on_surface_destroyed(&self) {
        let _ = self.render_tx.send(RenderCmd::SurfaceDestroyed);
    }

    fn schedule_resize(&self) {
        let mut inner = self.inner.lock();
        if inner.auto_resize && inner.state == ConnState::Connected {
            inner.resize_due = Some(Instant::now() + RESIZE_DEBOUNCE);
        }
    }

    fn poll_resize(&self) {
        let surface_size = *self.render_shared.surface_size.lock();
        let mut inner = self.inner.lock();
        let Some(due) = inner.resize_due else { return };
        if Instant::now() < due {
            return;
        }
        inner.resize_due = None;
        if inner.state != ConnState::Connected || !inner.auto_resize {
            return;
        }
        let render_scale = inner.op.lock().render_scale;
        let req = display_request(surface_size, inner.density, render_scale);
        if inner.last_request != Some(req)
            && let Some(s) = &inner.session
            && s.resize(req)
        {
            inner.last_request = Some(req);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn connect(
        self: &Arc<Self>,
        host: String,
        user: String,
        password: String,
        port: u16,
        session_mode: SessionMode,
        render_scale: f64,
        auto_resize: bool,
        swap_ctrl_cmd: bool,
        density: f64,
    ) -> bool {
        if host.trim().is_empty() || user.trim().is_empty() || password.is_empty() {
            return false;
        }
        let prev_session = {
            let mut inner = self.inner.lock();
            inner.connecting_abort.store(true, Ordering::Release);
            let prev = inner.session.take();
            if let Some(s) = &prev {
                inner.keys.release_all(s);
            }
            let generation = self.next_gen.fetch_add(1, Ordering::Relaxed);
            inner.generation = generation;
            inner.state = ConnState::Connecting;
            inner.step = Some(ConnectionStep::Connecting);
            inner.error = None;
            inner.wrong_password = false;
            inner.canvas = None;
            inner.last_request = None;
            inner.auto_resize = auto_resize;
            inner.density = density.max(1.0);
            inner.modifiers = ModifierMap::new(swap_ctrl_cmd, &[]);
            inner.buttons = 0;
            inner.scroll_accum = 0.0;
            inner.resize_due = None;
            inner.op.lock().render_scale = if render_scale == 0.5 { 0.5 } else { 1.0 };
            inner.last_connect = Some(LastConnect {
                host: host.clone(),
                user: user.clone(),
                password: password.clone(),
                port,
                session_mode,
                auto_resize,
                swap_ctrl_cmd,
            });
            inner.connecting_abort = Arc::new(AtomicBool::new(false));
            prev
        };

        let _ = self.render_tx.send(RenderCmd::SetFrames(None));
        let _ = self.render_tx.send(RenderCmd::Clear);

        let app = self.clone();
        let abort = self.inner.lock().connecting_abort.clone();
        let generation = self.inner.lock().generation;
        let op = self.inner.lock().op.clone();
        let surface_size = *self.render_shared.surface_size.lock();

        thread::Builder::new()
            .name("ohos-connect".into())
            .spawn(move || {
                if let Some(s) = prev_session {
                    s.shutdown();
                }
                if abort.load(Ordering::Acquire) {
                    return;
                }
                let addr = match resolve_ipv4(host.trim(), port) {
                    Ok(ip) => ip,
                    Err(e) => {
                        let mut inner = app.inner.lock();
                        if inner.generation == generation {
                            inner.state = ConnState::Error;
                            inner.step = None;
                            inner.error = Some(format!("{e:#}"));
                        }
                        return;
                    }
                };
                if abort.load(Ordering::Acquire) {
                    return;
                }
                let rejected = Arc::new(AtomicBool::new(false));
                let rejected_hook = rejected.clone();
                let on_auth = Arc::new(move |ok: bool| {
                    rejected_hook.store(!ok, Ordering::SeqCst);
                });
                let cfg = Config {
                    startup: Startup::begin(),
                    host: addr,
                    port,
                    user: user.trim().to_owned(),
                    password,
                    session_mode,
                    decoder: DecoderKind::Software,
                    vaapi_device: None,
                    decode_threads: 4,
                    sync_tiles: false,
                    warmup: true,
                    on_auth: Some(on_auth),
                    resumed: false,
                    op: op.clone(),
                    stats_json: None,
                    control_fifo: None,
                    audio: None,
                    clipboard: None,
                };
                let render_scale = op.lock().render_scale;
                let req = display_request(surface_size, density, render_scale);
                let sink = Arc::new(OhosSink { app: app.clone(), generation });
                let session = Session::start(cfg, req, sink);
                let frames = session.frames_arc();
                let _ = app.render_tx.send(RenderCmd::SetFrames(Some(frames)));

                let mut inner = app.inner.lock();
                if inner.generation != generation || abort.load(Ordering::Acquire) {
                    drop(inner);
                    session.shutdown();
                    return;
                }
                inner.last_request = Some(req);
                inner.session = Some(session);
            })
            .expect("spawn connect thread");
        true
    }

    pub fn disconnect(&self) {
        let prev = {
            let mut inner = self.inner.lock();
            inner.connecting_abort.store(true, Ordering::Release);
            inner.generation = self.next_gen.fetch_add(1, Ordering::Relaxed);
            let prev = inner.session.take();
            if let Some(s) = &prev {
                inner.keys.release_all(s);
            }
            inner.state = ConnState::Idle;
            inner.step = None;
            inner.error = None;
            inner.wrong_password = false;
            inner.buttons = 0;
            inner.scroll_accum = 0.0;
            inner.resize_due = None;
            prev
        };
        let _ = self.render_tx.send(RenderCmd::SetFrames(None));
        let _ = self.render_tx.send(RenderCmd::Clear);
        if let Some(s) = prev {
            thread::spawn(move || s.shutdown());
        }
    }

    pub fn restart(self: &Arc<Self>) -> bool {
        let (last, scale, density) = {
            let inner = self.inner.lock();
            (
                inner.last_connect.clone(),
                inner.op.lock().render_scale,
                inner.density,
            )
        };
        let Some(c) = last else {
            return false;
        };
        self.connect(
            c.host,
            c.user,
            c.password,
            c.port,
            c.session_mode,
            scale,
            c.auto_resize,
            c.swap_ctrl_cmd,
            density,
        )
    }

    pub fn set_render_scale(&self, scale: f64) {
        let surface_size = *self.render_shared.surface_size.lock();
        let mut inner = self.inner.lock();
        let scale = if scale == 0.5 { 0.5 } else { 1.0 };
        inner.op.lock().render_scale = scale;
        if inner.state == ConnState::Connected {
            let req = display_request(surface_size, inner.density, scale);
            if inner.last_request != Some(req)
                && let Some(s) = &inner.session
                && s.resize(req)
            {
                inner.last_request = Some(req);
            }
        }
    }

    pub fn set_density(&self, density: f64) {
        let mut inner = self.inner.lock();
        if density > 0.5 {
            inner.density = density;
        }
    }

    pub fn on_pointer(&self, action: i32, button: i32, nx: f64, ny: f64) {
        let mapped = self.map_normalized_to_canvas(nx, ny);
        let mut inner = self.inner.lock();
        if inner.state != ConnState::Connected {
            return;
        }
        let bit = match button {
            1 => BTN_LEFT,
            2 => BTN_RIGHT,
            4 => BTN_MIDDLE,
            _ => 0,
        };
        match action {
            1 => inner.buttons |= bit,
            2 => inner.buttons &= !bit,
            3 => inner.buttons = 0,
            _ => {}
        }
        let buttons = inner.buttons;
        if let (Some(s), Some((x, y))) = (&inner.session, mapped) {
            s.pointer(buttons, x, y);
        }
    }

    pub fn on_scroll(&self, delta_y: f64, nx: f64, ny: f64) {
        let mapped = self.map_normalized_to_canvas(nx, ny);
        let mut inner = self.inner.lock();
        if inner.state != ConnState::Connected {
            return;
        }
        inner.scroll_accum += delta_y * SCROLL_POINTS_PER_LINE;
        let clicks = inner
            .scroll_accum
            .clamp(-SCROLL_MAX_CLICKS_PER_EVENT, SCROLL_MAX_CLICKS_PER_EVENT)
            as i32;
        if clicks == 0 {
            return;
        }
        inner.scroll_accum -= clicks as f64;
        let mask = if clicks > 0 {
            BTN_SCROLL_UP
        } else {
            BTN_SCROLL_DOWN
        };
        let buttons = inner.buttons;
        if let (Some(s), Some((x, y))) = (&inner.session, mapped) {
            for _ in 0..clicks.abs() {
                s.pointer(buttons | mask, x, y);
                s.pointer(buttons, x, y);
            }
        }
    }

    pub fn on_key(
        &self,
        pressed: bool,
        key_code: i32,
        shift: bool,
        ctrl: bool,
        alt: bool,
        meta: bool,
        unicode: u32,
    ) {
        let mut inner = self.inner.lock();
        if inner.state != ConnState::Connected {
            return;
        }
        let map = inner.modifiers.clone();
        let Some(s) = inner.session.clone() else { return };
        let shortcut = ctrl || alt || meta;
        inner
            .keys
            .handle(&s, pressed, key_code, shift, shortcut, unicode, &map);
    }

    pub fn on_blur(&self) {
        let mut inner = self.inner.lock();
        let Some(s) = inner.session.clone() else { return };
        inner.keys.release_all(&s);
        if inner.buttons != 0 {
            inner.buttons = 0;
            let (cw, ch) = inner.canvas.unwrap_or((1, 1));
            s.pointer(0, (cw / 2) as u16, (ch / 2) as u16);
        }
    }

    fn map_normalized_to_canvas(&self, nx: f64, ny: f64) -> Option<(u16, u16)> {
        let (surf_w, surf_h) = *self.render_shared.surface_size.lock();
        let (vp, (cw, ch)) = (*self.render_shared.viewport.lock())?;
        if surf_w == 0 || surf_h == 0 || vp.w <= 0.0 || vp.h <= 0.0 {
            return None;
        }
        let px = nx.clamp(0.0, 1.0) as f32 * surf_w as f32;
        let py = ny.clamp(0.0, 1.0) as f32 * surf_h as f32;
        let rx = ((px - vp.x) / vp.w).clamp(0.0, 1.0);
        let ry = ((py - vp.y) / vp.h).clamp(0.0, 1.0);
        let x = (rx * cw as f32).round().min((cw.saturating_sub(1)) as f32) as u16;
        let y = (ry * ch as f32).round().min((ch.saturating_sub(1)) as f32) as u16;
        Some((x, y))
    }

    fn on_session_event(&self, generation: u64, event: Event) {
        let mut inner = self.inner.lock();
        if inner.generation != generation {
            return;
        }
        match event {
            Event::Progress(step) => {
                inner.step = Some(step);
            }
            Event::Connected => {
                inner.state = ConnState::Connected;
                inner.step = None;
                inner.error = None;
                let _ = self.render_tx.send(RenderCmd::Dimmed(false));
            }
            Event::Frame => {
                let _ = self.render_tx.send(RenderCmd::Frame);
            }
            Event::Canvas { width, height } => {
                inner.canvas = Some((width, height));
                let _ = self.render_tx.send(RenderCmd::Canvas { width, height });
            }
            Event::Cursor(_) => {}
            Event::Reconfigure => {
                inner.resize_due = Some(Instant::now());
            }
            Event::Closed(msg) => {
                let reason = msg.unwrap_or_else(|| "Session ended".into());
                inner.wrong_password = reason.contains("Authentication failed")
                    || reason.contains("Wrong user name or password");
                inner.state = ConnState::Error;
                inner.step = None;
                inner.error = Some(reason);
                if let Some(s) = inner.session.take() {
                    inner.keys.release_all(&s);
                    thread::spawn(move || s.shutdown());
                }
                let _ = self.render_tx.send(RenderCmd::Dimmed(true));
            }
            Event::Lost(reason) => {
                inner.wrong_password = false;
                inner.state = ConnState::Error;
                inner.step = None;
                inner.error = Some(reason);
                if let Some(s) = inner.session.take() {
                    inner.keys.release_all(&s);
                    thread::spawn(move || s.shutdown());
                }
                let _ = self.render_tx.send(RenderCmd::Dimmed(true));
            }
        }
    }

    pub fn status_json(&self) -> String {
        let (surf_w, surf_h) = *self.render_shared.surface_size.lock();
        let gpu_backend = self.render_shared.gpu_backend.lock().clone();
        let inner = self.inner.lock();
        let decoder = inner
            .session
            .as_ref()
            .map_or("none", |s| s.decoder());
        let step = inner.step.map_or("", |s| match s {
            ConnectionStep::Connecting => "Connecting",
            ConnectionStep::SigningIn => "Signing in",
            ConnectionStep::SettingUpDisplay => "Setting up display",
            ConnectionStep::WaitingForVideo => "Waiting for video",
        });
        let (cw, ch) = inner.canvas.unwrap_or((0, 0));
        let err = inner.error.as_deref().unwrap_or("");
        let render_scale = inner.op.lock().render_scale;
        format!(
            "{{\"state\":\"{}\",\"step\":\"{}\",\"decoder\":\"{}\",\"error\":{},\"wrongPassword\":{},\"canvasWidth\":{},\"canvasHeight\":{},\"surfaceWidth\":{},\"surfaceHeight\":{},\"renderScale\":{},\"gpuBackend\":{}}}",
            inner.state.as_str(),
            step,
            decoder,
            json_str(err),
            inner.wrong_password,
            cw,
            ch,
            surf_w,
            surf_h,
            render_scale,
            json_str(&gpu_backend),
        )
    }

    pub fn get_demo_result(&self) -> String {
        self.demo_result.lock().clone()
    }

    pub fn stop_hevc_demo(&self) {
        self.demo_abort.lock().store(true, Ordering::Release);
        *self.demo_result.lock() = String::new();
        let _ = self.render_tx.send(RenderCmd::SetFrames(None));
        let _ = self.render_tx.send(RenderCmd::Clear);
    }

    pub fn start_hevc_demo(self: &Arc<Self>, bytes: Vec<u8>) -> bool {
        if bytes.is_empty() {
            return false;
        }
        self.disconnect();
        let abort = {
            let mut prev = self.demo_abort.lock();
            prev.store(true, Ordering::Release);
            let next = Arc::new(AtomicBool::new(false));
            *prev = next.clone();
            next
        };
        *self.demo_result.lock() = "{\"status\":\"running\"}".into();

        let app = self.clone();
        thread::Builder::new()
            .name("ohos-demo".into())
            .spawn(move || {
                let aus = split_access_units(&bytes);
                if aus.is_empty() {
                    let err = "{\"status\":\"error\",\"error\":\"No HEVC access units found\"}";
                    tracing::error!("{err}");
                    *app.demo_result.lock() = err.into();
                    return;
                }

                let bench_threads = |threads: u32| -> Result<(usize, f64), String> {
                    let opts = DecoderOptions {
                        kind: DecoderKind::Software,
                        threads,
                        vaapi_device: None,
                    };
                    let mut dec = Decoder::new(&opts).map_err(|e| format!("{e:#}"))?;
                    let mut pics = 0usize;
                    let start = Instant::now();
                    for (i, au) in aus.iter().enumerate() {
                        if abort.load(Ordering::Acquire) {
                            return Err("aborted".into());
                        }
                        dec.decode(au, i as i64, &mut |_| {
                            pics += 1;
                        });
                    }
                    let secs = start.elapsed().as_secs_f64().max(1e-6);
                    Ok((pics, pics as f64 / secs))
                };

                let (fps_1t, fps_2t, fps_4t) = match (bench_threads(1), bench_threads(2), bench_threads(4)) {
                    (Ok((_, f1)), Ok((_, f2)), Ok((_, f4))) => (f1, f2, f4),
                    (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                        if e != "aborted" {
                            let msg = format!("{{\"status\":\"error\",\"error\":{}}}", json_str(&e));
                            tracing::error!("HEVC 4:4:4 demo failed: {e}");
                            *app.demo_result.lock() = msg;
                        }
                        return;
                    }
                };

                // Wait briefly for the XComponent surface / wgpu renderer if just launched.
                let wait_until = Instant::now() + Duration::from_secs(3);
                while app.render_shared.gpu_backend.lock().is_empty() && Instant::now() < wait_until {
                    if abort.load(Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(20));
                }

                // End-to-end decode + wgpu YUV444 upload + present pass.
                let opts = DecoderOptions {
                    kind: DecoderKind::Software,
                    threads: 4,
                    vaapi_device: None,
                };
                let mut dec = match Decoder::new(&opts) {
                    Ok(d) => d,
                    Err(e) => {
                        let msg = format!("{{\"status\":\"error\",\"error\":{}}}", json_str(&format!("{e:#}")));
                        *app.demo_result.lock() = msg;
                        return;
                    }
                };

                let store = Arc::new(FrameStore::default());
                let _ = app.render_tx.send(RenderCmd::SetFrames(Some(store.clone())));

                let mut width = 0u32;
                let mut height = 0u32;
                let mut chroma_width = 0u32;
                let mut chroma_height = 0u32;
                let mut layout_name = "unknown";
                let mut rendered_frames = 0usize;
                let render_start = Instant::now();

                for (i, au) in aus.iter().enumerate() {
                    if abort.load(Ordering::Acquire) {
                        return;
                    }
                    dec.decode(au, i as i64, &mut |pic| {
                        if width == 0 {
                            width = pic.width;
                            height = pic.height;
                            chroma_width = pic.chroma_width;
                            chroma_height = pic.chroma_height;
                            layout_name = match pic.layout {
                                pippin_core::video::decoder::Layout::Planar => "Planar",
                                pippin_core::video::decoder::Layout::SemiPlanar => "SemiPlanar",
                                pippin_core::video::decoder::Layout::Vuyx => "Vuyx",
                            };
                            let _ = app.render_tx.send(RenderCmd::Canvas { width, height });
                        }
                        store.put_frame([(0, pic)]);
                        let _ = app.render_tx.send(RenderCmd::Frame);
                        let (tx, rx) = crossbeam_channel::bounded(1);
                        let _ = app.render_tx.send(RenderCmd::Sync(tx));
                        let _ = rx.recv();
                        rendered_frames += 1;
                    });
                }

                let render_secs = render_start.elapsed().as_secs_f64().max(1e-6);
                let render_fps = rendered_frames as f64 / render_secs;
                let gpu_backend = app.render_shared.gpu_backend.lock().clone();
                let json = format!(
                    "{{\"status\":\"done\",\"width\":{},\"height\":{},\"chromaWidth\":{},\"chromaHeight\":{},\"layout\":\"{}\",\"frames\":{},\"decodeFps1t\":{:.1},\"decodeFps2t\":{:.1},\"decodeFps4t\":{:.1},\"renderFps\":{:.1},\"gpuBackend\":{},\"error\":\"\"}}",
                    width,
                    height,
                    chroma_width,
                    chroma_height,
                    layout_name,
                    rendered_frames,
                    fps_1t,
                    fps_2t,
                    fps_4t,
                    render_fps,
                    json_str(&gpu_backend),
                );
                tracing::info!("HEVC 4:4:4 demo result: {json}");
                *app.demo_result.lock() = json;
            })
            .expect("spawn hevc demo thread");
        true
    }
}

pub fn self_test_decoder() -> String {
    let opts = DecoderOptions {
        kind: DecoderKind::Software,
        threads: 4,
        vaapi_device: None,
    };
    match Decoder::new(&opts) {
        Ok(dec) => format!("ok:{}", dec.backend().name()),
        Err(e) => format!("err:{e:#}"),
    }
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
