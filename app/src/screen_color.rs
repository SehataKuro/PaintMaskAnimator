//! 画面のどこからでも色を拾うスポイト（Qt 版の `ScreenColorPickerOverlay`）。
//!
//! - macOS：OS の色の採取（`NSColorSampler`。ルーペつき、画面収録の許可は要らない）。
//! - Windows：Qt 版と同じく、画面全体をほぼ透明な窓で覆ってクリックを受け、窓を隠してから
//!   その点の画素を読む。
//!
//! 拾った点がこのアプリの窓の中なら、その位置（窓の中身の座標）も返す。画面はそれを見て、
//! キャンバスの上ならキャンバスの元の色（表示の色の変換を通らない値）を使う。

use serde::Serialize;

/// 拾った色。
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ScreenPick {
    pub rgb: [u8; 3],
    /// 拾った点が主の窓の中（ほかの窓に隠れていない所）なら、窓の中身の座標（CSS の px）。
    pub at: Option<[f64; 2]>,
}

/// 画面の色を 1 つ拾う。やめたら None。拾えない OS ではエラー（画面はキャンバスだけで拾う）。
#[tauri::command]
pub async fn pick_screen_color(app: tauri::AppHandle) -> Result<Option<ScreenPick>, String> {
    imp::pick(app).await
}

#[cfg(any(target_os = "macos", test))]
fn byte(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{byte, ScreenPick};
    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSColor, NSColorSampler, NSColorSpace, NSEvent, NSWindow};
    use std::sync::{mpsc, Mutex};
    use tauri::Manager;

    pub async fn pick(app: tauri::AppHandle) -> Result<Option<ScreenPick>, String> {
        let (tx, rx) = mpsc::channel::<Option<ScreenPick>>();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let tx = Mutex::new(Some(tx));
            let block = RcBlock::new(move |color: *mut NSColor| {
                // 色の採取の窓口は主スレッドで呼ばれる。
                let picked = unsafe { color.as_ref() }.and_then(|c| convert(&handle, c));
                if let Some(tx) = tx.lock().unwrap().take() {
                    let _ = tx.send(picked);
                }
            });
            let sampler = NSColorSampler::new();
            unsafe { sampler.showSamplerWithSelectionHandler(&block) };
        })
        .map_err(|e| e.to_string())?;
        tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
            .await
            .map_err(|e| e.to_string())
    }

    fn convert(app: &tauri::AppHandle, color: &NSColor) -> Option<ScreenPick> {
        let srgb = color.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
        let rgb = [
            byte(srgb.redComponent()),
            byte(srgb.greenComponent()),
            byte(srgb.blueComponent()),
        ];
        Some(ScreenPick {
            rgb,
            at: inside_main(app),
        })
    }

    /// いまのマウスの位置が主の窓の中身の上（このアプリのほかの窓に隠れていない）なら、その座標。
    ///
    /// マウスの下には OS の色の採取のルーペの窓があるので、ほかのアプリの窓は飛ばして、
    /// このアプリの窓のうち一番上を見る（色の採取はこのアプリが前にあるときに始めるので、
    /// ほかのアプリの窓がこのアプリの窓に重なっていることはまず無い）。
    fn inside_main(app: &tauri::AppHandle) -> Option<[f64; 2]> {
        let mtm = MainThreadMarker::new()?;
        let main = app.get_webview_window("main")?;
        let ptr = main.ns_window().ok()?;
        let window: &NSWindow = unsafe { &*(ptr as *const NSWindow) };
        let ns_app = NSApplication::sharedApplication(mtm);
        let point = NSEvent::mouseLocation();
        let mut below = 0;
        let mut found = false;
        for _ in 0..64 {
            let top = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(point, below, mtm);
            if top <= 0 || top == below {
                return None;
            }
            if top == window.windowNumber() {
                found = true;
                break;
            }
            if ns_app.windowWithWindowNumber(top).is_some() {
                return None;
            }
            below = top;
        }
        if !found {
            return None;
        }
        let content = window.contentView()?;
        let size = content.frame().size;
        let p = window.mouseLocationOutsideOfEventStream();
        let (x, y) = crate::pen::flip_to_top_left(p.x, p.y, size.height);
        (0.0..size.width).contains(&x).then_some(())?;
        (0.0..size.height).contains(&y).then_some([x, y])
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::ScreenPick;
    use std::cell::Cell;
    use tauri::Manager;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::DwmFlush;
    use windows_sys::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub async fn pick(app: tauri::AppHandle) -> Result<Option<ScreenPick>, String> {
        let main = app.get_webview_window("main").map(|w| {
            let hwnd = w.hwnd().map(|h| h.0 as isize).unwrap_or(0);
            let origin = w.inner_position().ok();
            let size = w.inner_size().ok();
            let scale = w.scale_factor().unwrap_or(1.0);
            (hwnd, origin, size, scale)
        });
        tauri::async_runtime::spawn_blocking(move || {
            let (point, rgb) = overlay()?;
            let at = main.and_then(|(hwnd, origin, size, scale)| {
                let (origin, size) = (origin?, size?);
                let top = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) };
                if hwnd == 0 || top as isize != hwnd {
                    return None;
                }
                let x = (point.x - origin.x) as f64;
                let y = (point.y - origin.y) as f64;
                ((0.0..size.width as f64).contains(&x) && (0.0..size.height as f64).contains(&y))
                    .then(|| [x / scale, y / scale])
            });
            Some(ScreenPick { rgb, at })
        })
        .await
        .map_err(|e| e.to_string())
    }

    #[derive(Clone, Copy)]
    enum State {
        Waiting,
        Pressed,
        Done(POINT),
        Canceled,
    }

    thread_local! {
        static STATE: Cell<State> = const { Cell::new(State::Waiting) };
        static ACTIVE: Cell<bool> = const { Cell::new(false) };
    }

    const CLASS: *const u16 = windows_sys::w!("PmaScreenPick");

    /// 画面全体を覆う窓を出してクリックを待つ。拾った点と色。やめたら None。
    fn overlay() -> Option<(POINT, [u8; 3])> {
        STATE.with(|s| s.set(State::Waiting));
        ACTIVE.with(|a| a.set(false));
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let class = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_CROSS),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: CLASS,
            };
            // 2 度目からは登録済み（失敗してよい）。
            RegisterClassW(&class);
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                CLASS,
                std::ptr::null(),
                WS_POPUP,
                x,
                y,
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return None;
            }
            // 全く透明な窓はクリックが素通りする。ほぼ透明（Qt 版と同じ 1%）にする。
            SetLayeredWindowAttributes(hwnd, 0, 3, LWA_ALPHA);
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let State::Done(point) = STATE.with(|s| s.get()) else {
                return None;
            };
            sample(point).map(|rgb| (point, rgb))
        }
    }

    /// 画面のその点の画素（覆いの窓を消したあとに読む）。
    unsafe fn sample(point: POINT) -> Option<[u8; 3]> {
        DwmFlush();
        let dc = GetDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let c = GetPixel(dc, point.x, point.y);
        ReleaseDC(std::ptr::null_mut(), dc);
        (c != 0xffff_ffff).then(|| {
            [
                (c & 0xff) as u8,
                ((c >> 8) & 0xff) as u8,
                ((c >> 16) & 0xff) as u8,
            ]
        })
    }

    unsafe fn finish(hwnd: HWND, state: State) {
        STATE.with(|s| s.set(state));
        ReleaseCapture();
        DestroyWindow(hwnd);
    }

    unsafe extern "system" fn proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let state = STATE.with(|s| s.get());
        let open = matches!(state, State::Waiting | State::Pressed);
        match msg {
            WM_LBUTTONDOWN if open => {
                STATE.with(|s| s.set(State::Pressed));
                SetCapture(hwnd);
                0
            }
            WM_LBUTTONUP if matches!(state, State::Pressed) => {
                let mut p = POINT { x: 0, y: 0 };
                GetCursorPos(&mut p);
                finish(hwnd, State::Done(p));
                0
            }
            WM_RBUTTONUP if open => {
                finish(hwnd, State::Canceled);
                0
            }
            WM_KEYDOWN if open && wparam == VK_ESCAPE as usize => {
                finish(hwnd, State::Canceled);
                0
            }
            // ほかの窓へ移ったら（Alt+Tab など）やめる。
            WM_ACTIVATE => {
                let inactive = (wparam & 0xffff) as u32 == WA_INACTIVE;
                if !inactive {
                    ACTIVE.with(|a| a.set(true));
                } else if open && ACTIVE.with(|a| a.get()) {
                    finish(hwnd, State::Canceled);
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    use super::ScreenPick;

    pub async fn pick(_app: tauri::AppHandle) -> Result<Option<ScreenPick>, String> {
        Err("この OS では画面の色を拾えません".into())
    }
}

#[cfg(test)]
mod tests {
    use super::byte;

    #[test]
    fn components_round_to_bytes() {
        assert_eq!(byte(0.0), 0);
        assert_eq!(byte(1.0), 255);
        assert_eq!(byte(0.5), 128);
        assert_eq!(byte(-0.2), 0);
        assert_eq!(byte(1.3), 255);
    }
}
