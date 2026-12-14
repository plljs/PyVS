//! Live end-to-end check of the hidden-desktop computer-use path (Windows only, `#[ignore]`).
//!
//! The test builds the provider chain exactly as `run_computer_use_mcp_from_stdio` does
//! (`try_into_provider_with_isolation` with `IsolationMode::HiddenDesktop`), wraps it in a
//! `ComputerUseSessionRuntime`, and drives the real `run_computer_use_mcp_stdio_loop_with_runtime`
//! with JSON-RPC lines. Only the private desktop is touched: the test never sends input to the
//! user's desktop, and it checks that the user's cursor, foreground window, and the protected
//! pid from `POEM_TEST_PROTECT_PID` are unchanged.
//!
//! The permission command is a test-only script written into a temp directory. It is not
//! shipped. It grants exactly the app the model requested in `request_access`.

#![cfg(all(windows, test))]

use crate::computer_use::{
    COMPUTER_USE_PERMISSION_COMMAND_ENV, ComputerUseProviderChoice, ComputerUseRuntimeCapabilities,
    ComputerUseSessionRuntime, run_computer_use_mcp_stdio_loop_with_runtime,
};
use crate::computer_use_cua::IsolationMode;
use crate::computer_use_vdesk::probe;
use serde_json::{Value, json};
use std::io::Cursor;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Test-only permission script. Reads the request on stdin, grants exactly the requested
/// `bundleId`s at the tier the policy proposes (`proposedTier`), and nothing else.
///
/// Requests carry resolved apps as `apps_for_dialog` entries: identity under `resolved`
/// (`bundleId`, `displayName`), the tier under `proposedTier`.
const PERMISSION_SCRIPT: &str = r#"
$raw = [Console]::In.ReadToEnd()
$logDir = Split-Path -Parent $MyInvocation.MyCommand.Path
Add-Content -Path (Join-Path $logDir 'permission-calls.log') -Value $raw
$req = $raw | ConvertFrom-Json
$granted = @()
foreach ($app in $req.apps) {
  $bundle = if ($app.resolved) { $app.resolved.bundleId } else { $app.requestedName }
  $name = if ($app.resolved) { $app.resolved.displayName } else { $app.requestedName }
  $granted += @{ bundleId = $bundle; displayName = $name; tier = $app.proposedTier }
}
@{ granted = $granted; deniedApps = @(); policyDenied = @() } | ConvertTo-Json -Depth 6 -Compress
"#;

fn tools_call(id: u64, name: &str, arguments: Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    })
    .to_string()
}

/// Runs one JSON-RPC session over the real stdio loop and returns responses keyed by id.
fn run_session(
    runtime: &ComputerUseSessionRuntime<crate::ComputerUsePythonBridgeProvider>,
    lines: &[String],
) -> Vec<Value> {
    let input = lines.join("\n") + "\n";
    let mut output: Vec<u8> = Vec::new();
    run_computer_use_mcp_stdio_loop_with_runtime(Cursor::new(input.into_bytes()), &mut output, runtime)
        .expect("stdio loop");
    String::from_utf8(output)
        .expect("utf-8 output")
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<Value>(line).expect("json-rpc line"))
        .collect()
}

fn response_for(responses: &[Value], id: u64) -> &Value {
    responses
        .iter()
        .find(|response| response["id"] == json!(id))
        .unwrap_or_else(|| panic!("no response for id {id}: {responses:?}"))
}

/// Text content of a tool result, joined.
fn text_of(response: &Value) -> String {
    response["result"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_error(response: &Value) -> bool {
    response["result"]["isError"].as_bool() == Some(true)
}

/// First image content of a tool result as (mime, base64).
fn image_of(response: &Value) -> Option<(String, String)> {
    response["result"]["content"]
        .as_array()?
        .iter()
        .find(|item| item["type"] == "image")
        .map(|item| {
            (
                item["mimeType"].as_str().unwrap_or_default().to_string(),
                item["data"].as_str().unwrap_or_default().to_string(),
            )
        })
}

/// Decodes a JPEG and returns (width, height, pixels) so the test can count colors.
fn decode_jpeg(base64_data: &str) -> image::RgbImage {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64_data)
        .expect("base64 image");
    image::load_from_memory(&bytes).expect("decodable jpeg").to_rgb8()
}

/// Count of pixels whose channels differ (a non-gray pixel), a proxy for real app content.
fn non_gray_pixels(image: &image::RgbImage) -> usize {
    image
        .pixels()
        .filter(|pixel| {
            let [r, g, b] = pixel.0;
            r.abs_diff(g) > 12 || g.abs_diff(b) > 12 || r.abs_diff(b) > 12
        })
        .count()
}

/// Number of pixels that differ between two same-size images.
fn differing_pixels(a: &image::RgbImage, b: &image::RgbImage) -> usize {
    if a.dimensions() != b.dimensions() {
        return usize::MAX;
    }
    a.pixels().zip(b.pixels()).filter(|(p, q)| p != q).count()
}

/// Up to 60 characters of `haystack` around the match at byte `idx`, whitespace collapsed.
fn snippet_around(haystack: &str, idx: usize, len: usize) -> String {
    let start = haystack[..idx].char_indices().rev().nth(30).map_or(0, |(i, _)| i);
    let end_from = (idx + len).min(haystack.len());
    let end = haystack[end_from..]
        .char_indices()
        .nth(30)
        .map_or(haystack.len(), |(i, _)| end_from + i);
    haystack[start..end].split_whitespace().collect::<Vec<_>>().join(" ")
}

fn process_alive(pid: u32) -> bool {
    probe::process_alive(pid)
}

/// Per-step timeline of the user's foreground window. `step` records the time since the
/// trace started and the foreground window handle. When the handle changed since the previous
/// step, it also records the owner process (pid and image name), so a failing assertion can
/// name the process that took focus.
struct StepTrace {
    start: Instant,
    last_fg: usize,
    lines: Vec<String>,
    changes: Vec<String>,
}

impl StepTrace {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            last_fg: probe::foreground_window(),
            lines: Vec::new(),
            changes: Vec::new(),
        }
    }

    fn step(&mut self, label: &str) {
        let fg = probe::foreground_window();
        let ms = self.start.elapsed().as_millis();
        let mut line = format!("[+{ms:>6} ms] {label}: fg={fg:#x}");
        if fg != self.last_fg {
            let owner = match probe::foreground_owner() {
                Some((pid, image)) => format!("pid={pid} image={image}"),
                None => "owner unknown".to_string(),
            };
            line.push_str(&format!(
                " FOCUS CHANGED {:#x} -> {fg:#x}, new owner {owner}",
                self.last_fg
            ));
            self.changes.push(line.clone());
            self.last_fg = fg;
        }
        self.lines.push(line);
    }
}

fn write_permission_script(dir: &PathBuf) -> PathBuf {
    std::fs::create_dir_all(dir).expect("temp dir");
    let path = dir.join("grant-requested-app.ps1");
    std::fs::write(&path, PERMISSION_SCRIPT).expect("write permission script");
    path
}

#[test]
#[ignore = "obsolete: Windows Notepad is packaged and must be refused on hidden desktop"]
fn hidden_desktop_notepad_end_to_end_legacy() {
    let driver_exe = std::env::var(crate::CUA_DRIVER_EXE_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("D:/poem/cua-target/release/cua-driver.exe"));
    let protect_pid = std::env::var("POEM_TEST_PROTECT_PID")
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok());
    let cursor_before = probe::cursor_pos();
    let foreground_before = probe::foreground_window();
    let mut trace = StepTrace::new();

    // Test-only permission command in a temp dir, passed through the env the production
    // provider reads. Not shipped.
    let temp = std::env::temp_dir().join(format!("poem-e2e-{}", std::process::id()));
    let script = write_permission_script(&temp);
    let shell_command = serde_json::to_string(&vec![
        "powershell.exe".to_string(),
        "-NoProfile".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-File".to_string(),
        script.to_string_lossy().into_owned(),
    ])
    .expect("command json");
    // SAFETY: this test is single-threaded for env access; the env is restored at test end.
    unsafe { std::env::set_var(COMPUTER_USE_PERMISSION_COMMAND_ENV, &shell_command) };

    // Same chain as run_computer_use_mcp_from_stdio with isolation hidden-desktop.
    let choice = ComputerUseProviderChoice::CuaDriver(driver_exe);
    let provider = choice
        .try_into_provider_with_isolation(IsolationMode::HiddenDesktop)
        .expect("hidden desktop provider must start");
    let _session_guard = provider.cua_session_guard();
    let hidden_guard = provider.hidden_desktop_guard().expect("hidden desktop guard");
    let health = provider.health_check();

    assert!(health.ready, "health: {:?}", health.error);
    let runtime = ComputerUseSessionRuntime::new(
        provider,
        ComputerUseRuntimeCapabilities {
            teach_mode: false,
            desktop_provider: true,
            screenshot_filtering: true,
            os_permissions: health.os_permissions,
            ..Default::default()
        },
    );

    let mut report: Vec<String> = Vec::new();
    let tools_list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string();
    let responses = run_session(&runtime, &[tools_list]);
    let names: Vec<String> = response_for(&responses, 1)["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_string))
        .collect();
    report.push(format!("tools/list: PASS {} tools", names.len()));
    for required in ["request_access", "open_application", "screenshot", "left_click", "type", "key", "scroll", "cursor_position", "list_granted_applications"] {
        assert!(names.iter().any(|name| name == required), "missing tool {required}: {names:?}");
    }

    // request_access: grants Notepad through the runtime.
    let access = tools_call(2, "request_access", json!({"apps": ["Notepad"], "reason": "e2e"}));
    let responses = run_session(&runtime, &[access]);
    trace.step("request_access");
    let response = response_for(&responses, 2);
    report.push(format!(
        "request_access: {} {}",
        if is_error(response) { "FAIL" } else { "PASS" },
        text_of(response)
    ));

    // open_application: the model names the executable.
    let open = tools_call(3, "open_application", json!({"app": "notepad.exe"}));
    let responses = run_session(&runtime, &[open]);
    trace.step("open_application");
    let response = response_for(&responses, 3);
    report.push(format!(
        "open_application notepad.exe: {} {}",
        if is_error(response) { "FAIL" } else { "PASS" },
        text_of(response)
    ));

    // Poll screenshots until Notepad's composite is non-trivial, up to 15 s.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut first_image = None;
    let mut id = 10u64;
    while Instant::now() < deadline {
        id += 1;
        let responses = run_session(&runtime, &[tools_call(id, "screenshot", json!({}))]);
        let response = response_for(&responses, id);
        if let Some((mime, data)) = image_of(response) {
            let decoded = decode_jpeg(&data);
            if non_gray_pixels(&decoded) > 2000 {
                first_image = Some((mime, data, decoded));
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    match &first_image {
        Some((mime, data, decoded)) => {
            let (w, h) = decoded.dimensions();
            let ok = mime == "image/jpeg" && !(w == 1280 && h == 720) && non_gray_pixels(decoded) > 2000;
            report.push(format!(
                "screenshot #1: {} {mime} {w}x{h} base64={}B non_gray_px={}",
                if ok { "PASS" } else { "FAIL" },
                data.len(),
                non_gray_pixels(decoded)
            ));
            assert!(ok, "first screenshot not a real composite: {w}x{h} {mime}");
        }
        None => {
            report.push("screenshot #1: FAIL no non-trivial composite within 15 s".to_string());
            panic!("no non-trivial screenshot; report so far: {report:#?}");
        }
    }
    trace.step("screenshot #1 composite");
    let (_, _, before_image) = first_image.expect("first image");

    // left_click inside the Notepad text area. The composite is the granted window, so the
    // click lands at the window-local point of the composite center.
    let (w, h) = before_image.dimensions();
    let click_at = json!({"coordinate": [w / 2, h / 2]});
    let responses = run_session(&runtime, &[tools_call(40, "left_click", click_at)]);
    trace.step("left_click");
    let response = response_for(&responses, 40);
    let click_ok = !is_error(response);
    report.push(format!(
        "left_click: {} {}",
        if click_ok { "PASS" } else { "FAIL" },
        text_of(response)
    ));

    // The backend's own recorded driver calls name the window and the point the click used.
    // The last `click` call is the one the left_click step produced.
    let backend = hidden_guard.backend();
    let click_args: Option<Value> = backend
        .recorded_calls()
        .into_iter()
        .rev()
        .find(|(name, _)| name == "click")
        .map(|(_, args)| args);
    let arg = |key: &str| click_args.as_ref().map_or("none".to_string(), |args| args[key].to_string());
    let click_scope_ok = click_args.as_ref().is_some_and(|args| {
        args["scope"] == json!("window")
            && args["delivery_mode"] == json!("background")
            && !args.to_string().contains("foreground")
    });
    report.push(format!(
        "left_click driver call: {} scope={} delivery_mode={} window_local=({},{}) pid={} window_id={} composite_click=({}, {})",
        if click_ok && click_scope_ok { "PASS" } else { "FAIL" },
        arg("scope"),
        arg("delivery_mode"),
        arg("x"),
        arg("y"),
        arg("pid"),
        arg("window_id"),
        w / 2,
        h / 2
    ));

    // type a unique token. The pixel diff below is not evidence of typing; the accessibility
    // tree of the clicked window is read back and must contain the token.
    const TOKEN: &str = "poemE2E7";
    let responses = run_session(&runtime, &[tools_call(41, "type", json!({"text": TOKEN}))]);
    trace.step("type");
    let response = response_for(&responses, 41);
    let type_ok = !is_error(response);
    report.push(format!(
        "type \"{TOKEN}\" call: {} {}",
        if type_ok { "PASS" } else { "FAIL" },
        text_of(response)
    ));

    // screenshot again and compare with the first. Informational only.
    let responses = run_session(&runtime, &[tools_call(42, "screenshot", json!({}))]);
    let response = response_for(&responses, 42);
    match image_of(response) {
        Some((_, data)) => {
            let after = decode_jpeg(&data);
            let diff = differing_pixels(&before_image, &after);
            report.push(format!("screenshot #2 vs #1: INFO differing_px={diff} (not typing evidence)"));
        }
        None => report.push(format!("screenshot #2: FAIL {}", text_of(response))),
    }

    // Typing evidence: read the clicked window's accessibility tree through the same backend.
    let pid = click_args.as_ref().and_then(|args| args["pid"].as_u64());
    let window_id = click_args.as_ref().and_then(|args| args["window_id"].as_u64());
    let tree = match (pid, window_id) {
        (Some(pid), Some(window_id)) => backend.raw_tool_call(
            "get_window_state",
            json!({
                "pid": pid,
                "window_id": window_id,
                "include_screenshot": false,
                "include_accessibility_tree": true
            }),
        ),
        _ => Err("no window-scoped click recorded, so there is no window to read".to_string()),
    };
    let typed_evidence = match &tree {
        Ok(result) => {
            let mut haystack = result.structured.to_string();
            for item in &result.content {
                haystack.push('\n');
                haystack.push_str(&item.to_string());
            }
            haystack.find(TOKEN).map(|idx| snippet_around(&haystack, idx, TOKEN.len()))
        }
        Err(_) => None,
    };
    let tree_error = match &tree {
        Err(error) => error.clone(),
        Ok(_) => String::new(),
    };
    report.push(format!(
        "typing evidence (accessibility tree of pid={pid:?} window_id={window_id:?}) \"{TOKEN}\": {} {}",
        if typed_evidence.is_some() && type_ok { "PASS" } else { "FAIL" },
        match &typed_evidence {
            Some(snippet) => format!("matched: ...{snippet}..."),
            None if tree_error.is_empty() => "token not found in tree".to_string(),
            None => format!("get_window_state error: {tree_error}"),
        }
    ));

    // Backspace through the bridge  tool. The driver reports effect=unverifiable, so the
    // evidence is the accessibility tree: the token must lose its last character.
    let responses = run_session(&runtime, &[tools_call(47, "key", json!({"text": "backspace"}))]);
    trace.step("key backspace");
    let response = response_for(&responses, 47);
    let backspace_call_ok = !is_error(response);
    let tree_after = match (pid, window_id) {
        (Some(pid), Some(window_id)) => backend
            .raw_tool_call(
                "get_window_state",
                json!({"pid": pid, "window_id": window_id, "include_screenshot": false, "include_accessibility_tree": true}),
            )
            .map(|result| result.structured.to_string()),
        _ => Err("no window".to_string()),
    };
    let backspace_effect = match &tree_after {
        Ok(text) => {
            let before_len = typed_evidence.as_deref().map(|_| TOKEN.len()).unwrap_or(0);
            before_len > 0 && text.contains(&TOKEN[..TOKEN.len() - 1]) && !text.contains(&format!("{TOKEN} - Notepad"))
        }
        Err(_) => false,
    };
    report.push(format!(
        "key backspace (accessibility tree loses last char of {TOKEN}): {} call_ok={backspace_call_ok} {}",
        if backspace_call_ok && backspace_effect { "PASS" } else { "FAIL" },
        text_of(response)
    ));

    // key "End".
    let responses = run_session(&runtime, &[tools_call(43, "key", json!({"text": "End"}))]);
    trace.step("key End");
    let response = response_for(&responses, 43);
    report.push(format!(
        "key End: {} {}",
        if is_error(response) { "FAIL" } else { "PASS" },
        text_of(response)
    ));

    // scroll inside the window. The isolated background mode refuses scroll for apps that only
    // accept foreground scroll (Notepad). That refusal is an expected limit; any other error fails.
    let responses = run_session(
        &runtime,
        &[tools_call(44, "scroll", json!({"coordinate": [w / 2, h / 2], "scroll_direction": "down", "scroll_amount": 1}))],
    );
    trace.step("scroll");
    let response = response_for(&responses, 44);
    let scroll_status = if !is_error(response) {
        "PASS"
    } else if text_of(response).contains("not supported in the isolated background mode") {
        "PASS-EXPECTED-LIMIT"
    } else {
        "FAIL"
    };
    report.push(format!("scroll: {scroll_status} {}", text_of(response)));

    // cursor_position and list_granted_applications.
    // One call per session: the runtime rejects a second tool request while one is active.
    let responses = run_session(&runtime, &[tools_call(45, "cursor_position", json!({}))]);
    let response = response_for(&responses, 45);
    let cursor_text = text_of(response);
    let cursor_value: Option<Value> = serde_json::from_str(&cursor_text).ok();
    // Isolated mode: the answer is where the agent last acted, in composite image pixels, and
    // carries the isolated note. It must not be the hidden desktop's physical cursor.
    let cursor_ok = !is_error(response)
        && cursor_value.as_ref().is_some_and(|value| {
            value["coordinateSpace"] == json!("image_pixels")
                && value["note"]
                    .as_str()
                    .is_some_and(|note| note.contains("isolated mode: the position shown is where the agent last acted"))
        });
    report.push(format!(
        "cursor_position: {} {cursor_text}",
        if cursor_ok { "PASS" } else { "FAIL" }
    ));

    let responses = run_session(&runtime, &[tools_call(46, "list_granted_applications", json!({}))]);
    let response = response_for(&responses, 46);
    report.push(format!(
        "list_granted_applications: {} {}",
        if is_error(response) { "FAIL" } else { "PASS" },
        text_of(response)
    ));

    // Teardown: the guard ends the session and terminates everything on the private desktop.
    // Pids on the hidden desktop right before teardown. The guard still holds the backend, so
    // the snapshot reads live state. An empty set would make the leftover check vacuous.
    let mut spawned_before_drop = hidden_guard.window_pids();
    spawned_before_drop.sort_unstable();
    spawned_before_drop.dedup();
    assert!(
        !spawned_before_drop.is_empty(),
        "no hidden-desktop pids were observed before teardown; leftover check would be vacuous"
    );
    drop(hidden_guard);
    drop(_session_guard);
    drop(runtime);

    let deadline = Instant::now() + Duration::from_secs(10);
    let leftovers = loop {
        let alive: Vec<u32> = spawned_before_drop
            .iter()
            .copied()
            .filter(|pid| process_alive(*pid))
            .collect();
        if alive.is_empty() || Instant::now() >= deadline {
            break alive;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    report.push(format!(
        "teardown: {} leftover_pids={leftovers:?} (checked {:?})",
        if leftovers.is_empty() { "PASS" } else { "FAIL" },
        spawned_before_drop
    ));

    let cursor_after = probe::cursor_pos();
    let foreground_after = probe::foreground_window();
    report.push(format!(
        "user cursor unchanged: {} {:?} -> {:?}",
        if cursor_after == cursor_before { "PASS" } else { "FAIL" },
        cursor_before,
        cursor_after
    ));
    report.push(format!(
        "user foreground unchanged: {} {:#x} -> {:#x}",
        if foreground_after == foreground_before { "PASS" } else { "FAIL" },
        foreground_before,
        foreground_after
    ));
    if let Some(protect) = protect_pid {
        let alive = process_alive(protect);
        report.push(format!(
            "protected pid {protect} alive: {}",
            if alive { "PASS" } else { "FAIL" }
        ));
        assert!(alive, "protected pid {protect} was killed");
    }
    if std::env::var_os("POEM_E2E_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(&temp);
    }
    unsafe { std::env::remove_var(COMPUTER_USE_PERMISSION_COMMAND_ENV) };

    eprintln!("==== hidden_desktop_end_to_end report ====");
    for line in &report {
        eprintln!("{line}");
    }
    eprintln!("==== hidden_desktop_end_to_end foreground trace ====");
    for line in &trace.lines {
        eprintln!("{line}");
    }
    let focus_taken = trace.changes.join("; ");
    // Every step must PASS. The report is printed first, so a failing step is visible in full.
    let failed: Vec<&String> = report.iter().filter(|line| line.contains(": FAIL") || line.contains(" FAIL ")).collect();
    assert!(failed.is_empty(), "end-to-end steps failed: {failed:#?}");
    assert!(leftovers.is_empty(), "processes left after teardown: {leftovers:?}");
    assert_eq!(cursor_after, cursor_before, "user cursor moved");
    assert_eq!(
        foreground_after, foreground_before,
        "user foreground changed; focus changes during the run: [{focus_taken}]"
    );
}

// ---------------------------------------------------------------------------------------------
// Compat matrix: browsers on the hidden desktop (Windows only, `#[ignore]`).
//
// Browsers are launched with `HiddenDesktop::launch_app` and a fresh `--user-data-dir` under
// D:\poem\cua-smoke\compat. The bridge's `open_application` is not used: it passes no arguments,
// so a browser would hand off to the user's running instance on the default profile.
//
// Each action gets one row: `app | action | STATUS | evidence`. STATUS is one of
//   PASS               the driver call succeeded and the observable effect is present
//   PASS-EXPECTED-LIMIT the driver refused with the isolated background mode message
//   NO-EFFECT          the driver call succeeded but the tree or screenshot shows no change
//   UNVERIFIED         the call succeeded but the accessibility tree could not be read
//   FAIL               any other driver error, or a broken precondition
//   SKIPPED            the app could not be launched on the hidden desktop
// The test fails only on FAIL rows and on teardown, cursor, foreground, or protected-pid checks.
// ---------------------------------------------------------------------------------------------

/// A browser under test.
struct CompatApp {
    key: &'static str,
    grant_name: &'static str,
    exe: &'static str,
    launch_args: fn(&str) -> Vec<String>,
}

type CompatRuntime = ComputerUseSessionRuntime<crate::ComputerUsePythonBridgeProvider>;

/// Launch arguments for apps that need none.
fn no_launch_args(_profile: &str) -> Vec<String> {
    Vec::new()
}

const CHROME: CompatApp = CompatApp {
    key: "chrome",
    grant_name: "Chrome",
    exe: "chrome.exe",
    launch_args: compat_launch_args,
};
// Edge is requested by exe name: the hidden-desktop resolver matches the requested name against
// the exe via App Paths, and "Edge" alone was reported not_installed.
const EDGE: CompatApp = CompatApp {
    key: "edge",
    grant_name: "msedge.exe",
    exe: "msedge.exe",
    launch_args: compat_launch_args,
};
// Requested by exe name, as for Edge: the display name "Calculator" was reported not_installed.
const CALCULATOR: CompatApp = CompatApp {
    key: "calculator",
    grant_name: "calc.exe",
    exe: "calc.exe",
    launch_args: no_launch_args,
};
const PAINT: CompatApp = CompatApp {
    key: "paint",
    grant_name: "mspaint.exe",
    exe: "mspaint.exe",
    launch_args: no_launch_args,
};

/// Full-width text input in the top half of the page, then a tall gradient for scroll checks.
/// The input is autofocused and covers the window center, so a center click lands in it.
const COMPAT_PAGE: &str = "<title>poemcompat</title><body style=\"margin:0\"><input autofocus style=\"display:block;width:100vw;height:50vh;font-size:48px;border:0;box-sizing:border-box;outline:none\"><div style=\"height:6000px;background:linear-gradient(#f00,#00f)\"></div>";

fn compat_launch_args(profile: &str) -> Vec<String> {
    vec![
        format!("--user-data-dir={profile}"),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--new-window".to_string(),
        "--window-size=1280,800".to_string(),
        format!("data:text/html,{}", percent_encode(COMPAT_PAGE)),
    ]
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

fn push_row(report: &mut Vec<String>, app: &CompatApp, action: &str, status: &str, evidence: impl AsRef<str>) {
    report.push(format!("{} | {action} | {status} | {}", app.key, evidence.as_ref()));
}

fn call_one(
    runtime: &ComputerUseSessionRuntime<crate::ComputerUsePythonBridgeProvider>,
    id: u64,
    name: &str,
    arguments: Value,
) -> Value {
    let responses = run_session(runtime, &[tools_call(id, name, arguments)]);
    response_for(&responses, id).clone()
}

fn screenshot_now(
    runtime: &ComputerUseSessionRuntime<crate::ComputerUsePythonBridgeProvider>,
    id: u64,
) -> Result<image::RgbImage, String> {
    let response = call_one(runtime, id, "screenshot", json!({}));
    if is_error(&response) {
        return Err(text_of(&response));
    }
    match image_of(&response) {
        Some((_, data)) => Ok(decode_jpeg(&data)),
        None => Err(format!("no image in screenshot: {}", text_of(&response))),
    }
}

/// Status from the driver answer first, then the observable effect.
fn classify(response: &Value, effect: &Result<bool, String>) -> &'static str {
    if is_error(response) {
        let text = text_of(response);
        return if text.contains("not supported in the isolated background mode") {
            "PASS-EXPECTED-LIMIT"
        } else if text.contains("clicks and typing are blocked") || text.contains("granted at tier \"read\"") {
            // Grant policy: browsers are granted at tier "read" (screenshots only).
            "BLOCKED-POLICY"
        } else {
            "FAIL"
        };
    }
    match effect {
        Ok(true) => "PASS",
        Ok(false) => "NO-EFFECT",
        Err(_) => "UNVERIFIED",
    }
}

fn last_call_args(backend: &crate::computer_use_cua::CuaDriverBackend, name: &str) -> Option<Value> {
    backend
        .recorded_calls()
        .into_iter()
        .rev()
        .find(|(recorded, _)| recorded == name)
        .map(|(_, args)| args)
}

/// Accessibility tree of the window as one string (structured part plus content items).
fn read_tree(
    backend: &crate::computer_use_cua::CuaDriverBackend,
    pid: Option<u64>,
    window_id: Option<u64>,
) -> Result<String, String> {
    match (pid, window_id) {
        (Some(pid), Some(window_id)) => backend
            .raw_tool_call(
                "get_window_state",
                json!({"pid": pid, "window_id": window_id, "include_screenshot": false, "include_accessibility_tree": true}),
            )
            .map(|result| {
                let mut haystack = result.structured.to_string();
                for item in &result.content {
                    haystack.push('\n');
                    haystack.push_str(&item.to_string());
                }
                haystack
            }),
        _ => Err("no window-scoped click recorded, so there is no window to read".to_string()),
    }
}

fn describe_tree(tree: &Result<String, String>, needle: &str) -> String {
    match tree {
        Ok(text) => match text.find(needle) {
            Some(idx) => format!("found: ...{}...", snippet_around(text, idx, needle.len())),
            None => "absent from tree".to_string(),
        },
        Err(error) => format!("tree error: {error}"),
    }
}

/// Image names of the calculator and paint hosts that a packaged or stub launch may leave running
/// outside the private desktop. `ApplicationFrameHost.exe` is also used by unrelated UWP apps, so a
/// new pid of it is reported, never acted on.
const HOST_IMAGES: [&str; 5] = ["calc.exe", "CalculatorApp.exe", "ApplicationFrameHost.exe", "mspaint.exe", "PaintStudio.View.exe"];

/// Parses `tasklist /FO CSV /NH` output into `(image name, pid)` for the watched images only.
/// Lines look like `"CalculatorApp.exe","1234","Console","1","12,345 K"`.
fn parse_tasklist_csv(text: &str) -> Vec<(String, u32)> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.trim().trim_matches('"').split("\",\"").collect();
            let name = fields.first()?.trim();
            let pid = fields.get(1)?.trim().parse::<u32>().ok()?;
            HOST_IMAGES
                .iter()
                .any(|watched| watched.eq_ignore_ascii_case(name))
                .then(|| (name.to_string(), pid))
        })
        .collect()
}

/// Entries of `after` that are not in `before` (same image name and pid). Pure; used for the
/// host-process leftover check.
fn new_host_processes(before: &[(String, u32)], after: &[(String, u32)]) -> Vec<(String, u32)> {
    after
        .iter()
        .filter(|entry| !before.contains(entry))
        .cloned()
        .collect()
}

/// Read-only snapshot of the watched host processes via `tasklist`. Nothing is killed.
fn snapshot_host_processes() -> Result<Vec<(String, u32)>, String> {
    let output = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .output()
        .map_err(|error| format!("tasklist could not run: {error}"))?;
    if !output.status.success() {
        return Err(format!("tasklist exited with {}", output.status));
    }
    Ok(parse_tasklist_csv(&String::from_utf8_lossy(&output.stdout)))
}

fn describe_effect(effect: &Result<bool, String>) -> String {
    match effect {
        Ok(true) => "effect visible".to_string(),
        Ok(false) => "no effect visible".to_string(),
        Err(error) => format!("unverified: {error}"),
    }
}

/// Requests, launches, and drives one app. Rows go into `report`.
fn compat_actions(
    app: &CompatApp,
    runtime: &ComputerUseSessionRuntime<crate::ComputerUsePythonBridgeProvider>,
    desktop: &crate::computer_use_vdesk::HiddenDesktop,
    hidden_guard: &crate::computer_use::HiddenDesktopGuard,
    profile: &str,
    report: &mut Vec<String>,
) {
    let backend = hidden_guard.backend();

    let access = call_one(runtime, 2, "request_access", json!({"apps": [app.grant_name], "reason": "compat"}));
    push_row(
        report,
        app,
        "request_access",
        if is_error(&access) { "FAIL" } else { "PASS" },
        text_of(&access),
    );
    if is_error(&access) {
        return;
    }

    push_row(
        report,
        app,
        "open_application",
        "NOT-RUN",
        "not called: bridge open_app passes no args, so a browser would reuse the user's default profile",
    );

    match desktop.launch_app(app.exe, &(app.launch_args)(profile)) {
        Ok(pid) => push_row(report, app, "launch", "PASS", format!("{} pid={pid} with fresh --user-data-dir", app.exe)),
        Err(error) => {
            push_row(report, app, "launch", "SKIPPED", format!("{} did not start on the hidden desktop: {error}", app.exe));
            return;
        }
    }

    // Poll for a non-trivial composite (up to 30 s).
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut before = None;
    let mut last_error = String::from("no screenshot taken");
    let mut id = 10u64;
    while Instant::now() < deadline {
        id += 1;
        match screenshot_now(runtime, id) {
            Ok(image) if non_gray_pixels(&image) > 2000 => {
                before = Some(image);
                break;
            }
            Ok(image) => last_error = format!("trivial composite {:?}", image.dimensions()),
            Err(error) => last_error = error,
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let Some(before) = before else {
        push_row(report, app, "screenshot", "FAIL", format!("no non-trivial composite within 30 s: {last_error}"));
        return;
    };
    let (w, h) = before.dimensions();
    push_row(
        report,
        app,
        "screenshot",
        "PASS",
        format!("{w}x{h} non_gray_px={}", non_gray_pixels(&before)),
    );

    // The driver rejects a click when the target changed since the last screenshot, and browsers
    // keep repainting while loading. Wait for two identical consecutive frames, then click.
    let settle_deadline = Instant::now() + Duration::from_secs(15);
    let mut prev = screenshot_now(runtime, 30).ok();
    let mut settle_id = 31u64;
    while Instant::now() < settle_deadline {
        std::thread::sleep(Duration::from_millis(700));
        let next = screenshot_now(runtime, settle_id).ok();
        settle_id += 1;
        if let (Some(a), Some(b)) = (&prev, &next) {
            if differing_pixels(a, b) == 0 {
                break;
            }
        }
        prev = next;
    }

    // left_click at the composite center, which is inside the page's text input. The guard
    // compares a patch at the click point with a fresh capture, so take a screenshot right before
    // each attempt and retry on pixel_stale only (up to 5 attempts; every attempt is recorded).
    let mut click = call_one(runtime, 40, "left_click", json!({"coordinate": [w / 2, h / 2]}));
    let mut attempts = 1;
    while is_error(&click) && text_of(&click).contains("changed since the last screenshot") && attempts < 5 {
        let _ = screenshot_now(runtime, 39 + attempts as u64);
        attempts += 1;
        click = call_one(runtime, 40 + attempts as u64, "left_click", json!({"coordinate": [w / 2, h / 2]}));
    }
    let click_note = format!("attempts={attempts}; ");
    let click_args = last_call_args(backend, "click");
    let scope_ok = click_args.as_ref().is_some_and(|args| {
        args["scope"] == json!("window")
            && args["delivery_mode"] == json!("background")
            && !args.to_string().contains("foreground")
    });
    let pid = click_args.as_ref().and_then(|args| args["pid"].as_u64());
    let window_id = click_args.as_ref().and_then(|args| args["window_id"].as_u64());
    let click_status = if is_error(&click) {
        classify(&click, &Ok(false))
    } else if scope_ok {
        "PASS"
    } else {
        "FAIL"
    };
    push_row(
        report,
        app,
        "left_click",
        click_status,
        format!(
            "{click_note}driver scope/delivery_mode checked; pid={pid:?} window_id={window_id:?}; {}",
            text_of(&click)
        ),
    );

    // type: the accessibility tree of the clicked window must contain the token.
    const TOKEN: &str = "poemE2E7";
    let typed = call_one(runtime, 41, "type", json!({"text": TOKEN}));
    let tree = read_tree(backend, pid, window_id);
    let effect = tree.clone().map(|text| text.contains(TOKEN));
    push_row(
        report,
        app,
        "type",
        classify(&typed, &effect),
        format!("\"{TOKEN}\" in a11y tree: {}; {}", describe_tree(&tree, TOKEN), text_of(&typed)),
    );

    // key backspace: the tree must hold the token minus its last character.
    let backspace = call_one(runtime, 47, "key", json!({"text": "backspace"}));
    let tree = read_tree(backend, pid, window_id);
    let prefix = &TOKEN[..TOKEN.len() - 1];
    let effect = tree.clone().map(|text| text.contains(prefix) && !text.contains(TOKEN));
    push_row(
        report,
        app,
        "key backspace",
        classify(&backspace, &effect),
        format!("tree: {}; {}", describe_tree(&tree, prefix), text_of(&backspace)),
    );

    // key End: Home, then "Q", then End, then "R". If End works, R lands after the token prefix.
    // If End does nothing, the caret stays after Q and the tree shows "QRpoemE2E".
    let home = call_one(runtime, 50, "key", json!({"text": "Home"}));
    push_row(report, app, "key Home (setup for End check)", classify(&home, &Ok(true)), text_of(&home));
    let q = call_one(runtime, 51, "type", json!({"text": "Q"}));
    let end = call_one(runtime, 52, "key", json!({"text": "End"}));
    let r = call_one(runtime, 53, "type", json!({"text": "R"}));
    let tree = read_tree(backend, pid, window_id);
    let expected = format!("Q{prefix}R");
    let effect = tree.clone().map(|text| text.contains(&expected));
    let end_error = if is_error(&q) || is_error(&r) { format!("; type Q/R error: {} / {}", text_of(&q), text_of(&r)) } else { String::new() };
    push_row(
        report,
        app,
        "key End",
        classify(&end, &effect),
        format!("expects \"{expected}\": {}; {}{end_error}", describe_tree(&tree, &expected), text_of(&end)),
    );

    // scroll: the composite must change after a down scroll (gradient below the input moves).
    let before_scroll = screenshot_now(runtime, 60);
    let scroll = call_one(
        runtime,
        61,
        "scroll",
        json!({"coordinate": [w / 2, h / 2], "scroll_direction": "down", "scroll_amount": 3}),
    );
    let after_scroll = screenshot_now(runtime, 62);
    let (scroll_effect, diff_text) = match (&before_scroll, &after_scroll) {
        (Ok(a), Ok(b)) => {
            let diff = differing_pixels(a, b);
            if diff == usize::MAX {
                (Err("composite size changed".to_string()), "size changed".to_string())
            } else {
                (Ok(diff > 2000), format!("differing_px={diff}"))
            }
        }
        (Err(error), _) | (_, Err(error)) => (Err(error.clone()), format!("screenshot error: {error}")),
    };
    push_row(
        report,
        app,
        "scroll",
        classify(&scroll, &scroll_effect),
        format!("{diff_text} ({}); {}", describe_effect(&scroll_effect), text_of(&scroll)),
    );

    let cursor = call_one(runtime, 70, "cursor_position", json!({}));
    push_row(
        report,
        app,
        "cursor_position",
        if is_error(&cursor) { "FAIL" } else { "PASS" },
        text_of(&cursor),
    );
    let granted = call_one(runtime, 71, "list_granted_applications", json!({}));
    push_row(
        report,
        app,
        "list_granted_applications",
        if is_error(&granted) { "FAIL" } else { "PASS" },
        text_of(&granted),
    );
}

/// Calculator: click the display area (not a button), type `12+3=`, and require `15` in the tree.
/// The display area is the top band of the window, so the click changes no value.
fn calculator_actions(
    app: &CompatApp,
    runtime: &CompatRuntime,
    hidden_guard: &crate::computer_use::HiddenDesktopGuard,
    report: &mut Vec<String>,
    trace: &mut StepTrace,
) {
    let backend = hidden_guard.backend();
    let access = call_one(runtime, 2, "request_access", json!({"apps": [app.grant_name], "reason": "compat"}));
    push_row(report, app, "request_access", if is_error(&access) { "FAIL" } else { "PASS" }, text_of(&access));
    trace.step("request_access");
    if is_error(&access) {
        return;
    }
    if !launch_for_flow(app, runtime, report) {
        return;
    }
    trace.step("open_application launch");
    let mut id = 10u64;
    let Some((w, h)) = poll_first_composite(runtime, &mut id) else {
        push_row(report, app, "screenshot", "FAIL", "no non-trivial composite within 30 s");
        return;
    };
    push_row(report, app, "screenshot", "PASS", format!("{w}x{h}"));
    trace.step("composite");

    // Display band: 15% of the height from the top of the composite. The click's effect is not
    // read here; the typed result below is the observable check.
    let display = call_one(runtime, 40, "left_click", json!({"coordinate": [w / 2, h * 15 / 100]}));
    trace.step("left_click (display band)");
    let click_args = last_call_args(backend, "click");
    let pid = click_args.as_ref().and_then(|args| args["pid"].as_u64());
    let window_id = click_args.as_ref().and_then(|args| args["window_id"].as_u64());
    let click_status = if is_error(&display) { classify(&display, &Ok(false)) } else { "PASS" };
    push_row(
        report,
        app,
        "left_click (display band)",
        click_status,
        format!("pid={pid:?} window_id={window_id:?}; {}", text_of(&display)),
    );

    let typed = call_one(runtime, 41, "type", json!({"text": "12+3="}));
    trace.step("type 12+3=");
    let tree = read_tree(backend, pid, window_id);
    let effect = tree.clone().map(|text| text.contains("15"));
    push_row(
        report,
        app,
        "type 12+3=",
        classify(&typed, &effect),
        format!("\"15\" in a11y tree: {}; {}", describe_tree(&tree, "15"), text_of(&typed)),
    );
}

/// Paint: click the canvas, drag a stroke, and require the composite to change. Paint's tree does
/// not expose canvas pixels, so the screenshot diff is the only effect check.
fn paint_actions(
    app: &CompatApp,
    runtime: &CompatRuntime,
    report: &mut Vec<String>,
    trace: &mut StepTrace,
) {
    let access = call_one(runtime, 2, "request_access", json!({"apps": [app.grant_name], "reason": "compat"}));
    push_row(report, app, "request_access", if is_error(&access) { "FAIL" } else { "PASS" }, text_of(&access));
    trace.step("request_access");
    if is_error(&access) {
        return;
    }
    if !launch_for_flow(app, runtime, report) {
        return;
    }
    trace.step("open_application launch");
    let Some((w, h)) = poll_first_composite(runtime, &mut 10u64) else {
        push_row(report, app, "screenshot", "FAIL", "no non-trivial composite within 30 s");
        return;
    };
    push_row(report, app, "screenshot", "PASS", format!("{w}x{h}"));
    trace.step("composite");
    let before = screenshot_now(runtime, 60);
    let drag = call_one(
        runtime,
        61,
        "left_click_drag",
        json!({"start_coordinate": [w / 3, h / 2], "coordinate": [w * 2 / 3, h / 2]}),
    );
    trace.step("left_click_drag (stroke)");
    let after = screenshot_now(runtime, 62);
    let effect = match (&before, &after) {
        (Ok(a), Ok(b)) => {
            let diff = differing_pixels(a, b);
            if diff == usize::MAX { Err("composite size changed".to_string()) } else { Ok(diff > 2000) }
        }
        (Err(error), _) | (_, Err(error)) => Err(error.clone()),
    };
    push_row(
        report,
        app,
        "left_click_drag (stroke)",
        classify(&drag, &effect),
        format!("{}; {}", describe_effect(&effect), text_of(&drag)),
    );
}

/// Launches the granted app through the production bridge: the `open_application` tool resolves
/// the grant, then the backend's `open_app` runs `open_app_on_hidden_desktop`, which records the
/// launched pid for the grant (the alias matching depends on that record). Returns false if it
/// did not start.
fn launch_for_flow(
    app: &CompatApp,
    runtime: &CompatRuntime,
    report: &mut Vec<String>,
) -> bool {
    let response = call_one(runtime, 3, "open_application", json!({"app": app.exe}));
    let text = text_of(&response);
    if !is_error(&response) {
        push_row(report, app, "launch", "PASS", format!("open_application {} via bridge; {text}", app.exe));
        return true;
    }
    // A grant mismatch is a real defect in the grant path, not an app that is unavailable.
    let status = if text.contains("not granted") { "FAIL" } else { "SKIPPED" };
    push_row(report, app, "launch", status, format!("open_application {} did not start: {text}", app.exe));
    false
}

/// Polls screenshots until a non-trivial composite appears, returning its size.
fn poll_first_composite(runtime: &CompatRuntime, id: &mut u64) -> Option<(u32, u32)> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        *id += 1;
        if let Ok(image) = screenshot_now(runtime, *id) {
            if non_gray_pixels(&image) > 2000 {
                let (w, h) = image.dimensions();
                return Some((w, h));
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    None
}

/// Runs the compat matrix for one app and returns its report rows.
fn compat_run(app: &CompatApp) -> Vec<String> {
    let driver_exe = std::env::var(crate::CUA_DRIVER_EXE_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("D:/poem/cua-target/release/cua-driver.exe"));
    let protect_pid = std::env::var("POEM_TEST_PROTECT_PID")
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok());
    let cursor_before = probe::cursor_pos();
    let foreground_before = probe::foreground_window();
    let mut trace = StepTrace::new();
    // Host-process snapshot before anything is launched. Read-only; nothing here is killed.
    let host_before = snapshot_host_processes();

    let temp = std::env::temp_dir().join(format!("poem-compat-{}-{}", app.key, std::process::id()));
    let script = write_permission_script(&temp);
    let shell_command = serde_json::to_string(&vec![
        "powershell.exe".to_string(),
        "-NoProfile".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-File".to_string(),
        script.to_string_lossy().into_owned(),
    ])
    .expect("command json");
    // SAFETY: this test is single-threaded for env access; the env is restored at test end.
    unsafe { std::env::set_var(COMPUTER_USE_PERMISSION_COMMAND_ENV, &shell_command) };

    let profile_dir = PathBuf::from("D:/poem/cua-smoke/compat")
        .join(format!("profile-{}-{}", app.key, std::process::id()));
    std::fs::create_dir_all(&profile_dir).expect("profile dir");
    let profile = profile_dir.to_string_lossy().replace('\\', "/");

    let (provider, desktop) = crate::computer_use::hidden_desktop_cua_provider_with_desktop(driver_exe)
        .expect("hidden desktop provider must start");
    let session_guard = provider.cua_session_guard();
    let hidden_guard = provider.hidden_desktop_guard().expect("hidden desktop guard");
    let health = provider.health_check();
    assert!(health.ready, "health: {:?}", health.error);
    let runtime = ComputerUseSessionRuntime::new(
        provider,
        ComputerUseRuntimeCapabilities {
            teach_mode: false,
            desktop_provider: true,
            screenshot_filtering: true,
            os_permissions: health.os_permissions,
            ..Default::default()
        },
    );

    let mut report: Vec<String> = Vec::new();
    match app.key {
        "calculator" => calculator_actions(app, &runtime, &hidden_guard, &mut report, &mut trace),
        "paint" => paint_actions(app, &runtime, &mut report, &mut trace),
        _ => {
            compat_actions(app, &runtime, &desktop, &hidden_guard, &profile, &mut report);
            trace.step("browser flow");
        }
    }

    // Teardown: pids on the private desktop right before the guard drops.
    let mut spawned_before_drop = hidden_guard.window_pids();
    spawned_before_drop.sort_unstable();
    spawned_before_drop.dedup();
    if spawned_before_drop.is_empty() {
        push_row(&mut report, app, "teardown", "FAIL", "no hidden-desktop pids observed; leftover check would be vacuous");
    }
    drop(hidden_guard);
    drop(session_guard);
    drop(runtime);
    drop(desktop);
    trace.step("teardown");

    let deadline = Instant::now() + Duration::from_secs(10);
    let leftovers = loop {
        let alive: Vec<u32> = spawned_before_drop.iter().copied().filter(|pid| process_alive(*pid)).collect();
        if alive.is_empty() || Instant::now() >= deadline {
            break alive;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    // Scope of this row: only pids on the private desktop. Host processes outside it are checked
    // by the host-process rows below.
    push_row(
        &mut report,
        app,
        "teardown",
        if leftovers.is_empty() { "PASS" } else { "FAIL" },
        format!("private-desktop leftover_pids={leftovers:?} (checked {spawned_before_drop:?})"),
    );

    // Host processes (CalculatorApp.exe, ApplicationFrameHost.exe, ...) may live off the private
    // desktop, so they are diffed against the pre-launch snapshot. Nothing is killed here.
    match (host_before, snapshot_host_processes()) {
        (Ok(before), Ok(after)) => {
            let new = new_host_processes(&before, &after);
            if new.is_empty() {
                push_row(&mut report, app, "host processes", "PASS", format!("no new host processes after teardown (watched: {HOST_IMAGES:?})"));
            }
            for (name, pid) in &new {
                push_row(
                    &mut report,
                    app,
                    "host processes",
                    "WARN",
                    format!("NEW-HOST-PROCESS (not killed): {name} pid={pid} still running after teardown"),
                );
            }
        }
        (Err(error), _) | (_, Err(error)) => {
            push_row(&mut report, app, "host processes", "WARN", format!("snapshot unavailable, host check skipped: {error}"));
        }
    }

    let cursor_after = probe::cursor_pos();
    let foreground_after = probe::foreground_window();
    push_row(
        &mut report,
        app,
        "user cursor",
        if cursor_after == cursor_before { "PASS" } else { "FAIL" },
        format!("{cursor_before:?} -> {cursor_after:?}"),
    );
    push_row(
        &mut report,
        app,
        "user foreground",
        if foreground_after == foreground_before { "PASS" } else { "FAIL" },
        format!("{foreground_before:#x} -> {foreground_after:#x}"),
    );
    if let Some(protect) = protect_pid {
        let alive = process_alive(protect);
        push_row(&mut report, app, "protected pid", if alive { "PASS" } else { "FAIL" }, format!("pid {protect} alive={alive}"));
    }

    if std::env::var_os("POEM_E2E_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(&temp);
        let _ = std::fs::remove_dir_all(&profile_dir);
    }
    unsafe { std::env::remove_var(COMPUTER_USE_PERMISSION_COMMAND_ENV) };

    // Timeline rows: one per step, plus one per foreground change with the new owner.
    trace.step("end");
    for line in &trace.lines {
        report.push(format!("{} | trace | INFO | {line}", app.key));
    }
    for change in &trace.changes {
        report.push(format!("{} | focus-change | INFO | {change}", app.key));
    }

    eprintln!("==== compat {} report ====", app.key);
    for line in &report {
        eprintln!("{line}");
    }
    report
}

fn assert_compat_clean(report: &[String]) {
    let failed: Vec<&String> = report.iter().filter(|line| line.contains(" | FAIL | ")).collect();
    let focus: Vec<&String> = report.iter().filter(|line| line.contains(" | focus-change | ")).collect();
    assert!(
        failed.is_empty(),
        "compat steps failed: {failed:#?}\nfocus changes during run: {focus:#?}"
    );
}

#[test]
#[ignore = "live: starts Chrome on a hidden desktop with a fresh profile; run with --ignored"]
fn hidden_desktop_compat_chrome() {
    let report = compat_run(&CHROME);
    assert_compat_clean(&report);
}

#[test]
#[ignore = "live: starts Edge on a hidden desktop with a fresh profile; run with --ignored"]
fn hidden_desktop_compat_edge() {
    let report = compat_run(&EDGE);
    assert_compat_clean(&report);
}

#[test]
#[ignore = "live: starts Calculator (calc.exe) on a hidden desktop; run with --ignored"]
fn hidden_desktop_compat_calculator() {
    let report = compat_run(&CALCULATOR);
    assert_compat_clean(&report);
}

#[test]
#[ignore = "live: starts Paint (mspaint.exe) on a hidden desktop; run with --ignored"]
fn hidden_desktop_compat_paint() {
    let report = compat_run(&PAINT);
    assert_compat_clean(&report);
}



#[cfg(test)]
mod host_process_tests {
    use super::{new_host_processes, parse_tasklist_csv};

    #[test]
    fn tasklist_parser_keeps_only_watched_images() {
        let text = "\"CalculatorApp.exe\",\"1234\",\"Console\",\"1\",\"12,345 K\"\r\n\
                    \"notepad.exe\",\"99\",\"Console\",\"1\",\"1,000 K\"\r\n\
                    \"ApplicationFrameHost.exe\",\"4321\",\"Console\",\"1\",\"5,000 K\"\r\n\
                    garbage line\r\n";
        let parsed = parse_tasklist_csv(text);
        assert_eq!(
            parsed,
            vec![
                ("CalculatorApp.exe".to_string(), 1234),
                ("ApplicationFrameHost.exe".to_string(), 4321),
            ]
        );
    }

    #[test]
    fn tasklist_parser_matches_image_names_case_insensitively() {
        let parsed = parse_tasklist_csv("\"CALC.EXE\",\"7\",\"Console\",\"1\",\"1 K\"\n");
        assert_eq!(parsed, vec![("CALC.EXE".to_string(), 7)]);
    }

    #[test]
    fn new_host_processes_reports_only_entries_absent_before() {
        let before = vec![("ApplicationFrameHost.exe".to_string(), 100)];
        let after = vec![
            ("ApplicationFrameHost.exe".to_string(), 100),
            ("CalculatorApp.exe".to_string(), 200),
            ("ApplicationFrameHost.exe".to_string(), 300),
        ];
        assert_eq!(
            new_host_processes(&before, &after),
            vec![
                ("CalculatorApp.exe".to_string(), 200),
                ("ApplicationFrameHost.exe".to_string(), 300),
            ]
        );
    }

    #[test]
    fn new_host_processes_is_empty_when_nothing_new() {
        let same = vec![("mspaint.exe".to_string(), 5)];
        assert!(new_host_processes(&same, &same).is_empty());
        assert!(new_host_processes(&[], &[]).is_empty());
    }

    #[test]
    fn new_host_processes_treats_a_reused_name_with_new_pid_as_new() {
        let before = vec![("calc.exe".to_string(), 10)];
        let after = vec![("calc.exe".to_string(), 11)];
        assert_eq!(new_host_processes(&before, &after), vec![("calc.exe".to_string(), 11)]);
    }
}

/// Live: a Chrome on the hidden desktop is driven with the plugin's keyboard and mouse tools.
///
/// The page is a data: URL whose script copies the input value into `document.title`. The
/// window title, read back from the screenshot element list, proves the typed text reached
/// the page without any image interpretation.
#[test]
#[ignore = "live: starts Chrome on a hidden desktop and types into it; run with --ignored"]
fn hidden_desktop_chrome_keyboard_and_mouse_via_cdp() {
    let driver_exe = std::env::var(crate::CUA_DRIVER_EXE_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from("D:/poem/PoemComputerPlugin/computeruse/artifacts/cua-driver/cua-driver.exe")
        });
    let cursor_before = probe::cursor_pos();
    let foreground_before = probe::foreground_window();

    let temp = std::env::temp_dir().join(format!("poem-cdp-e2e-{}", std::process::id()));
    let script = write_permission_script(&temp);
    let shell_command = serde_json::to_string(&vec![
        "powershell.exe".to_string(),
        "-NoProfile".to_string(),
        "-File".to_string(),
        script.to_string_lossy().into_owned(),
    ])
    .expect("command json");
    // SAFETY: single-threaded env access in this test.
    unsafe { std::env::set_var(COMPUTER_USE_PERMISSION_COMMAND_ENV, &shell_command) };

    let (provider, desktop) =
        crate::computer_use::hidden_desktop_cua_provider_with_desktop(driver_exe)
            .expect("hidden desktop provider must start");
    let session_guard = provider.cua_session_guard();
    let hidden_guard = provider.hidden_desktop_guard().expect("hidden desktop guard");
    let health = provider.health_check();
    assert!(health.ready, "health: {:?}", health.error);
    let runtime = ComputerUseSessionRuntime::new(
        provider,
        ComputerUseRuntimeCapabilities {
            teach_mode: false,
            desktop_provider: true,
            screenshot_filtering: true,
            os_permissions: health.os_permissions,
            ..Default::default()
        },
    );

    // Local page: the script copies the input value into document.title, so the window title
    // proves what reached the page. Served over http because `url` accepts only http(s).
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        use std::io::Write;
        let body = "<title>start</title><input id=i style=\"width:90%;height:60px;font-size:40px\" autofocus><script>i.addEventListener('input',()=>document.title='v='+i.value)</script>";
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.write_all(format!("HTTP/1.1 200 OK
Content-Type: text/html; charset=utf-8
Content-Length: {}
Connection: close

{}", body.len(), body).as_bytes());
        }
    });
    let page = format!("http://127.0.0.1:{port}/");
    let access = call_one(&runtime, 2, "request_access", json!({"apps": ["chrome.exe"], "reason": "cdp e2e"}));
    assert!(!is_error(&access), "request_access: {}", text_of(&access));
    let open = call_one(&runtime, 3, "open_application", json!({"app": "chrome.exe", "url": page}));
    assert!(!is_error(&open), "open_application: {}", text_of(&open));

    let mut id = 10u64;
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut loaded = false;
    while Instant::now() < deadline {
        id += 1;
        if text_of(&call_one(&runtime, id, "screenshot", json!({}))).contains("start") {
            loaded = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let report = text_of(&call_one(&runtime, 800, "screenshot", json!({})));
    assert!(loaded, "the page did not load on the hidden desktop: {report}");

    let shot = call_one(&runtime, 901, "screenshot", json!({}));
    let (w, h) = match image_of(&shot) {
        Some((_, data)) => decode_jpeg(&data).dimensions(),
        None => panic!("no screenshot image: {}", text_of(&shot)),
    };
    let click = call_one(&runtime, 902, "left_click", json!({"coordinate": [w / 2, h * 16 / 100]}));
    assert!(!is_error(&click), "left_click: {}", text_of(&click));
    let typed = call_one(&runtime, 903, "type", json!({"text": "三角洲"}));
    assert!(!is_error(&typed), "type: {}", text_of(&typed));
    let key = call_one(&runtime, 904, "key", json!({"text": "a"}));
    assert!(!is_error(&key), "key: {}", text_of(&key));
    std::thread::sleep(Duration::from_millis(600));
    let after_type = text_of(&call_one(&runtime, 905, "screenshot", json!({})));
    assert!(after_type.contains("v=三角洲a"), "typed text did not reach the page: {after_type}");

    let select = call_one(&runtime, 906, "key", json!({"text": "ctrl+a"}));
    assert!(!is_error(&select), "ctrl+a: {}", text_of(&select));
    let erase = call_one(&runtime, 907, "key", json!({"text": "backspace"}));
    assert!(!is_error(&erase), "backspace: {}", text_of(&erase));
    std::thread::sleep(Duration::from_millis(600));
    let after_erase = text_of(&call_one(&runtime, 908, "screenshot", json!({})));
    assert!(after_erase.contains("v=") && !after_erase.contains("三角洲"), "ctrl+a, backspace did not clear the field: {after_erase}");

    drop(hidden_guard);
    drop(session_guard);
    drop(runtime);
    drop(desktop);
    assert_eq!(probe::cursor_pos(), cursor_before, "user cursor moved");
    assert_eq!(probe::foreground_window(), foreground_before, "user foreground window changed");
}

/// Live survey: which input kinds each classic Win32 app accepts on the hidden desktop.
/// Prints one row per (app, action). It asserts nothing about the apps themselves; it exists to
/// measure, so the delivery gaps are known facts rather than assumptions.
#[test]
#[ignore = "live survey: starts several classic apps on a hidden desktop; run with --ignored --nocapture"]
fn hidden_desktop_input_survey() {
    let driver_exe = std::env::var(crate::CUA_DRIVER_EXE_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from("D:/poem/PoemComputerPlugin/computeruse/artifacts/cua-driver/cua-driver.exe")
        });
    let temp = std::env::temp_dir().join(format!("poem-survey-{}", std::process::id()));
    let script = write_permission_script(&temp);
    let shell_command = serde_json::to_string(&vec![
        "powershell.exe".to_string(),
        "-NoProfile".to_string(),
        "-File".to_string(),
        script.to_string_lossy().into_owned(),
    ])
    .expect("command json");
    // SAFETY: single-threaded env access in this test.
    unsafe { std::env::set_var(COMPUTER_USE_PERMISSION_COMMAND_ENV, &shell_command) };

    let apps = std::env::var("POEM_SURVEY_APPS")
        .unwrap_or_else(|_| "mspaint.exe,charmap.exe,regedit.exe,mmc.exe,taskmgr.exe,winver.exe".to_string());
    for exe in apps.split(',').map(str::trim).filter(|exe| !exe.is_empty()) {
        let (provider, desktop) =
            crate::computer_use::hidden_desktop_cua_provider_with_desktop(driver_exe.clone())
                .expect("hidden desktop provider must start");
        let session_guard = provider.cua_session_guard();
        let hidden_guard = provider.hidden_desktop_guard().expect("hidden desktop guard");
        let health = provider.health_check();
        assert!(health.ready, "health: {:?}", health.error);
        let runtime = ComputerUseSessionRuntime::new(
            provider,
            ComputerUseRuntimeCapabilities {
                teach_mode: false,
                desktop_provider: true,
                screenshot_filtering: true,
                os_permissions: health.os_permissions,
                ..Default::default()
            },
        );
        let access = call_one(&runtime, 2, "request_access", json!({"apps": [exe], "reason": "survey"}));
        if is_error(&access) {
            println!("SURVEY {exe} | request_access | FAIL | {}", text_of(&access).replace('\n', " "));
            continue;
        }
        let open = call_one(&runtime, 3, "open_application", json!({"app": exe}));
        if is_error(&open) {
            println!("SURVEY {exe} | open_application | FAIL | {}", text_of(&open).replace('\n', " "));
            drop(hidden_guard);
            drop(session_guard);
            drop(runtime);
            drop(desktop);
            continue;
        }
        let mut id = 10u64;
        let Some((w, h)) = poll_first_composite(&runtime, &mut id) else {
            println!("SURVEY {exe} | window | FAIL | no composite");
            continue;
        };
        let actions: Vec<(&str, &str, Value)> = vec![
            ("left_click", "left_click", json!({"coordinate": [w / 2, h / 2]})),
            ("right_click", "right_click", json!({"coordinate": [w / 2, h / 2]})),
            ("double_click", "double_click", json!({"coordinate": [w / 2, h / 2]})),
            ("mouse_move", "mouse_move", json!({"coordinate": [w / 3, h / 3]})),
            ("drag", "left_click_drag", json!({"start_coordinate": [w / 3, h / 3], "coordinate": [w / 2, h / 2]})),
            ("scroll", "scroll", json!({"coordinate": [w / 2, h / 2], "scroll_direction": "down", "scroll_amount": 2})),
            ("type", "type", json!({"text": "abc"})),
            ("key_plain", "key", json!({"text": "Return"})),
            ("key_combo", "key", json!({"text": "ctrl+a"})),
        ];
        for (label, tool, args) in actions {
            id += 1;
            let response = call_one(&runtime, id, tool, args);
            let status = if is_error(&response) { "ERR" } else { "OK" };
            let detail: String = text_of(&response).replace('\n', " ").chars().take(160).collect();
            println!("SURVEY {exe} | {label} | {status} | {detail}");
        }
        drop(hidden_guard);
        drop(session_guard);
        drop(runtime);
        drop(desktop);
    }
}

/// Live: proves input has an observable effect in a classic Win32 app (Character Map). Its
/// "Characters to copy" box is an Edit control; the value is read back from the UIA tree.
#[test]
#[ignore = "live: starts charmap.exe on a hidden desktop; run with --ignored --nocapture"]
fn hidden_desktop_classic_app_effects_charmap() {
    let driver_exe = std::env::var(crate::CUA_DRIVER_EXE_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from("D:/poem/PoemComputerPlugin/computeruse/artifacts/cua-driver/cua-driver.exe")
        });
    let temp = std::env::temp_dir().join(format!("poem-charmap-{}", std::process::id()));
    let script = write_permission_script(&temp);
    let shell_command = serde_json::to_string(&vec![
        "powershell.exe".to_string(),
        "-NoProfile".to_string(),
        "-File".to_string(),
        script.to_string_lossy().into_owned(),
    ])
    .expect("command json");
    // SAFETY: single-threaded env access in this test.
    unsafe { std::env::set_var(COMPUTER_USE_PERMISSION_COMMAND_ENV, &shell_command) };
    let (provider, desktop) =
        crate::computer_use::hidden_desktop_cua_provider_with_desktop(driver_exe)
            .expect("hidden desktop provider must start");
    let session_guard = provider.cua_session_guard();
    let hidden_guard = provider.hidden_desktop_guard().expect("hidden desktop guard");
    let health = provider.health_check();
    let runtime = ComputerUseSessionRuntime::new(
        provider,
        ComputerUseRuntimeCapabilities {
            teach_mode: false,
            desktop_provider: true,
            screenshot_filtering: true,
            os_permissions: health.os_permissions,
            ..Default::default()
        },
    );
    let backend = hidden_guard.backend();
    let access = call_one(&runtime, 2, "request_access", json!({"apps": ["charmap.exe"], "reason": "effects"}));
    assert!(!is_error(&access), "{}", text_of(&access));
    let open = call_one(&runtime, 3, "open_application", json!({"app": "charmap.exe"}));
    assert!(!is_error(&open), "{}", text_of(&open));
    let mut id = 10u64;
    let (w, h) = poll_first_composite(&runtime, &mut id).expect("charmap composite");

    call_one(&runtime, 40, "left_click", json!({"coordinate": [w / 2, h / 2]}));
    let args = last_call_args(backend, "click").expect("a click reached the driver");
    let (pid, window_id) = (args["pid"].as_u64(), args["window_id"].as_u64());

    // The Edit control's value as the UIA tree reports it: the `tree_markdown` line for the Edit.
    let edit_value = || -> String {
        let raw = read_tree(backend, pid, window_id).unwrap_or_default();
        let structured: Value = raw
            .lines()
            .next()
            .and_then(|line| serde_json::from_str(line).ok())
            .unwrap_or(Value::Null);
        let tree = structured["tree_markdown"].as_str().unwrap_or("");
        tree.lines()
            .find(|line| line.contains("Edit"))
            .unwrap_or("(no Edit line)")
            .trim()
            .to_string()
    };
    let step = |label: &str, response: &Value| {
        println!(
            "EFFECT {label} -> {} | {}",
            text_of(response).replace('\n', " "),
            edit_value()
        );
    };
    println!("EFFECT before | {}", edit_value());

    // Control: write the Edit through UIA ValuePattern (element_index 0). If this shows a value
    // then the read-back works, and the later rows are real evidence about the key path.
    let snapshot = read_tree(backend, pid, window_id)
        .ok()
        .and_then(|raw| raw.lines().next().and_then(|line| serde_json::from_str::<Value>(line).ok()))
        .and_then(|value| value["snapshot_id"].as_str().map(str::to_string))
        .unwrap_or_default();
    let control = backend.raw_tool_call(
        "set_value",
        json!({"pid": pid, "window_id": window_id, "element_token": format!("{snapshot}:0"), "value": "CTRL"}),
    );
    println!("EFFECT control write -> {:?} | {}", control.map(|r| r.structured.to_string().chars().take(700).collect::<String>()), edit_value());

    step("type XYZ", &call_one(&runtime, 41, "type", json!({"text": "XYZ"})));
    step("key q", &call_one(&runtime, 42, "key", json!({"text": "q"})));
    step("ctrl+a", &call_one(&runtime, 43, "key", json!({"text": "ctrl+a"})));
    step("backspace", &call_one(&runtime, 44, "key", json!({"text": "backspace"})));

    drop(hidden_guard);
    drop(session_guard);
    drop(runtime);
    drop(desktop);
}

fn lock_last_scope(backend: &crate::computer_use_cua::CuaDriverBackend) -> Option<Value> {
    last_call_args(backend, "click")
}
