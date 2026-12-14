//! Emergency stop hotkey and the on-screen "agent is controlling this desktop" indicator.
//!
//! The hotkey (Ctrl+Alt+Esc, registered globally with `RegisterHotKey`) runs the callback the
//! host gives [`start`]: the main switch is written off in `settings.json` (the live gate refuses
//! every call within about half a second), remembered approvals are forgotten and helper
//! processes are cancelled. The indicator is a topmost, click-through red frame drawn around the
//! primary screen. It is shown while a desktop tool call ran in the last few seconds.
//!
//! Both live on one thread with its own message loop. Off Windows nothing is started.

use std::sync::Arc;

/// Shown in the settings page and README; keep in sync with the registration below.
pub const HOTKEY_LABEL: &str = "Ctrl+Alt+Esc";

/// Callback run on the hotkey thread when the emergency stop fires.
pub type StopAction = Arc<dyn Fn() + Send + Sync>;

#[cfg(windows)]
mod imp {
    use super::StopAction;
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    /// How long the indicator stays up after the last desktop tool call.
    const HOLD: Duration = Duration::from_secs(5);
    const FRAME_PX: i32 = 6;
    const TIMER_ID: usize = 1;
    const TIMER_MS: u32 = 250;
    const HOTKEY_ID: i32 = 0x5043;

    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_NOREPEAT: u32 = 0x4000;
    const VK_ESCAPE: u32 = 0x1B;
    const WM_HOTKEY: u32 = 0x0312;
    const WM_TIMER: u32 = 0x0113;
    const WS_POPUP: u32 = 0x8000_0000;
    const WS_EX_TOPMOST: u32 = 0x0000_0008;
    const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
    const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
    const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
    const SW_HIDE: i32 = 0;
    const SW_SHOWNOACTIVATE: i32 = 4;
    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const RGN_DIFF: i32 = 4;
    /// COLORREF is 0x00BBGGRR; this is pure red.
    const RED: u32 = 0x0000_00E0;

    type Hwnd = isize;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: Hwnd,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
    }

    #[repr(C)]
    struct WndClassW {
        style: u32,
        wnd_proc: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
        cls_extra: i32,
        wnd_extra: i32,
        instance: isize,
        icon: isize,
        cursor: isize,
        background: isize,
        menu_name: *const u16,
        class_name: *const u16,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterHotKey(hwnd: Hwnd, id: i32, modifiers: u32, vk: u32) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn SetTimer(hwnd: Hwnd, id: usize, elapse: u32, func: *const c_void) -> usize;
        fn RegisterClassW(class: *const WndClassW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: Hwnd,
            menu: isize,
            instance: isize,
            param: *const c_void,
        ) -> Hwnd;
        fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn ShowWindow(hwnd: Hwnd, cmd: i32) -> i32;
        fn SetWindowRgn(hwnd: Hwnd, region: isize, redraw: i32) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> isize;
        fn CombineRgn(dst: isize, src1: isize, src2: isize, mode: i32) -> i32;
        fn CreateSolidBrush(color: u32) -> isize;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
    }

    /// Milliseconds since the first call, offset by one so that 0 means "never".
    static LAST_ACTIVITY_MS: AtomicU64 = AtomicU64::new(0);
    static BASE: OnceLock<Instant> = OnceLock::new();

    fn now_ms() -> u64 {
        BASE.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
    }

    pub fn note_activity() {
        LAST_ACTIVITY_MS.store(now_ms(), Ordering::Relaxed);
    }

    fn indicator_due() -> bool {
        let last = LAST_ACTIVITY_MS.load(Ordering::Relaxed);
        last != 0 && now_ms().saturating_sub(last) < HOLD.as_millis() as u64
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn start(on_stop: StopAction) {
        let spawned = std::thread::Builder::new()
            .name("computer-use-emergency-stop".into())
            .spawn(move || run(on_stop));
        if let Err(error) = spawned {
            eprintln!("computer-use: emergency stop thread not started: {error}");
        }
    }

    fn run(on_stop: StopAction) {
        // SAFETY: plain Win32 calls on this thread. The window class name buffer is kept alive
        // for the whole loop, and the message loop only touches handles created above.
        unsafe {
            if RegisterHotKey(0, HOTKEY_ID, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_ESCAPE) == 0 {
                eprintln!("computer-use: could not register the emergency stop hotkey ({}); another program may use it", super::HOTKEY_LABEL);
            }

            let overlay = create_overlay();
            if overlay == 0 {
                eprintln!("computer-use: activity indicator window could not be created");
            } else if SetTimer(0, TIMER_ID, TIMER_MS, std::ptr::null()) == 0 {
                eprintln!("computer-use: activity indicator timer could not be created");
            }

            let mut visible = false;
            let mut msg: Msg = std::mem::zeroed();
            while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                if msg.message == WM_HOTKEY && msg.wparam == HOTKEY_ID as usize {
                    eprintln!("computer-use: emergency stop requested with {}", super::HOTKEY_LABEL);
                    on_stop();
                } else if msg.message == WM_TIMER {
                    if overlay != 0 {
                        let due = indicator_due();
                        if due != visible {
                            ShowWindow(overlay, if due { SW_SHOWNOACTIVATE } else { SW_HIDE });
                            visible = due;
                        }
                    }
                } else {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }

    /// A topmost, click-through, never-activating red frame around the primary screen, created
    /// hidden. Returns 0 on failure.
    unsafe fn create_overlay() -> Hwnd {
        unsafe {
            let class = wide("PoemComputerUseIndicator");
            let instance = GetModuleHandleW(std::ptr::null());
            let wc = WndClassW {
                style: 0,
                wnd_proc: DefWindowProcW,
                cls_extra: 0,
                wnd_extra: 0,
                instance,
                icon: 0,
                cursor: 0,
                background: CreateSolidBrush(RED),
                menu_name: std::ptr::null(),
                class_name: class.as_ptr(),
            };
            if RegisterClassW(&wc) == 0 {
                return 0;
            }
            let width = GetSystemMetrics(SM_CXSCREEN);
            let height = GetSystemMetrics(SM_CYSCREEN);
            if width <= 2 * FRAME_PX || height <= 2 * FRAME_PX {
                return 0;
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                0,
                0,
                width,
                height,
                0,
                0,
                instance,
                std::ptr::null(),
            );
            if hwnd == 0 {
                return 0;
            }
            // Paint only the frame: the outer rectangle minus the inner one.
            let ring = CreateRectRgn(0, 0, width, height);
            let hole = CreateRectRgn(FRAME_PX, FRAME_PX, width - FRAME_PX, height - FRAME_PX);
            CombineRgn(ring, ring, hole, RGN_DIFF);
            SetWindowRgn(hwnd, ring, 0);
            hwnd
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::StopAction;

    pub fn note_activity() {}

    pub fn start(_on_stop: StopAction) {}
}

/// Records that a desktop tool call ran, so the indicator stays up for a few seconds more.
pub fn note_activity() {
    imp::note_activity();
}

/// Registers the global hotkey and starts the indicator. `on_stop` runs on each press.
pub fn start(on_stop: StopAction) {
    imp::start(on_stop);
}
