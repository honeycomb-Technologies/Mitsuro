//! Real Native OS WebView Window (`WebKitGTK 4.1` on Linux via dynamic `libloading`).
//!
//! Runs as a dedicated lightweight child mode of `mitsuro-desktop --webview-host` driven over
//! newline-delimited JSON IPC on `stdin`. Keeping GTK3 + WebKitGTK in a child process gives
//! native Wayland/Hyprland & X11 WebKit rendering, full WebGL/JS/CSS/DevTools inspector, and
//! complete fault isolation from Rune's wgpu event loop.

use std::io::Write;
use std::process::{Child, ChildStdin, Command, Stdio};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum WebViewIpcCommand {
    OpenUrl {
        title: String,
        url: String,
    },
    LoadHtml {
        title: String,
        html: String,
        base_url: Option<String>,
    },
    Reload,
    Back,
    Forward,
    DevTools,
    Close,
}

/// Parent-side manager for the live native WebView window child process.
pub struct NativeWebViewController {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
}

impl NativeWebViewController {
    pub fn new() -> Self {
        Self {
            child: None,
            stdin: None,
        }
    }

    pub fn send(&mut self, cmd: WebViewIpcCommand) -> anyhow::Result<()> {
        let alive = self
            .child
            .as_mut()
            .is_some_and(|c| c.try_wait().ok().flatten().is_none());
        if !alive {
            self.spawn_host()?;
        }
        if let Some(ref mut stdin) = self.stdin {
            let line = serde_json::to_string(&cmd)?;
            writeln!(stdin, "{line}")?;
            stdin.flush()?;
        }
        Ok(())
    }

    fn spawn_host(&mut self) -> anyhow::Result<()> {
        let exe = std::env::current_exe()?;
        let mut child = Command::new(exe)
            .arg("--webview-host")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdin = child.stdin.take();
        self.child = Some(child);
        self.stdin = stdin;
        Ok(())
    }
}

impl Drop for NativeWebViewController {
    fn drop(&mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = writeln!(stdin, r#"{{"cmd":"close"}}"#);
            let _ = stdin.flush();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(target_os = "linux")]
pub fn run_webview_host_process() {
    if let Err(err) = linux_gtk::run() {
        eprintln!("mitsuro-desktop --webview-host error: {err}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
pub fn run_webview_host_process() {
    eprintln!("Native WebKitGTK webview host is currently Linux-specific.");
}

#[cfg(target_os = "linux")]
mod linux_gtk {
    use super::WebViewIpcCommand;
    use anyhow::{Context, Result};
    use libloading::{Library, Symbol};
    use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
    use std::io::BufRead;
    use std::ptr;
    use std::sync::OnceLock;

    struct GtkWebKit {
        _gtk: Library,
        _webkit: Library,
        _glib: Library,
        _gobject: Library,
        gtk_init: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char),
        gtk_main: unsafe extern "C" fn(),
        gtk_main_quit: unsafe extern "C" fn(),
        gtk_window_new: unsafe extern "C" fn(c_int) -> *mut c_void,
        gtk_window_set_title: unsafe extern "C" fn(*mut c_void, *const c_char),
        gtk_window_set_default_size: unsafe extern "C" fn(*mut c_void, c_int, c_int),
        gtk_window_present: unsafe extern "C" fn(*mut c_void),
        gtk_box_new: unsafe extern "C" fn(c_int, c_int) -> *mut c_void,
        gtk_box_pack_start: unsafe extern "C" fn(*mut c_void, *mut c_void, c_int, c_int, c_uint),
        gtk_container_add: unsafe extern "C" fn(*mut c_void, *mut c_void),
        gtk_button_new_with_label: unsafe extern "C" fn(*const c_char) -> *mut c_void,
        gtk_entry_new: unsafe extern "C" fn() -> *mut c_void,
        gtk_entry_set_text: unsafe extern "C" fn(*mut c_void, *const c_char),
        gtk_entry_get_text: unsafe extern "C" fn(*mut c_void) -> *const c_char,
        gtk_widget_show_all: unsafe extern "C" fn(*mut c_void),
        gtk_settings_get_default: unsafe extern "C" fn() -> *mut c_void,
        g_object_set_bool: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *const c_void),
        g_signal_connect_data: unsafe extern "C" fn(
            *mut c_void,
            *const c_char,
            *const c_void,
            *mut c_void,
            *const c_void,
            c_int,
        ) -> u64,
        g_idle_add:
            unsafe extern "C" fn(extern "C" fn(*mut c_void) -> c_int, *mut c_void) -> c_uint,
        webkit_web_view_new: unsafe extern "C" fn() -> *mut c_void,
        webkit_web_view_load_uri: unsafe extern "C" fn(*mut c_void, *const c_char),
        webkit_web_view_load_html: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char),
        webkit_web_view_reload: unsafe extern "C" fn(*mut c_void),
        webkit_web_view_go_back: unsafe extern "C" fn(*mut c_void),
        webkit_web_view_go_forward: unsafe extern "C" fn(*mut c_void),
        webkit_web_view_get_settings: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        webkit_settings_set_enable_developer_extras: unsafe extern "C" fn(*mut c_void, c_int),
        webkit_web_view_get_inspector: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        webkit_web_inspector_show: unsafe extern "C" fn(*mut c_void),
        webkit_web_view_get_uri: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    }

    // Safety: all GTK pointers are touched strictly on the GTK main thread.
    unsafe impl Send for GtkWebKit {}
    unsafe impl Sync for GtkWebKit {}

    struct UiPointers {
        window: usize,
        webview: usize,
        url_entry: usize,
    }

    static API: OnceLock<GtkWebKit> = OnceLock::new();
    static UI: OnceLock<UiPointers> = OnceLock::new();

    unsafe fn load_sym<T: Copy>(lib: &Library, name: &[u8]) -> Result<T> {
        let sym: Symbol<'_, T> = unsafe { lib.get(name) }
            .with_context(|| format!("missing symbol {}", String::from_utf8_lossy(name)))?;
        Ok(*sym)
    }

    pub fn run() -> Result<()> {
        unsafe {
            let gtk = Library::new("libgtk-3.so.0").context("load libgtk-3.so.0")?;
            let webkit = Library::new("libwebkit2gtk-4.1.so.0")
                .or_else(|_| Library::new("libwebkit2gtk-4.0.so.37"))
                .context("load libwebkit2gtk-4.1.so.0")?;
            let glib = Library::new("libglib-2.0.so.0").context("load libglib-2.0.so.0")?;
            let gobject =
                Library::new("libgobject-2.0.so.0").context("load libgobject-2.0.so.0")?;

            let api = GtkWebKit {
                gtk_init: load_sym(&gtk, b"gtk_init\0")?,
                gtk_main: load_sym(&gtk, b"gtk_main\0")?,
                gtk_main_quit: load_sym(&gtk, b"gtk_main_quit\0")?,
                gtk_window_new: load_sym(&gtk, b"gtk_window_new\0")?,
                gtk_window_set_title: load_sym(&gtk, b"gtk_window_set_title\0")?,
                gtk_window_set_default_size: load_sym(&gtk, b"gtk_window_set_default_size\0")?,
                gtk_window_present: load_sym(&gtk, b"gtk_window_present\0")?,
                gtk_box_new: load_sym(&gtk, b"gtk_box_new\0")?,
                gtk_box_pack_start: load_sym(&gtk, b"gtk_box_pack_start\0")?,
                gtk_container_add: load_sym(&gtk, b"gtk_container_add\0")?,
                gtk_button_new_with_label: load_sym(&gtk, b"gtk_button_new_with_label\0")?,
                gtk_entry_new: load_sym(&gtk, b"gtk_entry_new\0")?,
                gtk_entry_set_text: load_sym(&gtk, b"gtk_entry_set_text\0")?,
                gtk_entry_get_text: load_sym(&gtk, b"gtk_entry_get_text\0")?,
                gtk_widget_show_all: load_sym(&gtk, b"gtk_widget_show_all\0")?,
                gtk_settings_get_default: load_sym(&gtk, b"gtk_settings_get_default\0")?,
                g_object_set_bool: load_sym(&gobject, b"g_object_set\0")?,
                g_signal_connect_data: load_sym(&gobject, b"g_signal_connect_data\0")?,
                g_idle_add: load_sym(&glib, b"g_idle_add\0")?,
                webkit_web_view_new: load_sym(&webkit, b"webkit_web_view_new\0")?,
                webkit_web_view_load_uri: load_sym(&webkit, b"webkit_web_view_load_uri\0")?,
                webkit_web_view_load_html: load_sym(&webkit, b"webkit_web_view_load_html\0")?,
                webkit_web_view_reload: load_sym(&webkit, b"webkit_web_view_reload\0")?,
                webkit_web_view_go_back: load_sym(&webkit, b"webkit_web_view_go_back\0")?,
                webkit_web_view_go_forward: load_sym(&webkit, b"webkit_web_view_go_forward\0")?,
                webkit_web_view_get_settings: load_sym(&webkit, b"webkit_web_view_get_settings\0")?,
                webkit_settings_set_enable_developer_extras: load_sym(
                    &webkit,
                    b"webkit_settings_set_enable_developer_extras\0",
                )?,
                webkit_web_view_get_inspector: load_sym(
                    &webkit,
                    b"webkit_web_view_get_inspector\0",
                )?,
                webkit_web_inspector_show: load_sym(&webkit, b"webkit_web_inspector_show\0")?,
                webkit_web_view_get_uri: load_sym(&webkit, b"webkit_web_view_get_uri\0")?,
                _gtk: gtk,
                _webkit: webkit,
                _glib: glib,
                _gobject: gobject,
            };

            let _ = API.set(api);
            let api = API.get().expect("api initialized");

            let mut argc: c_int = 0;
            let mut argv: *mut *mut c_char = ptr::null_mut();
            (api.gtk_init)(&mut argc, &mut argv);

            let settings = (api.gtk_settings_get_default)();
            if !settings.is_null() {
                let prop = CString::new("gtk-application-prefer-dark-theme").unwrap();
                (api.g_object_set_bool)(settings, prop.as_ptr(), 1, ptr::null());
            }

            let window = (api.gtk_window_new)(0); // GTK_WINDOW_TOPLEVEL
            let title = CString::new("Mitsuro WebView").unwrap();
            (api.gtk_window_set_title)(window, title.as_ptr());
            (api.gtk_window_set_default_size)(window, 1140, 780);

            // Vertical root container: slim browser toolbar + native WebKitGTK WebView
            let vbox = (api.gtk_box_new)(1, 0); // GTK_ORIENTATION_VERTICAL
            let bar = (api.gtk_box_new)(0, 6); // GTK_ORIENTATION_HORIZONTAL

            let back_lbl = CString::new("←").unwrap();
            let fwd_lbl = CString::new("→").unwrap();
            let rel_lbl = CString::new("↻").unwrap();
            let dev_lbl = CString::new("Inspect").unwrap();

            let btn_back = (api.gtk_button_new_with_label)(back_lbl.as_ptr());
            let btn_fwd = (api.gtk_button_new_with_label)(fwd_lbl.as_ptr());
            let btn_rel = (api.gtk_button_new_with_label)(rel_lbl.as_ptr());
            let url_entry = (api.gtk_entry_new)();
            let btn_dev = (api.gtk_button_new_with_label)(dev_lbl.as_ptr());

            (api.gtk_box_pack_start)(bar, btn_back, 0, 0, 2);
            (api.gtk_box_pack_start)(bar, btn_fwd, 0, 0, 2);
            (api.gtk_box_pack_start)(bar, btn_rel, 0, 0, 2);
            (api.gtk_box_pack_start)(bar, url_entry, 1, 1, 4);
            (api.gtk_box_pack_start)(bar, btn_dev, 0, 0, 2);

            let webview = (api.webkit_web_view_new)();
            let wk_settings = (api.webkit_web_view_get_settings)(webview);
            if !wk_settings.is_null() {
                (api.webkit_settings_set_enable_developer_extras)(wk_settings, 1);
            }

            (api.gtk_box_pack_start)(vbox, bar, 0, 0, 4);
            (api.gtk_box_pack_start)(vbox, webview, 1, 1, 0);
            (api.gtk_container_add)(window, vbox);

            let _ = UI.set(UiPointers {
                window: window as usize,
                webview: webview as usize,
                url_entry: url_entry as usize,
            });

            connect_signal(api, window, "destroy", on_destroy as *const c_void);
            connect_signal(api, btn_back, "clicked", on_back as *const c_void);
            connect_signal(api, btn_fwd, "clicked", on_forward as *const c_void);
            connect_signal(api, btn_rel, "clicked", on_reload as *const c_void);
            connect_signal(api, btn_dev, "clicked", on_devtools as *const c_void);
            connect_signal(api, url_entry, "activate", on_url_activate as *const c_void);
            connect_signal(
                api,
                webview,
                "load-changed",
                on_load_changed as *const c_void,
            );

            (api.gtk_widget_show_all)(window);

            // Spawn stdin JSON IPC reader thread -> dispatches safely to GTK main thread via g_idle_add.
            std::thread::spawn(|| {
                let stdin = std::io::stdin();
                for line in stdin.lock().lines().map_while(Result::ok) {
                    if let Ok(cmd) = serde_json::from_str::<WebViewIpcCommand>(&line) {
                        let boxed = Box::into_raw(Box::new(cmd)) as *mut c_void;
                        if let Some(api) = API.get() {
                            (api.g_idle_add)(apply_ipc_on_main, boxed);
                        }
                    }
                }
                // Parent closed stdin -> quit cleanly.
                let boxed = Box::into_raw(Box::new(WebViewIpcCommand::Close)) as *mut c_void;
                if let Some(api) = API.get() {
                    (api.g_idle_add)(apply_ipc_on_main, boxed);
                }
            });

            (api.gtk_main)();
            Ok(())
        }
    }

    unsafe fn connect_signal(
        api: &GtkWebKit,
        instance: *mut c_void,
        signal: &str,
        cb: *const c_void,
    ) {
        let sig = CString::new(signal).unwrap();
        unsafe {
            (api.g_signal_connect_data)(
                instance,
                sig.as_ptr(),
                cb,
                ptr::null_mut(),
                ptr::null(),
                0,
            );
        }
    }

    extern "C" fn on_destroy(_w: *mut c_void, _data: *mut c_void) {
        if let Some(api) = API.get() {
            unsafe { (api.gtk_main_quit)() };
        }
    }

    extern "C" fn on_back(_w: *mut c_void, _data: *mut c_void) {
        if let (Some(api), Some(ui)) = (API.get(), UI.get()) {
            unsafe { (api.webkit_web_view_go_back)(ui.webview as *mut c_void) };
        }
    }

    extern "C" fn on_forward(_w: *mut c_void, _data: *mut c_void) {
        if let (Some(api), Some(ui)) = (API.get(), UI.get()) {
            unsafe { (api.webkit_web_view_go_forward)(ui.webview as *mut c_void) };
        }
    }

    extern "C" fn on_reload(_w: *mut c_void, _data: *mut c_void) {
        if let (Some(api), Some(ui)) = (API.get(), UI.get()) {
            unsafe { (api.webkit_web_view_reload)(ui.webview as *mut c_void) };
        }
    }

    extern "C" fn on_devtools(_w: *mut c_void, _data: *mut c_void) {
        if let (Some(api), Some(ui)) = (API.get(), UI.get()) {
            unsafe {
                let insp = (api.webkit_web_view_get_inspector)(ui.webview as *mut c_void);
                if !insp.is_null() {
                    (api.webkit_web_inspector_show)(insp);
                }
            }
        }
    }

    extern "C" fn on_url_activate(_w: *mut c_void, _data: *mut c_void) {
        if let (Some(api), Some(ui)) = (API.get(), UI.get()) {
            unsafe {
                let raw = (api.gtk_entry_get_text)(ui.url_entry as *mut c_void);
                if !raw.is_null() {
                    let s = CStr::from_ptr(raw).to_string_lossy().trim().to_string();
                    let url = if s.starts_with("http://") || s.starts_with("https://") {
                        s
                    } else if s.starts_with(':') {
                        format!("http://127.0.0.1{s}")
                    } else if s.starts_with("localhost") || s.starts_with("127.0.0.1") {
                        format!("http://{s}")
                    } else {
                        format!("https://{s}")
                    };
                    if let Ok(c_url) = CString::new(url) {
                        (api.webkit_web_view_load_uri)(ui.webview as *mut c_void, c_url.as_ptr());
                    }
                }
            }
        }
    }

    extern "C" fn on_load_changed(_w: *mut c_void, _ev: c_int, _data: *mut c_void) {
        if let (Some(api), Some(ui)) = (API.get(), UI.get()) {
            unsafe {
                let raw = (api.webkit_web_view_get_uri)(ui.webview as *mut c_void);
                if !raw.is_null() {
                    (api.gtk_entry_set_text)(ui.url_entry as *mut c_void, raw);
                }
            }
        }
    }

    extern "C" fn apply_ipc_on_main(user_data: *mut c_void) -> c_int {
        let cmd = unsafe { Box::from_raw(user_data as *mut WebViewIpcCommand) };
        if let (Some(api), Some(ui)) = (API.get(), UI.get()) {
            let win = ui.window as *mut c_void;
            let wv = ui.webview as *mut c_void;
            let entry = ui.url_entry as *mut c_void;
            unsafe {
                match *cmd {
                    WebViewIpcCommand::OpenUrl { title, url } => {
                        if let Ok(ct) = CString::new(title) {
                            (api.gtk_window_set_title)(win, ct.as_ptr());
                        }
                        if let Ok(cu) = CString::new(url) {
                            (api.gtk_entry_set_text)(entry, cu.as_ptr());
                            (api.webkit_web_view_load_uri)(wv, cu.as_ptr());
                        }
                        (api.gtk_window_present)(win);
                    }
                    WebViewIpcCommand::LoadHtml {
                        title,
                        html,
                        base_url,
                    } => {
                        if let Ok(ct) = CString::new(title) {
                            (api.gtk_window_set_title)(win, ct.as_ptr());
                        }
                        let c_base = base_url.and_then(|b| CString::new(b).ok());
                        if let Some(ref cb) = c_base {
                            (api.gtk_entry_set_text)(entry, cb.as_ptr());
                        }
                        if let Ok(ch) = CString::new(html) {
                            let base_ptr = c_base.as_ref().map_or(ptr::null(), |b| b.as_ptr());
                            (api.webkit_web_view_load_html)(wv, ch.as_ptr(), base_ptr);
                        }
                        (api.gtk_window_present)(win);
                    }
                    WebViewIpcCommand::Reload => (api.webkit_web_view_reload)(wv),
                    WebViewIpcCommand::Back => (api.webkit_web_view_go_back)(wv),
                    WebViewIpcCommand::Forward => (api.webkit_web_view_go_forward)(wv),
                    WebViewIpcCommand::DevTools => {
                        let insp = (api.webkit_web_view_get_inspector)(wv);
                        if !insp.is_null() {
                            (api.webkit_web_inspector_show)(insp);
                        }
                    }
                    WebViewIpcCommand::Close => (api.gtk_main_quit)(),
                }
            }
        }
        0 // G_SOURCE_REMOVE
    }
}
