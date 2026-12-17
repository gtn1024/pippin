use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use pippin_core::Startup;
use pippin_core::fake_host::{self, FakeHostConfig, FakeHostEvent};
use pippin_core::proto::handshake::SessionMode;
use pippin_core::proto::messages::{BTN_LEFT, DisplayRequest};
use pippin_core::rtp::assembler::HoldMode;
use pippin_core::rtp::rtcp::Recovery;
use pippin_core::session::{AfterLoss, Config, Event, EventSink, Fps, OperatingPoint, Session};
use pippin_core::video::decoder::{DecoderKind, Layout};

static TINY_HEVC: &[u8] = include_bytes!("fixtures/tiny_444.hevc");
static E2E_LOCK: Mutex<()> = Mutex::new(());

struct ChannelSink(Sender<Event>);

impl EventSink for ChannelSink {
    fn emit(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

fn find_free_port_pair() -> u16 {
    for port in 25900u16..35900 {
        let Ok(_tcp) = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)) else {
            continue;
        };
        let Ok(_udp0) = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port)) else {
            continue;
        };
        let Ok(_udp1) = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port + 1)) else {
            continue;
        };
        return port;
    }
    panic!("no free TCP+UDP port pair found");
}

fn test_config(port: u16, password: &str, on_auth: Arc<dyn Fn(bool) + Send + Sync>) -> Config {
    let op = Arc::new(Mutex::new(OperatingPoint {
        render_scale: 1.0,
        fps: Fps::Sixty,
        recovery: Recovery::FirPli,
        hold: HoldMode::Off,
        ltr: true,
        after_loss: AfterLoss::Idr,
    }));
    Config {
        startup: Startup::begin(),
        host: Ipv4Addr::LOCALHOST,
        port,
        user: "alice".into(),
        password: password.into(),
        session_mode: SessionMode::Share,
        decoder: DecoderKind::Software,
        vaapi_device: None,
        decode_threads: 2,
        sync_tiles: false,
        warmup: false,
        on_auth: Some(on_auth),
        resumed: false,
        op,
        stats_json: None,
        control_fifo: None,
        audio: None,
        clipboard: None,
    }
}

#[test]
fn wrong_password_rejected() {
    let _guard = E2E_LOCK.lock();
    let port = find_free_port_pair();
    let host = fake_host::spawn(FakeHostConfig {
        bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
        user: "alice".into(),
        password: "secret".into(),
        width: 320,
        height: 180,
        hevc_annexb: TINY_HEVC.to_vec(),
        frame_interval: Duration::from_millis(20),
        video_port_override: None,
        reflect_udp: false,
    })
    .expect("spawn fake host");

    let (ev_tx, ev_rx): (Sender<Event>, Receiver<Event>) = crossbeam_channel::unbounded();
    let auth_ok = Arc::new(AtomicBool::new(true));
    let auth_called = Arc::new(AtomicBool::new(false));
    let on_auth = {
        let auth_ok = auth_ok.clone();
        let auth_called = auth_called.clone();
        Arc::new(move |ok: bool| {
            auth_ok.store(ok, Ordering::SeqCst);
            auth_called.store(true, Ordering::SeqCst);
        })
    };

    let session = Session::start(
        test_config(port, "wrong-pass", on_auth),
        DisplayRequest { width: 320, height: 180, scale: 1.0 },
        Arc::new(ChannelSink(ev_tx)),
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut closed_msg = None;
    while Instant::now() < deadline {
        if let Ok(ev) = ev_rx.recv_timeout(Duration::from_millis(100)) {
            match ev {
                Event::Closed(msg) => {
                    closed_msg = msg;
                    break;
                }
                Event::Lost(msg) => panic!("unexpected Event::Lost: {msg}"),
                Event::Connected => panic!("unexpected Event::Connected"),
                _ => {}
            }
        }
    }
    let msg = closed_msg.expect("expected Event::Closed on wrong password");
    assert!(
        msg.contains("Authentication failed"),
        "unexpected close message: {msg}"
    );
    assert!(auth_called.load(Ordering::SeqCst));
    assert!(!auth_ok.load(Ordering::SeqCst));

    let rejected = host
        .events()
        .recv_timeout(Duration::from_secs(2))
        .expect("expected host AuthRejected event");
    assert_eq!(rejected, FakeHostEvent::AuthRejected { user: "alice".into() });

    session.shutdown();
    host.stop();
}

#[test]
fn full_network_stream_and_input_roundtrip() {
    let _guard = E2E_LOCK.lock();
    let port = find_free_port_pair();
    let host = fake_host::spawn(FakeHostConfig {
        bind: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
        user: "alice".into(),
        password: "secret".into(),
        width: 320,
        height: 180,
        hevc_annexb: TINY_HEVC.to_vec(),
        frame_interval: Duration::from_millis(15),
        video_port_override: None,
        reflect_udp: false,
    })
    .expect("spawn fake host");

    let (ev_tx, ev_rx): (Sender<Event>, Receiver<Event>) = crossbeam_channel::unbounded();
    let auth_ok = Arc::new(AtomicBool::new(false));
    let on_auth = {
        let auth_ok = auth_ok.clone();
        Arc::new(move |ok: bool| {
            auth_ok.store(ok, Ordering::SeqCst);
        })
    };

    let session = Session::start(
        test_config(port, "secret", on_auth),
        DisplayRequest { width: 320, height: 180, scale: 1.0 },
        Arc::new(ChannelSink(ev_tx)),
    );

    let mut connected = false;
    let mut got_canvas = None;
    let mut got_frame = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if connected && got_canvas.is_some() && got_frame {
            break;
        }
        match ev_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Connected) => connected = true,
            Ok(Event::Canvas { width, height }) => got_canvas = Some((width, height)),
            Ok(Event::Frame) => got_frame = true,
            Ok(Event::Closed(msg)) => panic!("unexpected Event::Closed: {msg:?}"),
            Ok(Event::Lost(msg)) => panic!("unexpected Event::Lost: {msg}"),
            Ok(_) | Err(_) => {}
        }
    }

    assert!(auth_ok.load(Ordering::SeqCst), "expected on_auth(true)");
    assert!(connected, "expected Event::Connected");
    assert_eq!(got_canvas, Some((320, 180)));
    assert!(got_frame, "expected Event::Frame");

    let pics = session.frames().take();
    assert!(!pics.is_empty(), "expected decoded picture in FrameStore");
    let (_, pic) = &pics[0];
    assert_eq!(pic.width, 320);
    assert_eq!(pic.height, 180);
    assert_eq!(pic.chroma_width, 320);
    assert_eq!(pic.chroma_height, 180);
    assert!(matches!(pic.layout, Layout::Planar));

    session.key(true, 0x0061);
    session.key(false, 0x0061);
    session.pointer(BTN_LEFT, 120, 80);
    assert!(session.resize(DisplayRequest { width: 640, height: 360, scale: 1.0 }));

    let mut saw_auth = false;
    let mut saw_media = false;
    let mut saw_key_down = false;
    let mut saw_key_up = false;
    let mut saw_pointer = false;
    let mut saw_resize = false;

    let ev_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < ev_deadline {
        if saw_auth && saw_media && saw_key_down && saw_key_up && saw_pointer && saw_resize {
            break;
        }
        if let Ok(ev) = host.events().recv_timeout(Duration::from_millis(100)) {
            match ev {
                FakeHostEvent::Authenticated { user } if user == "alice" => saw_auth = true,
                FakeHostEvent::MediaNegotiated { video_port } if video_port == port + 1 => {
                    saw_media = true;
                }
                FakeHostEvent::Key { down: true, keysym: 0x0061 } => saw_key_down = true,
                FakeHostEvent::Key { down: false, keysym: 0x0061 } => saw_key_up = true,
                FakeHostEvent::Pointer { buttons, x: 120, y: 80 } if buttons == BTN_LEFT => {
                    saw_pointer = true;
                }
                FakeHostEvent::DisplayConfig { backing: (640, 360), logical: (640, 360) } => {
                    saw_resize = true;
                }
                _ => {}
            }
        }
    }

    assert!(saw_auth, "missing FakeHostEvent::Authenticated");
    assert!(saw_media, "missing FakeHostEvent::MediaNegotiated");
    assert!(saw_key_down, "missing FakeHostEvent::Key down");
    assert!(saw_key_up, "missing FakeHostEvent::Key up");
    assert!(saw_pointer, "missing FakeHostEvent::Pointer");
    assert!(saw_resize, "missing FakeHostEvent::DisplayConfig");

    session.shutdown();
    host.stop();
}
