//! Local Fake Mac Screen Sharing host for protocol, network, and E2E testing.
//!
//! Speaks Apple's Screen Sharing protocol (RFB 003.889, security type 33 legacy
//! RSA1 + AES-ECB auth, enc1103 record layer, 0x1c media offer/answer, RFC 7798
//! + 2-byte DONL HEVC RTP over AES-256-CM SRTP) without requiring a real Mac.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use aes::Aes128;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray};
use anyhow::{Context, Result, bail};
use crossbeam_channel::{Receiver, Sender};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use parking_lot::Mutex;
use rand::RngCore;
use rand::rngs::OsRng;
use rsa::pkcs8::EncodePublicKey;
use rsa::{Pkcs1v15Encrypt, RsaPrivateKey};

use crate::proto::messages::ENC_RECORD_KEYS;
use crate::proto::offers::SRTP_BLOB_LEN;
use crate::proto::record::{Opened, RecordKeys, RecordOpener, RecordSealer};
use crate::proto::wire::{be16, be32};
use crate::rtp::hevc::NAL_FU;
use crate::rtp::srtp::SrtpSender;
use crate::video::decoder::split_access_units;

const VIDEO_PT: u8 = 100;
const VIDEO_SSRC: u32 = 0x1111_0001;
const MAX_RTP_PAYLOAD: usize = 1200;

/// Configuration for spawning a local Fake Mac host.
#[derive(Clone)]
pub struct FakeHostConfig {
    pub bind: SocketAddrV4,
    pub user: String,
    pub password: String,
    pub width: u32,
    pub height: u32,
    pub hevc_annexb: Vec<u8>,
    pub frame_interval: Duration,
    pub video_port_override: Option<u16>,
    /// Bind the host UDP video port and learn the client's translated NAT source address
    /// from its hole-punching packets (useful across QEMU SLIRP / NAT, e.g. emulators).
    pub reflect_udp: bool,
}

/// Events observed by the Fake Mac host during a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FakeHostEvent {
    Authenticated { user: String },
    AuthRejected { user: String },
    MediaNegotiated { video_port: u16 },
    UdpPunchPeer { addr: SocketAddr },
    Key { down: bool, keysym: u32 },
    Pointer { buttons: u8, x: u16, y: u16 },
    DisplayConfig { backing: (u32, u32), logical: (u32, u32) },
}

/// Handle to a running Fake Mac host background server.
pub struct FakeHostHandle {
    addr: SocketAddrV4,
    stop: Arc<AtomicBool>,
    events: Receiver<FakeHostEvent>,
    thread: Option<JoinHandle<()>>,
    udp_thread: Option<JoinHandle<()>>,
}

impl FakeHostHandle {
    pub fn addr(&self) -> SocketAddrV4 {
        self.addr
    }

    pub fn events(&self) -> &Receiver<FakeHostEvent> {
        &self.events
    }

    pub fn stop(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.udp_thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for FakeHostHandle {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

struct ServerState {
    cfg: FakeHostConfig,
    rsa_key: RsaPrivateKey,
    rsa_spki_der: Vec<u8>,
    tcp_port: u16,
    reflected_sock: Option<UdpSocket>,
    reflected_peer: Arc<Mutex<Option<SocketAddr>>>,
    stop: Arc<AtomicBool>,
    events: Sender<FakeHostEvent>,
}

fn cached_rsa_key() -> &'static (RsaPrivateKey, Vec<u8>) {
    static KEY: OnceLock<(RsaPrivateKey, Vec<u8>)> = OnceLock::new();
    KEY.get_or_init(|| {
        let rsa_key = RsaPrivateKey::new(&mut OsRng, 2048).expect("generating RSA-2048 key");
        let rsa_spki_der = rsa_key
            .to_public_key()
            .to_public_key_der()
            .expect("encoding RSA public key")
            .as_bytes()
            .to_vec();
        (rsa_key, rsa_spki_der)
    })
}

/// Starts a local Fake Mac Screen Sharing host in background threads.
pub fn spawn(cfg: FakeHostConfig) -> Result<FakeHostHandle> {
    let listener = TcpListener::bind(cfg.bind).with_context(|| format!("binding {}", cfg.bind))?;
    listener
        .set_nonblocking(true)
        .context("setting nonblocking listener")?;
    let local_addr = match listener.local_addr()? {
        SocketAddr::V4(v4) => v4,
        SocketAddr::V6(_) => bail!("expected IPv4 listener"),
    };
    let (rsa_key, rsa_spki_der) = cached_rsa_key().clone();
    let stop = Arc::new(AtomicBool::new(false));
    let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
    let tcp_port = local_addr.port();
    let video_port = cfg.video_port_override.unwrap_or(tcp_port + 1);
    let reflected_peer = Arc::new(Mutex::new(None));

    let (reflected_sock, udp_thread) = if cfg.reflect_udp {
        let udp_bind = SocketAddrV4::new(*cfg.bind.ip(), video_port);
        let udp_sock = UdpSocket::bind(udp_bind)
            .with_context(|| format!("binding reflected UDP video port {udp_bind}"))?;
        udp_sock.set_read_timeout(Some(Duration::from_millis(100)))?;
        let tx_sock = udp_sock.try_clone().context("cloning reflected UDP socket")?;
        let peer_slot = reflected_peer.clone();
        let stop_flag = stop.clone();
        let ev_tx_udp = ev_tx.clone();
        let h = thread::Builder::new()
            .name("fake-mac-udp-rx".into())
            .spawn(move || {
                let mut buf = [0u8; 256];
                while !stop_flag.load(Ordering::Acquire) {
                    match udp_sock.recv_from(&mut buf) {
                        Ok((_, src)) => {
                            let mut guard = peer_slot.lock();
                            if *guard != Some(src) {
                                *guard = Some(src);
                                let _ = ev_tx_udp.send(FakeHostEvent::UdpPunchPeer { addr: src });
                            }
                        }
                        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                        Err(_) => break,
                    }
                }
            })
            .context("spawning fake host UDP punch thread")?;
        (Some(tx_sock), Some(h))
    } else {
        (None, None)
    };

    let state = Arc::new(ServerState {
        cfg,
        rsa_key,
        rsa_spki_der,
        tcp_port,
        reflected_sock,
        reflected_peer,
        stop: stop.clone(),
        events: ev_tx,
    });

    let thread = thread::Builder::new()
        .name("fake-mac-accept".into())
        .spawn(move || accept_loop(listener, state))
        .context("spawning fake host accept thread")?;

    Ok(FakeHostHandle {
        addr: local_addr,
        stop,
        events: ev_rx,
        thread: Some(thread),
        udp_thread,
    })
}

fn accept_loop(listener: TcpListener, state: Arc<ServerState>) {
    let mut conns = Vec::new();
    while !state.stop.load(Ordering::Acquire) {
        let stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(_) => break,
        };
        let _ = stream.set_nonblocking(false);
        if state.stop.load(Ordering::Acquire) {
            break;
        }
        let st = state.clone();
        if let Ok(h) = thread::Builder::new()
            .name("fake-mac-conn".into())
            .spawn(move || {
                if let Err(e) = handle_connection(stream, st) {
                    tracing::debug!("fake host connection ended: {e:#}");
                }
            })
        {
            conns.push(h);
        }
        conns.retain(|h| !h.is_finished());
    }
    for h in conns {
        let _ = h.join();
    }
}

fn aes_ecb_crypt(key: &[u8; 16], data: &mut [u8], encrypt: bool) {
    let cipher = Aes128::new(GenericArray::from_slice(key));
    for block in data.as_chunks_mut::<16>().0 {
        let g = GenericArray::from_mut_slice(block);
        if encrypt {
            cipher.encrypt_block(g);
        } else {
            cipher.decrypt_block(g);
        }
    }
}

fn cstr(slot: &[u8]) -> String {
    let end = slot.iter().position(|&b| b == 0).unwrap_or(slot.len());
    String::from_utf8_lossy(&slot[..end]).into_owned()
}

fn handle_connection(mut stream: TcpStream, state: Arc<ServerState>) -> Result<()> {
    let peer_ip = match stream.peer_addr()? {
        SocketAddr::V4(v4) => *v4.ip(),
        SocketAddr::V6(_) => Ipv4Addr::LOCALHOST,
    };
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));

    // 1. Banner & security types
    stream.write_all(b"RFB 003.889\n")?;
    let mut client_banner = [0u8; 12];
    read_exact_interruptible(&mut stream, &mut client_banner, &state.stop)?;
    stream.write_all(&[1u8, 33u8])?;

    // Warmup connections drop immediately after reading the security types.
    let mut sec = [0u8; 1];
    match read_exact_opt(&mut stream, &mut sec, &state.stop)? {
        Some(()) => {}
        None => return Ok(()),
    }
    if sec[0] != 33 {
        bail!("unexpected security type {}", sec[0]);
    }
    let mut rsa_req = [0u8; 14];
    read_exact_interruptible(&mut stream, &mut rsa_req, &state.stop)?;

    // Send RSA-2048 public key
    let mut rsa_pkt = Vec::with_capacity(6 + state.rsa_spki_der.len());
    rsa_pkt.extend_from_slice(&[0x01, 0x00]);
    rsa_pkt.extend_from_slice(&(state.rsa_spki_der.len() as u32).to_be_bytes());
    rsa_pkt.extend_from_slice(&state.rsa_spki_der);
    let mut msg = (rsa_pkt.len() as u32).to_be_bytes().to_vec();
    msg.extend_from_slice(&rsa_pkt);
    stream.write_all(&msg)?;

    // 2. Authenticate (decline SRP so client retries with legacy RSA1/AES-ECB)
    let len = read_u32_interruptible(&mut stream, &state.stop)? as usize;
    let blob = read_vec_interruptible(&mut stream, len, &state.stop)?;
    if blob.len() < 8 {
        bail!("short auth blob {}", blob.len());
    }
    if blob[6..8] == [0x00, 0x02] {
        let mut reject_srp = 8u32.to_be_bytes().to_vec();
        reject_srp.extend_from_slice(&[0u8; 8]);
        stream.write_all(&reject_srp)?;
        return Ok(());
    }
    if blob[6..8] != [0x00, 0x01] || blob.len() < 394 {
        bail!("unexpected legacy auth blob header or length {}", blob.len());
    }

    let mut creds = blob[8..136].to_vec();
    let enc_key = &blob[138..394];
    let key_vec = state
        .rsa_key
        .decrypt(Pkcs1v15Encrypt, enc_key)
        .context("decrypting legacy auth AES key")?;
    if key_vec.len() != 16 {
        bail!("unexpected decrypted AES key length {}", key_vec.len());
    }
    let mut auth_key = [0u8; 16];
    auth_key.copy_from_slice(&key_vec);
    aes_ecb_crypt(&auth_key, &mut creds, false);

    let got_user = cstr(&creds[..64]);
    let got_pass = cstr(&creds[64..128]);
    let ok = got_user == state.cfg.user && got_pass == state.cfg.password;
    let mut auth_reply = vec![0u8; 8];
    auth_reply[4..8].copy_from_slice(&(if ok { 0u32 } else { 1u32 }).to_be_bytes());
    stream.write_all(&auth_reply)?;

    if !ok {
        let _ = state.events.send(FakeHostEvent::AuthRejected { user: got_user });
        return Ok(());
    }
    let _ = state.events.send(FakeHostEvent::Authenticated { user: got_user });

    // 3. ClientInit / ServerInit
    let mut ci = [0u8; 1];
    read_exact_interruptible(&mut stream, &mut ci, &state.stop)?;
    let desktop = b"Fake Mac Host";
    let mut server_init = Vec::with_capacity(24 + desktop.len());
    server_init.extend_from_slice(&(state.cfg.width as u16).to_be_bytes());
    server_init.extend_from_slice(&(state.cfg.height as u16).to_be_bytes());
    server_init.extend_from_slice(&[0u8; 16]);
    server_init.extend_from_slice(&(desktop.len() as u32).to_be_bytes());
    server_init.extend_from_slice(desktop);
    stream.write_all(&server_init)?;

    // 4. Plaintext prelude until SetEncodings (0x02)
    loop {
        let mut t = [0u8; 1];
        read_exact_interruptible(&mut stream, &mut t, &state.stop)?;
        match t[0] {
            0x21 | 0x1d => {
                let mut hdr = [0u8; 3];
                read_exact_interruptible(&mut stream, &mut hdr, &state.stop)?;
                let n = u16::from_be_bytes([hdr[1], hdr[2]]) as usize;
                let _ = read_vec_interruptible(&mut stream, n, &state.stop)?;
            }
            0x12 => {
                let mut hdr = [0u8; 3];
                read_exact_interruptible(&mut stream, &mut hdr, &state.stop)?;
                let cmd = u16::from_be_bytes([hdr[1], hdr[2]]);
                let rest = if cmd == 1 { 8 } else { 4 };
                let _ = read_vec_interruptible(&mut stream, rest, &state.stop)?;
            }
            0x02 => {
                let mut hdr = [0u8; 3];
                read_exact_interruptible(&mut stream, &mut hdr, &state.stop)?;
                let count = u16::from_be_bytes([hdr[1], hdr[2]]) as usize;
                let _ = read_vec_interruptible(&mut stream, count * 4, &state.stop)?;
                break;
            }
            other => bail!("unexpected plaintext RFB message {other:#04x}"),
        }
    }

    // Wrap and send enc1103 record keys
    let mut key = [0u8; 16];
    let mut iv = [0u8; 16];
    OsRng.fill_bytes(&mut key);
    OsRng.fill_bytes(&mut iv);
    let keys = RecordKeys { key, iv };
    let mut wrapped_key = key;
    let mut wrapped_iv = iv;
    aes_ecb_crypt(&auth_key, &mut wrapped_key, true);
    aes_ecb_crypt(&auth_key, &mut wrapped_iv, true);
    let mut key_blob = vec![0, 0, 0, 1];
    key_blob.extend_from_slice(&wrapped_key);
    key_blob.extend_from_slice(&wrapped_iv);

    let mut fbu_keys = vec![0x00, 0x00, 0x00, 0x01];
    fbu_keys.extend_from_slice(&[0u8; 8]);
    fbu_keys.extend_from_slice(&ENC_RECORD_KEYS.to_be_bytes());
    fbu_keys.extend_from_slice(&key_blob);
    stream.write_all(&fbu_keys)?;

    // Consume client's PostEncryptionToggle (0x12 cmd=2, 8 bytes)
    let mut toggle = [0u8; 8];
    read_exact_interruptible(&mut stream, &mut toggle, &state.stop)?;

    // Switch to encrypted record layer
    let mut sealer = RecordSealer::new(&keys);
    let mut opener = RecordOpener::new(&keys);
    let mut streamer: Option<(Arc<AtomicBool>, JoinHandle<()>)> = None;

    let result = (|| -> Result<()> {
        while !state.stop.load(Ordering::Acquire) {
            let msg = match opener.read(&mut stream) {
                Ok(Opened::Message(m)) => m,
                Ok(Opened::BadMac) => continue,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
                Err(e) if matches!(e.kind(), ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset) => break,
                Err(e) => return Err(e.into()),
            };
            if msg.is_empty() {
                continue;
            }
            match msg[0] {
                0x1c => {
                    if msg.len() < 14 {
                        continue;
                    }
                    let a = be16(&msg, 10) as usize;
                    let vo = 0x80 + a;
                    if vo + 0x5C > msg.len() {
                        continue;
                    }
                    let mut video_key_s = [0u8; SRTP_BLOB_LEN];
                    video_key_s.copy_from_slice(&msg[vo + 0x2E..vo + 0x5C]);

                    let answer = build_media_answer_fbu(state.cfg.width, state.cfg.height);
                    stream.write_all(&sealer.seal(&answer))?;

                    let video_port = state.cfg.video_port_override.unwrap_or(state.tcp_port + 1);
                    let _ = state.events.send(FakeHostEvent::MediaNegotiated { video_port });

                    stop_streamer(&mut streamer);
                    let stream_stop = Arc::new(AtomicBool::new(false));
                    let handle = spawn_video_streamer(
                        peer_ip,
                        video_port,
                        video_key_s,
                        state.reflected_sock.as_ref().map(|s| s.try_clone()).transpose()?,
                        state.reflected_peer.clone(),
                        state.cfg.hevc_annexb.clone(),
                        state.cfg.frame_interval,
                        stream_stop.clone(),
                        state.stop.clone(),
                    )?;
                    streamer = Some((stream_stop, handle));
                }
                0x04 if msg.len() >= 8 => {
                    let down = msg[1] != 0;
                    let keysym = be32(&msg, 4);
                    let _ = state.events.send(FakeHostEvent::Key { down, keysym });
                }
                0x10 if msg.len() >= 18 => {
                    let mut block: [u8; 16] = msg[2..18].try_into().unwrap();
                    aes_ecb_crypt(&keys.key, &mut block, false);
                    if block[10] == 0xff {
                        let buttons = block[11];
                        let x = be16(&block, 12);
                        let y = be16(&block, 14);
                        let _ = state.events.send(FakeHostEvent::Pointer { buttons, x, y });
                    }
                }
                0x1d if msg.len() >= 12 + 0x9C + 16 => {
                    let di = &msg[12..];
                    let pw = be32(di, 0x9C);
                    let ph = be32(di, 0x9C + 4);
                    let lw = be32(di, 0x9C + 8);
                    let lh = be32(di, 0x9C + 12);
                    let _ = state.events.send(FakeHostEvent::DisplayConfig {
                        backing: (pw, ph),
                        logical: (lw, lh),
                    });
                }
                _ => {}
            }
        }
        Ok(())
    })();

    stop_streamer(&mut streamer);
    result
}

fn stop_streamer(slot: &mut Option<(Arc<AtomicBool>, JoinHandle<()>)>) {
    if let Some((stop, handle)) = slot.take() {
        stop.store(true, Ordering::Release);
        let _ = handle.join();
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_video_streamer(
    peer_ip: Ipv4Addr,
    video_port: u16,
    video_key_s: [u8; SRTP_BLOB_LEN],
    reflected_sock: Option<UdpSocket>,
    reflected_peer: Arc<Mutex<Option<SocketAddr>>>,
    hevc_annexb: Vec<u8>,
    frame_interval: Duration,
    stream_stop: Arc<AtomicBool>,
    server_stop: Arc<AtomicBool>,
) -> Result<JoinHandle<()>> {
    let sock = match reflected_sock {
        Some(s) => s,
        None => UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))?,
    };
    let fallback_dest = SocketAddr::V4(SocketAddrV4::new(peer_ip, video_port));
    let aus = split_access_units(&hevc_annexb);
    let interval = frame_interval.max(Duration::from_millis(5));
    let ts_step = ((90_000.0 * interval.as_secs_f64()).round() as u32).max(1);

    let handle = thread::Builder::new()
        .name("fake-mac-video".into())
        .spawn(move || {
            if aus.is_empty() {
                return;
            }
            let mut srtp = SrtpSender::new(&video_key_s, VIDEO_SSRC);
            let mut donl: u16 = 1;
            let mut ts: u32 = 90_000;
            for au in aus.iter().cycle() {
                if stream_stop.load(Ordering::Acquire) || server_stop.load(Ordering::Acquire) {
                    break;
                }
                let dest = reflected_peer.lock().unwrap_or(fallback_dest);
                let payloads = packetize_hevc_au(au, donl, MAX_RTP_PAYLOAD);
                let total = payloads.len();
                for (idx, pay) in payloads.into_iter().enumerate() {
                    let marker = idx + 1 == total;
                    let pkt = srtp.protect_with(VIDEO_PT, marker, ts, &pay);
                    let _ = sock.send_to(&pkt, dest);
                }
                donl = donl.wrapping_add(1);
                ts = ts.wrapping_add(ts_step);

                let mut remaining = interval;
                while remaining > Duration::ZERO {
                    if stream_stop.load(Ordering::Acquire) || server_stop.load(Ordering::Acquire) {
                        return;
                    }
                    let slice = remaining.min(Duration::from_millis(10));
                    thread::sleep(slice);
                    remaining = remaining.saturating_sub(slice);
                }
            }
        })
        .context("spawning fake video streamer")?;
    Ok(handle)
}

fn read_exact_interruptible(s: &mut TcpStream, buf: &mut [u8], stop: &AtomicBool) -> Result<()> {
    let mut pos = 0;
    while pos < buf.len() {
        if stop.load(Ordering::Acquire) {
            bail!("server stopped");
        }
        match s.read(&mut buf[pos..]) {
            Ok(0) => return Err(std::io::Error::from(ErrorKind::UnexpectedEof).into()),
            Ok(n) => pos += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn read_exact_opt(s: &mut TcpStream, buf: &mut [u8], stop: &AtomicBool) -> Result<Option<()>> {
    match read_exact_interruptible(s, buf, stop) {
        Ok(()) => Ok(Some(())),
        Err(e) => {
            if e.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == ErrorKind::UnexpectedEof) {
                Ok(None)
            } else {
                Err(e)
            }
        }
    }
}

fn read_u32_interruptible(s: &mut TcpStream, stop: &AtomicBool) -> Result<u32> {
    let mut b = [0u8; 4];
    read_exact_interruptible(s, &mut b, stop)?;
    Ok(u32::from_be_bytes(b))
}

fn read_vec_interruptible(s: &mut TcpStream, len: usize, stop: &AtomicBool) -> Result<Vec<u8>> {
    if len > 16 << 20 {
        bail!("message too large: {len}");
    }
    let mut buf = vec![0u8; len];
    read_exact_interruptible(s, &mut buf, stop)?;
    Ok(buf)
}

fn push_varint(out: &mut Vec<u8>, mut v: u64) {
    while v > 0x7f {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn pb_int(out: &mut Vec<u8>, field: u64, v: u64) {
    push_varint(out, field << 3);
    push_varint(out, v);
}

fn pb_bytes(out: &mut Vec<u8>, field: u64, data: &[u8]) {
    push_varint(out, (field << 3) | 2);
    push_varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

fn build_media_answer_fbu(width: u32, height: u32) -> Vec<u8> {
    let mut desc = Vec::new();
    pb_int(&mut desc, 1, 1);
    pb_int(&mut desc, 4, width as u64);
    pb_int(&mut desc, 5, height as u64);
    pb_int(&mut desc, 6, 1);
    pb_int(&mut desc, 7, 0);

    let mut blob = Vec::new();
    pb_int(&mut blob, 1, 1);
    pb_bytes(&mut blob, 5, &desc);

    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(&blob).expect("in-memory zlib");
    let compressed = z.finish().expect("in-memory zlib");

    let mut dict = plist::Dictionary::new();
    dict.insert("avcMediaStreamNegotiatorMediaBlob".into(), plist::Value::Data(compressed));
    let mut pl = Vec::new();
    plist::to_writer_binary(&mut pl, &plist::Value::Dictionary(dict)).expect("plist serialization");

    let mut fbu = Vec::with_capacity(18 + pl.len());
    fbu.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    fbu.extend_from_slice(&[0u8; 8]);
    fbu.extend_from_slice(&1010i32.to_be_bytes());
    fbu.extend_from_slice(&(pl.len() as u16).to_be_bytes());
    fbu.extend_from_slice(&pl);
    fbu
}

/// Splits an Annex B access unit into individual NAL units (without start codes).
pub fn split_annexb_nalus(au: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= au.len() {
        if au[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut nalus = Vec::with_capacity(starts.len());
    for (idx, &start) in starts.iter().enumerate() {
        let mut end = starts.get(idx + 1).map_or(au.len(), |&next| next - 3);
        while end > start && au[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            nalus.push(&au[start..end]);
        }
    }
    nalus
}

/// Packetizes one Annex B access unit into Apple's RFC 7798 + 2-byte DONL RTP payloads.
pub fn packetize_hevc_au(au: &[u8], donl: u16, max_payload: usize) -> Vec<Vec<u8>> {
    let donl_be = donl.to_be_bytes();
    let mut packets = Vec::new();
    let fu_chunk = max_payload.saturating_sub(5).max(1);

    for nal in split_annexb_nalus(au) {
        if nal.len() < 2 {
            continue;
        }
        if nal.len() + 2 <= max_payload {
            let mut pkt = Vec::with_capacity(nal.len() + 2);
            pkt.extend_from_slice(&nal[..2]);
            pkt.extend_from_slice(&donl_be);
            pkt.extend_from_slice(&nal[2..]);
            packets.push(pkt);
        } else {
            let nal_type = (nal[0] >> 1) & 0x3f;
            let fu_hdr0 = (nal[0] & 0x81) | (NAL_FU << 1);
            let fu_hdr1 = nal[1];
            let body = &nal[2..];
            let chunks: Vec<&[u8]> = body.chunks(fu_chunk).collect();
            let total = chunks.len();
            for (idx, chunk) in chunks.into_iter().enumerate() {
                let flags = if idx == 0 { 0x80 } else { 0 } | if idx + 1 == total { 0x40 } else { 0 };
                let mut pkt = Vec::with_capacity(5 + chunk.len());
                pkt.push(fu_hdr0);
                pkt.push(fu_hdr1);
                pkt.push(flags | nal_type);
                pkt.extend_from_slice(&donl_be);
                pkt.extend_from_slice(chunk);
                packets.push(pkt);
            }
        }
    }
    packets
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::offers::parse_answer;
    use crate::rtp::hevc;

    #[test]
    fn hevc_packetize_single_and_fu_round_trip() {
        let small_vps = vec![32 << 1, 1, 0xaa, 0xbb, 0xcc];
        let mut large_idr = vec![19 << 1, 1];
        large_idr.extend((0..3000).map(|i| (i % 251) as u8));

        let mut au = Vec::new();
        for nal in [&small_vps, &large_idr] {
            au.extend_from_slice(&[0, 0, 0, 1]);
            au.extend_from_slice(nal);
        }

        let pkts = packetize_hevc_au(&au, 0x1234, 1200);
        assert!(pkts.len() >= 4, "expected single + >=3 FU packets, got {}", pkts.len());
        let numbered: Vec<(u16, &[u8])> =
            pkts.iter().enumerate().map(|(i, p)| (i as u16, p.as_slice())).collect();
        assert_eq!(hevc::first_donl(&numbered), Some(0x1234));
        let out = hevc::depayload(&numbered);
        assert_eq!(out, vec![small_vps, large_idr]);
    }

    #[test]
    fn media_answer_fbu_parses_as_canvas() {
        let fbu = build_media_answer_fbu(1920, 1080);
        let c = parse_answer(&fbu).expect("parses media answer");
        assert_eq!(c.width, 1920);
        assert_eq!(c.height, 1080);
        assert_eq!(c.tiles, 1);
        assert_eq!(c.ltrp, Some(false));
    }
}
