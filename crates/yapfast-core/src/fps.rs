//! Anti-cheat-safe, out-of-process FPS & frametime measurement via Windows ETW
//! (`Microsoft-Windows-DXGI`, `Microsoft-Windows-D3D9`, `Microsoft-Windows-DxgKrnl`,
//! `Microsoft-Windows-Dwm-Core`), filtered to the active foreground window's PID.
//!
//! Zero DLL injection. If `StartTraceW` fails with `ERROR_ACCESS_DENIED`
//! (neither elevated nor in Windows' `Performance Log Users` group), reports
//! [`Status::AccessDenied`] honestly instead of faking monitor refresh rate.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

/// Current measurement state of the ETW FPS monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    /// Monitor is running and waiting for presents from the foreground window.
    Waiting = 0,
    /// Measuring live presents from the foreground window.
    Active = 1,
    /// `StartTraceW` failed with `ERROR_ACCESS_DENIED`.
    AccessDenied = 2,
    /// Unavailable on this OS or ETW failed to start for another reason.
    Unavailable = 3,
}

impl Status {
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Waiting,
            1 => Self::Active,
            2 => Self::AccessDenied,
            _ => Self::Unavailable,
        }
    }
}

/// Latest lock-free FPS snapshot read by the overlay UI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub status: Status,
    /// Smoothed frames per second over a 1-second sliding window.
    pub fps: f32,
    /// Average frametime in milliseconds.
    pub frametime_ms: f32,
}

static STATUS: AtomicU8 = AtomicU8::new(Status::Waiting as u8);
/// FPS * 10 rounded.
static FPS_X10: AtomicU32 = AtomicU32::new(0);
/// Frametime (ms) * 100 rounded.
static FRAMETIME_X100: AtomicU32 = AtomicU32::new(0);
/// Monotonic epoch millis when the last active present was published.
static LAST_UPDATE_MS: AtomicU64 = AtomicU64::new(0);
static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

fn monotonic_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// Reads the latest FPS & frametime metrics with zero locks and zero syscalls.
pub fn read() -> Metrics {
    let status = Status::from_u8(STATUS.load(Ordering::Relaxed));
    if status != Status::Active {
        return Metrics {
            status,
            fps: 0.0,
            frametime_ms: 0.0,
        };
    }
    let last = LAST_UPDATE_MS.load(Ordering::Relaxed);
    let now = monotonic_ms();
    // If no presents were recorded for >1.6s (idle desktop/paused app), go back to Waiting.
    if now.saturating_sub(last) > 1600 {
        return Metrics {
            status: Status::Waiting,
            fps: 0.0,
            frametime_ms: 0.0,
        };
    }
    let fps = FPS_X10.load(Ordering::Relaxed) as f32 / 10.0;
    let frametime_ms = FRAMETIME_X100.load(Ordering::Relaxed) as f32 / 100.0;
    Metrics {
        status: Status::Active,
        fps,
        frametime_ms,
    }
}

/// Ensures the background ETW consumer thread is started (idempotent).
pub fn start() {
    #[cfg(windows)]
    win::start();
    #[cfg(not(windows))]
    {
        STATUS.store(Status::Unavailable as u8, Ordering::Relaxed);
    }
}

/// Stops the background ETW session cleanly, if running.
pub fn stop() {
    #[cfg(windows)]
    win::stop();
}

#[cfg(windows)]
mod win {
    use std::{
        collections::VecDeque,
        ffi::c_void,
        mem::{offset_of, size_of},
        sync::atomic::Ordering,
        time::Instant,
    };

    use windows::Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_SUCCESS},
        System::Diagnostics::Etw::{
            CONTROLTRACE_HANDLE, CloseTrace, ControlTraceW, EVENT_CONTROL_CODE_ENABLE_PROVIDER,
            EVENT_RECORD, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
            EVENT_TRACE_REAL_TIME_MODE, EnableTraceEx2, OpenTraceW,
            PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_REAL_TIME, ProcessTrace,
            StartTraceW, TRACE_LEVEL_INFORMATION, WNODE_FLAG_TRACED_GUID,
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };
    use windows_core::{GUID, PCWSTR, PWSTR};

    use super::{
        FPS_X10, FRAMETIME_X100, LAST_UPDATE_MS, RUNNING, STATUS, STOP, Status, monotonic_ms,
    };

    /// `Microsoft-Windows-DXGI` `{CA11C036-0102-4A2D-A6AD-F03CFED5D3C9}`
    const DXGI_PROVIDER: GUID = GUID::from_u128(0xca11c036_0102_4a2d_a6ad_f03cfed5d3c9);
    /// `Microsoft-Windows-D3D9` `{783ACA0A-790E-4D7F-8451-AA850511C6B9}`
    const D3D9_PROVIDER: GUID = GUID::from_u128(0x783aca0a_790e_4d7f_8451_aa850511c6b9);
    /// `Microsoft-Windows-DxgKrnl` `{802EC45A-1E99-4B83-9920-87C98277BA9D}`
    const DXGKRNL_PROVIDER: GUID = GUID::from_u128(0x802ec45a_1e99_4b83_9920_87c98277ba9d);
    /// `Microsoft-Windows-Dwm-Core` `{9E9BBA3C-2E38-40CB-99F4-9E8281425164}`
    const DWM_CORE_PROVIDER: GUID = GUID::from_u128(0x9e9bba3c_2e38_40cb_99f4_9e8281425164);

    // Present event IDs per provider (matching PresentMon).
    const DXGI_PRESENT_START: u16 = 42;
    const DXGI_PRESENT_MPO_START: u16 = 55;
    const D3D9_PRESENT_START: u16 = 1;
    const DXGKRNL_PRESENT_HISTORY: u16 = 184;
    const DWM_CORE_PRESENT: u16 = 15;

    const SESSION_NAME: &str = "YapfastFpsOverlay";

    unsafe extern "system" {
        fn QueryPerformanceFrequency(lp_frequency: *mut i64) -> i32;
    }

    #[repr(C)]
    struct TraceProps {
        props: EVENT_TRACE_PROPERTIES,
        name: [u16; 64],
    }

    impl TraceProps {
        fn new() -> Self {
            let mut this = Self {
                props: EVENT_TRACE_PROPERTIES::default(),
                name: [0u16; 64],
            };
            this.props.Wnode.BufferSize = size_of::<Self>() as u32;
            this.props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
            this.props.Wnode.ClientContext = 1; // QPC high-resolution timer
            this.props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
            this.props.LoggerNameOffset = offset_of!(Self, name) as u32;
            this.props.BufferSize = 64;
            this.props.MinimumBuffers = 4;
            this.props.MaximumBuffers = 16;
            this.props.FlushTimer = 1;
            this
        }
    }

    fn session_name_wide() -> Vec<u16> {
        SESSION_NAME.encode_utf16().chain(Some(0)).collect()
    }

    fn stop_session() {
        let name = session_name_wide();
        let mut props = TraceProps::new();
        // SAFETY: `props` has valid BufferSize and LoggerNameOffset.
        unsafe {
            let _ = ControlTraceW(
                CONTROLTRACE_HANDLE::default(),
                PCWSTR(name.as_ptr()),
                &mut props.props,
                EVENT_TRACE_CONTROL_STOP,
            );
        }
    }

    struct ConsumerState {
        qpc_freq: i64,
        self_pid: u32,
        target_pid: u32,
        last_fg_check: Instant,
        /// Last time a primary (DXGI/D3D9) present was observed for `target_pid`.
        last_primary_qpc: i64,
        /// Sliding 1-second window of QPC timestamps for `target_pid`.
        presents: VecDeque<i64>,
        smoothed_fps: f32,
        last_publish: Instant,
    }

    impl ConsumerState {
        fn new(qpc_freq: i64) -> Self {
            Self {
                qpc_freq: qpc_freq.max(1),
                self_pid: std::process::id(),
                target_pid: 0,
                last_fg_check: Instant::now() - std::time::Duration::from_secs(1),
                last_primary_qpc: 0,
                presents: VecDeque::with_capacity(512),
                smoothed_fps: 0.0,
                last_publish: Instant::now(),
            }
        }

        fn refresh_foreground(&mut self) {
            let now = Instant::now();
            if now.duration_since(self.last_fg_check).as_millis() < 120 {
                return;
            }
            self.last_fg_check = now;
            let mut pid = 0u32;
            // SAFETY: Win32 read-only foreground window query.
            unsafe {
                let hwnd = GetForegroundWindow();
                if !hwnd.0.is_null() {
                    let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
                }
            }
            if pid != 0 && pid != self.self_pid && pid != self.target_pid {
                self.target_pid = pid;
                self.presents.clear();
                self.last_primary_qpc = 0;
                self.smoothed_fps = 0.0;
                FPS_X10.store(0, Ordering::Relaxed);
                FRAMETIME_X100.store(0, Ordering::Relaxed);
                STATUS.store(Status::Waiting as u8, Ordering::Relaxed);
            }
        }

        fn on_event(&mut self, record: &EVENT_RECORD) {
            self.refresh_foreground();
            if self.target_pid == 0 {
                return;
            }
            let pid = record.EventHeader.ProcessId;
            if pid != self.target_pid {
                return;
            }
            let provider = record.EventHeader.ProviderId;
            let id = record.EventHeader.EventDescriptor.Id;
            let ts = record.EventHeader.TimeStamp;

            let is_primary = (provider == DXGI_PROVIDER
                && (id == DXGI_PRESENT_START || id == DXGI_PRESENT_MPO_START))
                || (provider == D3D9_PROVIDER && id == D3D9_PRESENT_START);

            let is_fallback = (provider == DXGKRNL_PROVIDER && id == DXGKRNL_PRESENT_HISTORY)
                || (provider == DWM_CORE_PROVIDER && id == DWM_CORE_PRESENT);

            if is_primary {
                self.last_primary_qpc = ts;
            } else if is_fallback {
                // Only use fallback events when the app does not emit DXGI/D3D9 presents
                // (avoids double-counting frames on DX11/DX12/DX9 games).
                if self.last_primary_qpc != 0
                    && ts.saturating_sub(self.last_primary_qpc) < self.qpc_freq
                {
                    return;
                }
            } else {
                return;
            }

            // Keep 1.0 second of present timestamps.
            let cutoff = ts.saturating_sub(self.qpc_freq);
            while self.presents.front().is_some_and(|&old| old < cutoff) {
                self.presents.pop_front();
            }
            self.presents.push_back(ts);

            let now = Instant::now();
            if now.duration_since(self.last_publish).as_millis() >= 100 || self.presents.len() <= 2
            {
                self.last_publish = now;
                let count = self.presents.len();
                let raw_fps = if count >= 2 {
                    let span = (ts - self.presents[0]).max(1) as f64 / self.qpc_freq as f64;
                    if span >= 0.05 {
                        ((count - 1) as f64 / span) as f32
                    } else {
                        count as f32
                    }
                } else {
                    1.0
                };
                if self.smoothed_fps <= 0.1 {
                    self.smoothed_fps = raw_fps;
                } else {
                    self.smoothed_fps = self.smoothed_fps * 0.35 + raw_fps * 0.65;
                }
                let fps = self.smoothed_fps.clamp(0.0, 9999.0);
                let ft = if fps > 0.01 { 1000.0 / fps } else { 0.0 };
                FPS_X10.store((fps * 10.0).round() as u32, Ordering::Relaxed);
                FRAMETIME_X100.store((ft * 100.0).round() as u32, Ordering::Relaxed);
                LAST_UPDATE_MS.store(monotonic_ms(), Ordering::Relaxed);
                STATUS.store(Status::Active as u8, Ordering::Relaxed);
            }
        }
    }

    unsafe extern "system" fn event_callback(record: *mut EVENT_RECORD) {
        if record.is_null() || STOP.load(Ordering::Relaxed) {
            return;
        }
        // SAFETY: `UserContext` points to `ConsumerState` alive for the entire `ProcessTrace` call.
        unsafe {
            let rec = &*record;
            if rec.UserContext.is_null() {
                return;
            }
            let state = &mut *(rec.UserContext as *mut ConsumerState);
            state.on_event(rec);
        }
    }

    unsafe extern "system" fn buffer_callback(_logfile: *mut EVENT_TRACE_LOGFILEW) -> u32 {
        if STOP.load(Ordering::Relaxed) { 0 } else { 1 }
    }

    pub fn start() {
        if RUNNING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        STOP.store(false, Ordering::SeqCst);
        STATUS.store(Status::Waiting as u8, Ordering::Relaxed);

        let spawned = std::thread::Builder::new()
            .name("yapfast-fps-etw".into())
            .spawn(run_etw);
        if spawned.is_err() {
            RUNNING.store(false, Ordering::SeqCst);
            STATUS.store(Status::Unavailable as u8, Ordering::Relaxed);
        }
    }

    pub fn stop() {
        STOP.store(true, Ordering::SeqCst);
        stop_session();
    }

    fn run_etw() {
        let mut qpc_freq = 0i64;
        // SAFETY: writes a single i64.
        unsafe {
            let _ = QueryPerformanceFrequency(&mut qpc_freq);
        }
        if qpc_freq <= 0 {
            qpc_freq = 10_000_000;
        }

        // Clean up any stale session left from a previous crash.
        stop_session();

        let mut name = session_name_wide();
        let mut props = TraceProps::new();
        let mut session_handle = CONTROLTRACE_HANDLE::default();

        // SAFETY: `props` and `name` remain valid across `StartTraceW`.
        let mut err =
            unsafe { StartTraceW(&mut session_handle, PCWSTR(name.as_ptr()), &mut props.props) };
        if err == ERROR_ALREADY_EXISTS {
            stop_session();
            props = TraceProps::new();
            err = unsafe {
                StartTraceW(&mut session_handle, PCWSTR(name.as_ptr()), &mut props.props)
            };
        }

        if err != ERROR_SUCCESS {
            if err == ERROR_ACCESS_DENIED {
                tracing::info!(
                    "ETW FPS session access denied (run as Admin or add user to Performance Log Users)"
                );
                STATUS.store(Status::AccessDenied as u8, Ordering::Relaxed);
            } else {
                tracing::warn!(code = err.0, "ETW FPS StartTraceW failed");
                STATUS.store(Status::Unavailable as u8, Ordering::Relaxed);
            }
            RUNNING.store(false, Ordering::SeqCst);
            return;
        }

        // Enable present providers (DXGI, D3D9, DxgKrnl base, Dwm-Core).
        unsafe {
            let _ = EnableTraceEx2(
                session_handle,
                &DXGI_PROVIDER,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_INFORMATION as u8,
                0,
                0,
                0,
                None,
            );
            let _ = EnableTraceEx2(
                session_handle,
                &D3D9_PROVIDER,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_INFORMATION as u8,
                0,
                0,
                0,
                None,
            );
            let _ = EnableTraceEx2(
                session_handle,
                &DXGKRNL_PROVIDER,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_INFORMATION as u8,
                0x1, // Base keyword (Present)
                0,
                0,
                None,
            );
            let _ = EnableTraceEx2(
                session_handle,
                &DWM_CORE_PROVIDER,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_INFORMATION as u8,
                0,
                0,
                0,
                None,
            );
        }

        let mut state = Box::new(ConsumerState::new(qpc_freq));
        let mut logfile = EVENT_TRACE_LOGFILEW::default();
        logfile.LoggerName = PWSTR(name.as_mut_ptr());
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(event_callback);
        logfile.BufferCallback = Some(buffer_callback);
        logfile.Context = (&mut *state as *mut ConsumerState) as *mut c_void;

        // SAFETY: `logfile`, `name`, and `state` stay alive until `CloseTrace` returns.
        let trace_handle = unsafe { OpenTraceW(&mut logfile) };
        if trace_handle.Value == u64::MAX {
            tracing::warn!("ETW FPS OpenTraceW failed");
            stop_session();
            STATUS.store(Status::Unavailable as u8, Ordering::Relaxed);
            RUNNING.store(false, Ordering::SeqCst);
            return;
        }

        let handles = [trace_handle];
        // SAFETY: `trace_handle` is valid and `state` lives until after `ProcessTrace` returns.
        unsafe {
            let _ = ProcessTrace(&handles, None, None);
            let _ = CloseTrace(trace_handle);
        }
        stop_session();
        RUNNING.store(false, Ordering::SeqCst);
    }
}
