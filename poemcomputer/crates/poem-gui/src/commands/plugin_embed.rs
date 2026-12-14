//! Embeds a plugin-shipped native window (e.g. VS Code / SideX) inside the main window.
//!
//! The executable is declared by the plugin as `ui.embed.exe` (a package-relative path, resolved
//! with the same traversal/symlink checks as every other package asset). The page never supplies
//! a path or command line: it only chooses the rectangle and the folder to open, and the folder
//! must be an existing directory. Windows only; other platforms report the feature as unsupported.
use serde::Deserialize;

#[derive(Deserialize, Clone, Copy)]
pub struct EmbedRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// A top-level window belonging to the embedded process.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub hwnd: isize,
    pub class: String,
    pub visible: bool,
    pub unowned: bool,
    pub width: i32,
    pub height: i32,
}

/// Picks the application's real main window. A Tauri/Tao process also owns tiny helper windows
/// (e.g. the 13x13 "Tao Thread Event Target") that are visible, unowned and top-level, so
/// "first visible window" is not enough: prefer the `Tauri Window` class, otherwise the largest
/// plausible window.
///
/// Visibility is deliberately NOT required: an app launched for embedding keeps its window hidden
/// so it never flashes as a separate window before being reparented.
pub(crate) fn pick_main_window(candidates: &[Candidate]) -> Option<isize> {
    let usable = |c: &&Candidate| c.unowned && c.width >= 200 && c.height >= 100;
    candidates
        .iter()
        .filter(usable)
        .find(|c| c.class == "Tauri Window")
        .or_else(|| {
            candidates
                .iter()
                .filter(usable)
                .max_by_key(|c| i64::from(c.width) * i64::from(c.height))
        })
        .map(|c| c.hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn window(hwnd: isize, class: &str, w: i32, h: i32) -> Candidate {
        Candidate {
            hwnd,
            class: class.into(),
            visible: true,
            unowned: true,
            width: w,
            height: h,
        }
    }
    #[test]
    fn skips_tiny_helper_windows_regardless_of_enumeration_order() {
        let helper = window(1, "Tao Thread Event Target", 13, 13);
        let main = window(2, "Tauri Window", 1306, 815);
        assert_eq!(pick_main_window(&[helper.clone(), main.clone()]), Some(2));
        assert_eq!(pick_main_window(&[main, helper]), Some(2));
    }
    #[test]
    fn finds_a_hidden_main_window_and_ignores_owned_ones() {
        let mut hidden = window(1, "Tauri Window", 800, 600);
        hidden.visible = false;
        let mut owned = window(2, "Tauri Window", 800, 600);
        owned.unowned = false;
        assert_eq!(pick_main_window(&[hidden.clone(), owned.clone()]), Some(1));
        assert_eq!(pick_main_window(&[owned]), None);
    }
    #[test]
    fn falls_back_to_the_largest_window_for_other_apps() {
        let small = window(1, "Other", 300, 200);
        let big = window(2, "Other", 1200, 800);
        assert_eq!(pick_main_window(&[small, big]), Some(2));
    }
    #[test]
    fn no_candidates_means_not_ready_yet() {
        assert_eq!(pick_main_window(&[]), None);
        assert_eq!(
            pick_main_window(&[window(1, "Tao Thread Event Target", 13, 13)]),
            None
        );
    }
}

#[cfg(windows)]
mod imp {
    use super::Candidate;
    use super::EmbedRect;
    use crate::GuiState;
    use crate::commands::plugin_host::{ensure_enabled, plugin};
    use std::{
        collections::HashMap,
        path::PathBuf,
        process::Child,
        sync::Mutex,
        time::{Duration, Instant},
    };
    use tauri::{Manager, State};
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, TRUE};
    use windows::Win32::UI::WindowsAndMessaging::*;

    struct Embedded {
        child: Child,
        hwnd: isize,
        folder: Option<PathBuf>,
        request_file: PathBuf,
    }
    static EMBEDS: Mutex<Option<HashMap<String, Embedded>>> = Mutex::new(None);

    struct Search {
        pid: u32,
        candidates: Vec<Candidate>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` is the `&mut Search` passed by `find_window`, alive for the whole enumeration.
        unsafe {
            let search = &mut *(lparam.0 as *mut Search);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != search.pid {
                return TRUE;
            }
            let mut class = [0u16; 128];
            let len = GetClassNameW(hwnd, &mut class).max(0) as usize;
            let mut rect = windows::Win32::Foundation::RECT::default();
            let _ = GetWindowRect(hwnd, &mut rect);
            search.candidates.push(Candidate {
                hwnd: hwnd.0 as isize,
                class: String::from_utf16_lossy(&class[..len]),
                visible: IsWindowVisible(hwnd).as_bool(),
                unowned: GetWindow(hwnd, GW_OWNER)
                    .map(|h| h.0.is_null())
                    .unwrap_or(true),
                width: rect.right - rect.left,
                height: rect.bottom - rect.top,
            });
        }
        TRUE
    }
    fn find_window(pid: u32) -> Option<isize> {
        let mut search = Search {
            pid,
            candidates: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(Some(visit), LPARAM(&mut search as *mut _ as isize));
        }
        super::pick_main_window(&search.candidates)
    }
    fn place(child: isize, rect: EmbedRect, show: bool) {
        let flag = if show { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
        unsafe {
            let _ = SetWindowPos(
                HWND(child as *mut _),
                HWND_TOP,
                rect.x,
                rect.y,
                rect.width.max(1),
                rect.height.max(1),
                flag | SWP_NOACTIVATE,
            );
        }
    }
    /// Turns the app's top-level window into a fixed child of the host window: hidden first (so it
    /// never flashes as its own window), stripped of every style that lets a user move, resize,
    /// minimize or maximize it, then reparented.
    fn attach(hwnd: isize, host: isize) -> Result<(), String> {
        unsafe {
            let h = HWND(hwnd as *mut _);
            let _ = ShowWindow(h, SW_HIDE);
            let chrome = WS_POPUP.0
                | WS_CAPTION.0
                | WS_THICKFRAME.0
                | WS_SYSMENU.0
                | WS_MINIMIZEBOX.0
                | WS_MAXIMIZEBOX.0
                | WS_BORDER.0
                | WS_DLGFRAME.0;
            let style = GetWindowLongPtrW(h, GWL_STYLE) as u32;
            let style = (style & !chrome) | WS_CHILD.0 | WS_CLIPSIBLINGS.0 | WS_CLIPCHILDREN.0;
            SetWindowLongPtrW(h, GWL_STYLE, style as isize);
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32
                & !(WS_EX_APPWINDOW.0
                    | WS_EX_TOOLWINDOW.0
                    | WS_EX_WINDOWEDGE.0
                    | WS_EX_CLIENTEDGE.0
                    | WS_EX_DLGMODALFRAME.0);
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex as isize);
            SetParent(h, HWND(host as *mut _)).map_err(|e| e.to_string())?;
            // Apply the style change (frame removal) before the host sizes it.
            let _ = SetWindowPos(
                h,
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        Ok(())
    }
    fn kill(entry: &mut Embedded) {
        let _ = std::fs::remove_file(&entry.request_file);
        let _ = entry.child.kill();
        let _ = entry.child.wait();
    }

    #[tauri::command(async)]
    pub fn plugin_embed_open(
        plugin_id: String,
        folder: Option<String>,
        rect: EmbedRect,
        state: State<'_, GuiState>,
    ) -> Result<(), String> {
        let (plugin, context) = plugin(&state, &plugin_id)?;
        ensure_enabled(&plugin, &context)?;
        let exe_rel = plugin
            .manifest
            .ui
            .as_ref()
            .and_then(|ui| ui.get("embed")?.get("exe")?.as_str().map(str::to_owned))
            .ok_or("Plugin does not declare ui.embed.exe")?;
        let exe = poem_plugins::package::resolve_package_asset(&plugin.root_dir, &exe_rel)
            .map_err(|e| e.to_string())?;
        if !exe.is_file() {
            return Err("Embedded executable is missing from the plugin package".into());
        }
        let folder = folder.map(PathBuf::from).filter(|f| f.is_dir());
        let main = state
            .app_handle
            .get_webview_window("main")
            .ok_or("Main window is not available")?
            .hwnd()
            .map_err(|e| e.to_string())?
            .0 as isize;

        // Reuse a live instance for the same folder; otherwise stop the stale one first.
        {
            let mut guard = EMBEDS
                .lock()
                .map_err(|_| "embed lock poisoned".to_string())?;
            let map = guard.get_or_insert_with(HashMap::new);
            if let Some(existing) = map.get_mut(&plugin_id) {
                let alive = existing
                    .child
                    .try_wait()
                    .map_err(|e| e.to_string())?
                    .is_none();
                if alive {
                    if existing.folder != folder {
                        // Same editor, new folder: hand it the request instead of restarting.
                        if let Some(target) = &folder {
                            if std::fs::write(
                                &existing.request_file,
                                target.to_string_lossy().as_bytes(),
                            )
                            .is_ok()
                            {
                                existing.folder = folder.clone();
                            }
                        }
                    }
                    if existing.folder == folder {
                        place(existing.hwnd, rect, true);
                        return Ok(());
                    }
                }
                if let Some(mut old) = map.remove(&plugin_id) {
                    kill(&mut old);
                }
            }
        }

        // Spawn and wait WITHOUT holding the lock (first start can take many seconds), so
        // resize/hide calls from the UI are never blocked behind it.
        let request_file = std::env::temp_dir().join(format!(
            "poem-embed-{}-{}.folder",
            plugin_id,
            std::process::id()
        ));
        let _ = std::fs::remove_file(&request_file);
        let mut command = std::process::Command::new(&exe);
        command.env("SIDEX_FOLDER_REQUEST", &request_file);
        command
            .current_dir(exe.parent().unwrap_or(&plugin.root_dir))
            .arg("--embedded");
        if let Some(folder) = &folder {
            command
                .arg("--folder")
                .arg(folder)
                .env("SIDEX_OPEN_FOLDER", folder);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("Failed to start the embedded app: {e}"))?;
        let pid = child.id();
        let deadline = Instant::now() + Duration::from_secs(30);
        let hwnd = loop {
            if let Some(hwnd) = find_window(pid) {
                break hwnd;
            }
            if child.try_wait().map_err(|e| e.to_string())?.is_some() || Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err("The embedded app did not create a window".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        if let Err(error) = attach(hwnd, main) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        place(hwnd, rect, true);
        // WebView2 does not re-layout its inner child after the window is reparented, so the
        // page renders offset until the next size change. Force one: grow by a pixel, then restore.
        place(
            hwnd,
            EmbedRect {
                width: rect.width + 1,
                height: rect.height + 1,
                ..rect
            },
            true,
        );
        std::thread::sleep(Duration::from_millis(120));
        place(hwnd, rect, true);
        // A concurrent open for the same plugin may have finished first: keep only the newest.
        let mut guard = EMBEDS
            .lock()
            .map_err(|_| "embed lock poisoned".to_string())?;
        if let Some(mut previous) = guard.get_or_insert_with(HashMap::new).insert(
            plugin_id,
            Embedded {
                child,
                hwnd,
                folder,
                request_file,
            },
        ) {
            kill(&mut previous);
        }
        Ok(())
    }

    #[tauri::command]
    pub fn plugin_embed_resize(
        plugin_id: String,
        rect: EmbedRect,
        visible: bool,
    ) -> Result<(), String> {
        let guard = EMBEDS
            .lock()
            .map_err(|_| "embed lock poisoned".to_string())?;
        if let Some(entry) = guard.as_ref().and_then(|m| m.get(&plugin_id)) {
            place(entry.hwnd, rect, visible);
        }
        Ok(())
    }

    /// Hides the window; the editor keeps running so reopening is instant.
    #[tauri::command]
    pub fn plugin_embed_hide(plugin_id: String) -> Result<(), String> {
        let guard = EMBEDS
            .lock()
            .map_err(|_| "embed lock poisoned".to_string())?;
        if let Some(entry) = guard.as_ref().and_then(|m| m.get(&plugin_id)) {
            unsafe {
                let _ = ShowWindow(HWND(entry.hwnd as *mut _), SW_HIDE);
            }
        }
        Ok(())
    }

    /// Stops every embedded process; called when the host exits so none are left running.
    pub fn kill_all() {
        if let Ok(mut guard) = EMBEDS.lock() {
            for (_, mut entry) in guard.take().into_iter().flatten() {
                kill(&mut entry);
            }
        }
    }

    /// Stops embedded processes whose plugin is no longer in `live` (disabled or uninstalled).
    pub fn retain_only(live: &[String]) {
        if let Ok(mut guard) = EMBEDS.lock() {
            if let Some(map) = guard.as_mut() {
                let stale: Vec<String> = map
                    .keys()
                    .filter(|id| !live.contains(id))
                    .cloned()
                    .collect();
                for id in stale {
                    if let Some(mut entry) = map.remove(&id) {
                        kill(&mut entry);
                    }
                }
            }
        }
    }

    /// Stops the embedded process.
    #[tauri::command]
    pub fn plugin_embed_close(plugin_id: String) -> Result<(), String> {
        let mut guard = EMBEDS
            .lock()
            .map_err(|_| "embed lock poisoned".to_string())?;
        if let Some(mut entry) = guard.as_mut().and_then(|m| m.remove(&plugin_id)) {
            kill(&mut entry);
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::EmbedRect;
    pub fn kill_all() {}
    pub fn retain_only(_live: &[String]) {}
    #[tauri::command]
    pub fn plugin_embed_open(
        _plugin_id: String,
        _folder: Option<String>,
        _rect: EmbedRect,
    ) -> Result<(), String> {
        Err("Embedding a native window is only supported on Windows".into())
    }
    #[tauri::command]
    pub fn plugin_embed_resize(
        _plugin_id: String,
        _rect: EmbedRect,
        _visible: bool,
    ) -> Result<(), String> {
        Ok(())
    }
    #[tauri::command]
    pub fn plugin_embed_hide(_plugin_id: String) -> Result<(), String> {
        Ok(())
    }
    #[tauri::command]
    pub fn plugin_embed_close(_plugin_id: String) -> Result<(), String> {
        Ok(())
    }
}
pub use imp::*;
