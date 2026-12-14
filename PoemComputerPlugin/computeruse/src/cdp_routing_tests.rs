use super::*;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::AtomicUsize;

/// An anonymous pipe as `(read, write)` files, standing in for the browser's pipe ends.
fn pipe_pair() -> (File, File) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreatePipe(
            r: *mut *mut std::ffi::c_void,
            w: *mut *mut std::ffi::c_void,
            a: *const std::ffi::c_void,
            s: u32,
        ) -> i32;
    }
    let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: out-pointers are valid locals; each handle is wrapped exactly once below.
    unsafe {
        assert_ne!(CreatePipe(&mut read, &mut write, std::ptr::null(), 0), 0);
        (File::from_raw_handle(read), File::from_raw_handle(write))
    }
}

type Seen = Arc<Mutex<Vec<(String, Value)>>>;

/// Fake Chromium: answers the target calls and the metrics query, acks everything else, and
/// records every `(method, params)` it receives.
fn spawn_fake_browser(mut commands: File, mut replies: File, seen: Seen) {
    thread::spawn(move || {
        let mut message = Vec::new();
        let mut byte = [0u8; 1];
        while commands.read(&mut byte).unwrap_or(0) == 1 {
            if byte[0] != 0 {
                message.push(byte[0]);
                continue;
            }
            let request: Value = serde_json::from_slice(&message).unwrap();
            message.clear();
            let method = request["method"].as_str().unwrap().to_string();
            lock(&seen).push((method.clone(), request["params"].clone()));
            let result = match method.as_str() {
                "Target.getTargets" => json!({"targetInfos": [{"type": "page", "targetId": "P1"}]}),
                "Target.attachToTarget" => json!({"sessionId": "S1"}),
                "Runtime.evaluate" => {
                    json!({"result": {"value": "{\"iw\":1037,\"ih\":799,\"ow\":1050,\"oh\":892}"}})
                }
                _ => json!({}),
            };
            let mut out =
                serde_json::to_vec(&json!({"id": request["id"], "result": result})).unwrap();
            out.push(0);
            if replies.write_all(&out).is_err() {
                break;
            }
        }
    });
}

struct CdpLauncher {
    seen: Seen,
    cdp_launches: AtomicUsize,
    plain_launches: AtomicUsize,
}

impl AppLauncher for CdpLauncher {
    fn launch(&self, _app: &str, _args: &[String]) -> Result<u32, String> {
        self.plain_launches.fetch_add(1, Ordering::SeqCst);
        Ok(500)
    }

    fn launch_browser_with_cdp(
        &self,
        _app: &str,
        _args: &[String],
    ) -> Result<(u32, File, File), String> {
        self.cdp_launches.fetch_add(1, Ordering::SeqCst);
        let (browser_reads, we_write) = pipe_pair();
        let (we_read, browser_writes) = pipe_pair();
        spawn_fake_browser(browser_reads, browser_writes, Arc::clone(&self.seen));
        Ok((500, we_write, we_read))
    }
}

/// A hidden backend with a granted Chrome window (pid 500, hwnd 7, 2100x1784 physical px).
fn chrome_backend() -> (CuaDriverBackend, Arc<CdpLauncher>, Seen) {
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let launcher = Arc::new(CdpLauncher {
        seen: Arc::clone(&seen),
        cdp_launches: AtomicUsize::new(0),
        plain_launches: AtomicUsize::new(0),
    });
    let window = json!({
        "app_name": "chrome", "title": "page", "pid": 500, "window_id": 7, "z_index": 1,
        "is_on_screen": true, "minimized": false,
        "bounds": {"x": 0, "y": 0, "width": 2100, "height": 1784}
    });
    let transport = MockTransport {
        calls: Arc::new(Mutex::new(Vec::new())),
        cancels: Arc::new(AtomicUsize::new(0)),
        tools: Ok(required_tools()),
        responder: Box::new(move |name, _args| match name {
            "list_windows" => Ok(ok(json!({"windows": [window.clone()]}))),
            "list_apps" => Ok(ok(json!({"apps": []}))),
            "get_window_state" => Ok(CuaToolResult {
                structured: json!({"capture_id": "cap-1"}),
                content: vec![json!({
                    "type": "image",
                    "data": BASE64_STANDARD.encode(png_bytes(&solid(200, 100, [200, 0, 0]))),
                    "mimeType": "image/png"
                })],
            }),
            _ => Ok(ok(json!({}))),
        }),
    };
    let backend = CuaDriverBackend::with_transport(Arc::new(transport))
        .with_hidden_desktop()
        .with_app_launcher(launcher.clone())
        .with_launch_window_wait(Duration::from_millis(500));
    backend.target_grants().replace(["chrome".to_string()]);
    (backend, launcher, seen)
}

fn methods(seen: &Seen) -> Vec<String> {
    lock(seen).iter().map(|(method, _)| method.clone()).collect()
}

fn driver_input_calls(backend: &CuaDriverBackend) -> usize {
    lock(&backend.recorded_calls)
        .iter()
        .filter(|(name, _)| {
            matches!(name.as_str(), "click" | "type_text" | "press_key" | "hotkey" | "scroll" | "drag")
        })
        .count()
}

#[test]
fn chrome_launch_uses_the_cdp_pipe_not_a_plain_launch() {
    let (backend, launcher, _) = chrome_backend();
    backend
        .helper_result("open_app", json!({"bundleId": "chrome", "url": "https://example.com/"}))
        .unwrap();
    assert_eq!(launcher.cdp_launches.load(Ordering::SeqCst), 1);
    assert_eq!(launcher.plain_launches.load(Ordering::SeqCst), 0);
}

#[test]
fn click_type_key_and_scroll_in_chrome_go_through_cdp_and_never_the_driver() {
    let (backend, _launcher, seen) = chrome_backend();
    backend.helper_result("open_app", json!({"bundleId": "chrome"})).unwrap();

    backend
        .helper_result("click", json!({"x": 1013, "y": 373, "windowId": 7, "pid": 500}))
        .expect("click");
    backend
        .helper_result("type", json!({"text": "三角洲", "windowId": 7, "pid": 500}))
        .expect("type");
    backend
        .helper_result("key", json!({"keySequence": "ctrl+a", "windowId": 7, "pid": 500}))
        .expect("key");
    backend
        .helper_result("key", json!({"keySequence": "return", "windowId": 7, "pid": 500}))
        .expect("enter");
    backend
        .helper_result("scroll", json!({"x": 1013, "y": 373, "deltaY": -3, "windowId": 7, "pid": 500}))
        .expect("scroll");

    let names = methods(&seen);
    assert!(names.contains(&"Input.dispatchMouseEvent".to_string()), "{names:?}");
    assert!(names.contains(&"Input.insertText".to_string()), "{names:?}");
    assert!(names.contains(&"Input.dispatchKeyEvent".to_string()), "{names:?}");
    assert_eq!(driver_input_calls(&backend), 0, "no input may reach the cua-driver for Chrome");

    let seen = lock(&seen);
    let text = seen.iter().find(|(method, _)| method == "Input.insertText").unwrap();
    assert_eq!(text.1["text"], "三角洲");
    let pressed = seen
        .iter()
        .find(|(method, params)| method == "Input.dispatchMouseEvent" && params["type"] == "mousePressed")
        .unwrap();
    // dpr 2: window-local (1013, 373) is page (500, 100) once the toolbar and frame are removed.
    assert_eq!(pressed.1["x"], 500.0);
    assert_eq!(pressed.1["y"], 100.0);
    let wheel = seen.iter().find(|(_, params)| params["type"] == "mouseWheel").unwrap();
    assert_eq!(wheel.1["deltaY"], 300.0, "deltaY -3 is three notches down");
    // Ctrl+A is a raw key with the control modifier and no text.
    let ctrl_a = seen
        .iter()
        .find(|(method, params)| method == "Input.dispatchKeyEvent" && params["modifiers"] == 2)
        .unwrap();
    assert_eq!(ctrl_a.1["type"], "rawKeyDown");
}

#[test]
fn a_window_without_a_cdp_channel_still_uses_the_driver() {
    let (backend, _launcher, seen) = chrome_backend();
    // No Chrome launch happened, so there is no channel for pid 500.
    let _ = backend.helper_result("click", json!({"x": 10, "y": 10, "windowId": 7, "pid": 500}));
    assert!(methods(&seen).is_empty());
    assert_eq!(driver_input_calls(&backend), 1);
}
