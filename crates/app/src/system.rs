//! OS integration: logging, single instance, autostart, elevation, shell.

use sharedesk_core::config::Paths;
use std::path::Path;
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "ShareDesk";

/// Log to `%LOCALAPPDATA%\ShareDesk\logs\sharedesk.log.YYYY-MM-DD` (daily
/// rotation, 7 files kept) and to stderr in debug builds.
pub fn init_logging(paths: &Paths) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::prelude::*;
    let filter = tracing_subscriber::EnvFilter::try_from_env("SHAREDESK_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,quinn=warn,mdns_sd=warn"));
    let _ = std::fs::create_dir_all(paths.log_dir());
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("sharedesk")
        .filename_suffix("log")
        .max_log_files(7)
        .build(paths.log_dir())
        .ok();
    let (file_layer, guard) = match appender {
        Some(a) => {
            let (w, g) = tracing_appender::non_blocking(a);
            (
                Some(
                    tracing_subscriber::fmt::layer()
                        .with_ansi(false)
                        .with_writer(w),
                ),
                Some(g),
            )
        }
        None => (None, None),
    };
    let stderr_layer = cfg!(debug_assertions).then(tracing_subscriber::fmt::layer);
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stderr_layer)
        .try_init();
    guard
}

fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Start (or stop) ShareDesk at login via the per-user Run key.
pub fn set_autostart(enabled: bool) -> anyhow::Result<()> {
    if enabled {
        let exe = std::env::current_exe()?;
        let value = format!("\"{}\" --minimized", exe.display());
        let st = hidden(Command::new("reg").args([
            "add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &value, "/f",
        ]))
        .status()?;
        anyhow::ensure!(st.success(), "reg add failed");
    } else {
        // Missing value is fine.
        let _ =
            hidden(Command::new("reg").args(["delete", RUN_KEY, "/v", RUN_VALUE, "/f"])).status();
    }
    Ok(())
}

pub fn open_path(p: &Path) {
    let _ = std::fs::create_dir_all(p);
    let _ = Command::new("explorer.exe").arg(p).spawn();
}

pub fn open_url(url: &str) {
    let _ = hidden(Command::new("cmd").args(["/C", "start", "", url])).spawn();
}

#[cfg(windows)]
mod win {
    use windows::core::w;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
    use windows::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE,
        INFINITE,
    };
    use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    pub struct Instance(HANDLE);
    unsafe impl Send for Instance {}
    impl Drop for Instance {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    /// `None` if another ShareDesk is already running in this session.
    pub fn single_instance() -> Option<Instance> {
        unsafe {
            let h = CreateMutexW(None, true, w!("Local\\ShareDeskSingleInstance")).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return None;
            }
            Some(Instance(h))
        }
    }

    /// Ask the running instance to show its window.
    pub fn signal_existing() {
        unsafe {
            if let Ok(h) = OpenEventW(EVENT_MODIFY_STATE, false, w!("Local\\ShareDeskShow")) {
                let _ = SetEvent(h);
                let _ = CloseHandle(h);
            }
        }
    }

    /// Call `on_show` whenever a second launch asks us to come forward.
    pub fn listen_for_show(on_show: impl Fn() + Send + 'static) {
        std::thread::spawn(move || unsafe {
            let Ok(h) = CreateEventW(None, false, false, w!("Local\\ShareDeskShow")) else {
                return;
            };
            loop {
                if WaitForSingleObject(h, INFINITE).0 == 0 {
                    on_show();
                } else {
                    break;
                }
            }
        });
    }

    pub fn is_elevated() -> bool {
        unsafe { IsUserAnAdmin().as_bool() }
    }

    /// Relaunch through UAC. Returns `true` if the elevated copy started.
    pub fn relaunch_elevated(args: &str) -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let exe: Vec<u16> = exe.as_os_str().encode_wide_z();
        let args: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let r = ShellExecuteW(
                None,
                w!("runas"),
                windows::core::PCWSTR(exe.as_ptr()),
                windows::core::PCWSTR(args.as_ptr()),
                None,
                SW_SHOWNORMAL,
            );
            r.0 as isize > 32
        }
    }

    trait EncodeWideZ {
        fn encode_wide_z(&self) -> Vec<u16>;
    }
    impl EncodeWideZ for std::ffi::OsStr {
        fn encode_wide_z(&self) -> Vec<u16> {
            use std::os::windows::ffi::OsStrExt;
            self.encode_wide().chain(std::iter::once(0)).collect()
        }
    }
}

#[cfg(windows)]
pub use win::*;
