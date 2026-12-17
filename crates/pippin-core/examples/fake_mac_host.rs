//! Standalone Fake Mac Screen Sharing host for local & emulator network tests.
//!
//! Example:
//! ```sh
//! cargo run -p pippin-core --example fake_mac_host -- \
//!   --bind 127.0.0.1:15900 --user alice --password secret \
//!   --hevc ohos/entry/src/main/resources/rawfile/demo_444_720p.hevc \
//!   --width 1280 --height 720 --fps 30
//! ```

use std::io::Write;
use std::net::SocketAddrV4;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use pippin_core::fake_host::{self, FakeHostConfig};

fn usage() {
    eprintln!(
        "Usage: fake_mac_host --hevc <PATH> [--bind IP:PORT] [--user USER] \
         [--password PASS] [--width W] [--height H] [--fps N] [--reflect-udp]"
    );
}

fn parse_args() -> Result<FakeHostConfig> {
    let mut bind: SocketAddrV4 = "127.0.0.1:5900".parse().unwrap();
    let mut user = "alice".to_string();
    let mut password = "secret".to_string();
    let mut hevc_path: Option<PathBuf> = None;
    let mut width = 1280u32;
    let mut height = 720u32;
    let mut fps = 30u32;
    let mut reflect_udp = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let next = |flag: &str, it: &mut std::iter::Skip<std::env::Args>| -> Result<String> {
            it.next().with_context(|| format!("missing value for {flag}"))
        };
        match arg.as_str() {
            "-h" | "--help" => {
                usage();
                std::process::exit(0);
            }
            "--bind" => {
                let v = next("--bind", &mut args)?;
                bind = v.parse().with_context(|| format!("invalid --bind {v}"))?;
            }
            "--user" => user = next("--user", &mut args)?,
            "--password" => password = next("--password", &mut args)?,
            "--hevc" => hevc_path = Some(PathBuf::from(next("--hevc", &mut args)?)),
            "--width" => width = next("--width", &mut args)?.parse().context("invalid --width")?,
            "--height" => height = next("--height", &mut args)?.parse().context("invalid --height")?,
            "--fps" => fps = next("--fps", &mut args)?.parse().context("invalid --fps")?,
            "--reflect-udp" => reflect_udp = true,
            other => bail!("unknown argument: {other}"),
        }
    }

    let path = hevc_path.context("--hevc <PATH> is required")?;
    let hevc_annexb =
        std::fs::read(&path).with_context(|| format!("reading HEVC stream {}", path.display()))?;
    if hevc_annexb.is_empty() {
        bail!("HEVC stream {} is empty", path.display());
    }
    let fps = fps.max(1);
    let frame_interval = Duration::from_secs_f64(1.0 / fps as f64);

    Ok(FakeHostConfig {
        bind,
        user,
        password,
        width,
        height,
        hevc_annexb,
        frame_interval,
        video_port_override: None,
        reflect_udp,
    })
}

fn main() -> ExitCode {
    let cfg = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e:#}");
            usage();
            return ExitCode::FAILURE;
        }
    };
    let handle = match fake_host::spawn(cfg) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("failed to start fake_mac_host: {e:#}");
            return ExitCode::FAILURE;
        }
    };
    println!("FAKE_MAC_READY {}", handle.addr());
    let _ = std::io::stdout().flush();

    for ev in handle.events().iter() {
        println!("EVENT {ev:?}");
        let _ = std::io::stdout().flush();
    }
    ExitCode::SUCCESS
}
