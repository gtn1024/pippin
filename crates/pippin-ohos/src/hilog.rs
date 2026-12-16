//! Forwards `tracing` events to OpenHarmony HiLog (`OH_LOG_Print`).

use std::ffi::CString;
use std::io::{self, Write};
use std::sync::OnceLock;

use tracing_subscriber::EnvFilter;

use crate::ohos_ffi;

const LOG_DOMAIN: u32 = 0x0001;
const LOG_TAG: &std::ffi::CStr = c"Pippin";
const LOG_FMT: &std::ffi::CStr = c"%{public}s";

struct HiLogWriter {
    buf: Vec<u8>,
}

impl Write for HiLogWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let msg = String::from_utf8_lossy(&self.buf);
        let trimmed = msg.trim_end_matches(['\r', '\n']);
        if !trimmed.is_empty()
            && let Ok(c) = CString::new(trimmed)
        {
            let level = if trimmed.contains(" ERROR ") {
                ohos_ffi::LOG_ERROR
            } else if trimmed.contains(" WARN ") {
                ohos_ffi::LOG_WARN
            } else if trimmed.contains(" DEBUG ") || trimmed.contains(" TRACE ") {
                ohos_ffi::LOG_DEBUG
            } else {
                ohos_ffi::LOG_INFO
            };
            unsafe {
                ohos_ffi::OH_LOG_Print(
                    ohos_ffi::LOG_APP,
                    level,
                    LOG_DOMAIN,
                    LOG_TAG.as_ptr(),
                    LOG_FMT.as_ptr(),
                    c.as_ptr(),
                );
            }
        }
        self.buf.clear();
        Ok(())
    }
}

impl Drop for HiLogWriter {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

struct MakeHiLog;

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for MakeHiLog {
    type Writer = HiLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        HiLogWriter { buf: Vec::with_capacity(128) }
    }
}

pub fn init() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let filter = EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new("pippin_core=info,pippin_ohos=info,wgpu=warn,naga=error"));
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .without_time()
            .with_target(false)
            .with_writer(MakeHiLog)
            .try_init();
        std::panic::set_hook(Box::new(|info| {
            tracing::error!("PANIC: {info}");
        }));
    });
}
