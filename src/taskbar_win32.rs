//! Windows 任务栏缩略图工具栏（ITaskbarList3::ThumbBarAddButtons）：
//! 鼠标悬停任务栏图标时显示「上一曲 / 播放暂停 / 下一曲」三个按钮，
//! 不必切回主窗口即可控制播放。
//!
//! 要点：
//! - global-hotkey 的 WM_HOTKEY 一样，ThumbBar 的点击以 WM_COMMAND 投递到主窗口线程，
//!   因此这里对主窗口做 WndProc 子类化，拦截这三个按钮 ID 后转成动作队列交给主线程 update() 消费。
//! - 图标用 GDI 像素自绘（不依赖外部资源或字体），播放/暂停按钮随播放状态切换。
//! - 任务栏重启（WM_TASKBARCREATED / TaskbarButtonCreated）时重新注册按钮。

#![cfg(windows)]

use eframe::egui;
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::UI::Shell::{
    TaskbarList, THUMBBUTTON, THBF_ENABLED, THB_FLAGS, THB_ICON, THB_TOOLTIP,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateIconIndirect, EnumWindows, GetWindowRect,
    GetWindowThreadProcessId, ICONINFO, IsWindowVisible, LoadIconW, RegisterWindowMessageW,
    SendMessageW, SetWindowLongPtrW, GWLP_WNDPROC, HICON, WM_COMMAND, WM_SETICON, WNDPROC,
    ICON_BIG, ICON_SMALL,
};

const IID_ITASKBARLIST3: GUID = GUID::from_u128(0xea1afb91_9e28_4b86_90e9_9e9f8a5eefaf);
const WM_TASKBARCREATED: u32 = 0x031F;
const ID_PREV: u32 = 1001;
const ID_PLAY: u32 = 1002;
const ID_NEXT: u32 = 1003;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Prev,
    TogglePlay,
    Next,
}

/// ITaskbarList3 vtable（windows-sys 只提供 GUID 和 THUMBBUTTON，不含 COM 接口方法）。
/// 前 9 个槽是 IUnknown + ITaskbarList + ITaskbarList2，第 15/16 个是 ThumbBar*。
#[repr(C)]
struct ITaskbarList3Vtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> i32,
    release: unsafe extern "system" fn(*mut c_void) -> i32,
    hr_init: unsafe extern "system" fn(*mut c_void) -> i32,
    add_tab: unsafe extern "system" fn(*mut c_void, HWND) -> i32,
    delete_tab: unsafe extern "system" fn(*mut c_void, HWND) -> i32,
    activate_tab: unsafe extern "system" fn(*mut c_void, HWND) -> i32,
    set_active_alt: unsafe extern "system" fn(*mut c_void, HWND) -> i32,
    mark_fullscreen_window: unsafe extern "system" fn(*mut c_void, HWND, BOOL) -> i32,
    set_progress_value: unsafe extern "system" fn(*mut c_void, HWND, u64, u64) -> i32,
    set_progress_state: unsafe extern "system" fn(*mut c_void, HWND, u32) -> i32,
    register_tab: unsafe extern "system" fn(*mut c_void, HWND, HWND) -> i32,
    unregister_tab: unsafe extern "system" fn(*mut c_void, HWND) -> i32,
    set_tab_order: unsafe extern "system" fn(*mut c_void, HWND, HWND) -> i32,
    set_tab_active: unsafe extern "system" fn(*mut c_void, HWND, HWND) -> i32,
    thumb_bar_add_buttons:
        unsafe extern "system" fn(*mut c_void, HWND, u32, *const THUMBBUTTON) -> i32,
    thumb_bar_update_buttons:
        unsafe extern "system" fn(*mut c_void, HWND, u32, *const THUMBBUTTON) -> i32,
}

fn failed(hr: i32) -> bool {
    hr < 0
}

struct Taskbar {
    vtbl: *mut *const ITaskbarList3Vtbl,
    com_initialized: bool,
}

// COM 对象固定在本进程主线程（UI 线程）使用，仅随 State 放入 Mutex 跨线程共享引用
unsafe impl Send for Taskbar {}

impl Taskbar {
    fn new() -> Option<Self> {
        unsafe {
            let hr = CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED as u32);
            // S_FALSE(1) = 已初始化过；RPC_E_CHANGED_MODE = 已以 MTA 初始化，均可继续
            let com_initialized = hr == 0;
            if failed(hr) && hr != 0x8001_0106u32 as i32 {
                return None;
            }
            let mut ptr: *mut c_void = std::ptr::null_mut();
            let hr = CoCreateInstance(
                &TaskbarList,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ITASKBARLIST3,
                &mut ptr,
            );
            if failed(hr) || ptr.is_null() {
                if com_initialized {
                    CoUninitialize();
                }
                return None;
            }
            let vtbl = ptr as *mut *const ITaskbarList3Vtbl;
            let init_hr = ((*(*vtbl)).hr_init)(vtbl as *mut c_void);
            if failed(init_hr) {
                ((*(*vtbl)).release)(vtbl as *mut c_void);
                if com_initialized {
                    CoUninitialize();
                }
                return None;
            }
            Some(Self {
                vtbl,
                com_initialized,
            })
        }
    }

    unsafe fn add_buttons(&self, hwnd: HWND, buttons: &[THUMBBUTTON]) -> i32 {
        ((*(*self.vtbl)).thumb_bar_add_buttons)(
            self.vtbl as *mut c_void,
            hwnd,
            buttons.len() as u32,
            buttons.as_ptr(),
        )
    }

    unsafe fn update_buttons(&self, hwnd: HWND, buttons: &[THUMBBUTTON]) -> i32 {
        ((*(*self.vtbl)).thumb_bar_update_buttons)(
            self.vtbl as *mut c_void,
            hwnd,
            buttons.len() as u32,
            buttons.as_ptr(),
        )
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        unsafe {
            ((*(*self.vtbl)).release)(self.vtbl as *mut c_void);
            if self.com_initialized {
                CoUninitialize();
            }
        }
    }
}

#[derive(Clone, Copy)]
enum IconKind {
    Prev,
    Play,
    Pause,
    Next,
}

fn in_tri(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32) -> bool {
    let d1 = (px - bx) * (ay - by) - (ax - bx) * (py - by);
    let d2 = (px - cx) * (by - cy) - (bx - cx) * (py - cy);
    let d3 = (px - ax) * (cy - ay) - (cx - ax) * (py - ay);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

fn in_rect(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
    px >= x0 && px <= x1 && py >= y0 && py <= y1
}

fn inside(kind: IconKind, x: f32, y: f32) -> bool {
    match kind {
        IconKind::Play => in_tri(x, y, 10.0, 6.0, 10.0, 26.0, 27.0, 16.0),
        IconKind::Pause => in_rect(x, y, 10.0, 6.0, 15.0, 26.0) || in_rect(x, y, 19.0, 6.0, 24.0, 26.0),
        IconKind::Next => {
            in_tri(x, y, 3.0, 7.0, 3.0, 25.0, 15.0, 16.0)
                || in_tri(x, y, 14.0, 7.0, 14.0, 25.0, 26.0, 16.0)
                || in_rect(x, y, 27.0, 7.0, 30.0, 25.0)
        }
        IconKind::Prev => {
            in_tri(x, y, 29.0, 7.0, 29.0, 25.0, 17.0, 16.0)
                || in_tri(x, y, 18.0, 7.0, 18.0, 25.0, 6.0, 16.0)
                || in_rect(x, y, 2.0, 7.0, 5.0, 25.0)
        }
    }
}

/// 32x32 抗锯齿 HICON（2x2 超采样，浅灰白 #E8EDF0，与深色界面一致）
fn make_icon(kind: IconKind) -> HICON {
    const S: i32 = 32;
    let mut px = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let mut cov = 0.0f32;
            for dy in [0.25f32, 0.75] {
                for dx in [0.25f32, 0.75] {
                    if inside(kind, x as f32 + dx, y as f32 + dy) {
                        cov += 0.25;
                    }
                }
            }
            let a = (cov * 255.0).round() as u8;
            let i = ((y * S + x) * 4) as usize;
            // BGRA
            px[i] = (232u32 * a as u32 / 255) as u8;
            px[i + 1] = (237u32 * a as u32 / 255) as u8;
            px[i + 2] = (240u32 * a as u32 / 255) as u8;
            px[i + 3] = a;
        }
    }
    unsafe {
        let mem_dc = CreateCompatibleDC(std::ptr::null_mut());
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: S,
                biHeight: -S,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [std::mem::zeroed()],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(
            mem_dc,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if dib.is_null() || bits.is_null() {
            DeleteDC(mem_dc);
            return std::ptr::null_mut();
        }
        let old = SelectObject(mem_dc, dib);
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
        SelectObject(mem_dc, old);
        DeleteDC(mem_dc);

        // 1bpp mask 全 0：所有像素由 color DIB 的 alpha 决定
        let mask_bytes = ((S / 8) * S) as usize;
        let mask_bits = vec![0u8; mask_bytes];
        let hbm_mask = CreateBitmap(S, S, 1, 1, mask_bits.as_ptr() as *const c_void);
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: dib,
        };
        let hicon = CreateIconIndirect(&info);
        if hicon.is_null() {
            DeleteObject(hbm_mask as _);
            DeleteObject(dib as _);
        }
        hicon
    }
}

fn make_button(id: u32, icon: HICON, tip: &str) -> THUMBBUTTON {
    let mut b: THUMBBUTTON = unsafe { std::mem::zeroed() };
    b.dwMask = THB_ICON | THB_TOOLTIP | THB_FLAGS;
    b.iId = id;
    b.hIcon = icon;
    for (i, c) in tip.encode_utf16().take(259).enumerate() {
        b.szTip[i] = c;
    }
    b.dwFlags = THBF_ENABLED;
    b
}

static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

struct State {
    hwnd: HWND,
    ctx: egui::Context,
    queue: Arc<Mutex<Vec<Action>>>,
    taskbar: Taskbar,
    icons: [HICON; 4], // prev, play, pause, next
    playing: bool,
    last_register: Instant,
}

// 所有字段仅在 UI 线程/WM_COMMAND 回调中访问，HICON 句柄随进程退出释放
unsafe impl Send for State {}

impl State {
    fn icon(&self, kind: IconKind) -> HICON {
        match kind {
            IconKind::Prev => self.icons[0],
            IconKind::Play => self.icons[1],
            IconKind::Pause => self.icons[2],
            IconKind::Next => self.icons[3],
        }
    }

    fn buttons(&self) -> [THUMBBUTTON; 3] {
        let play_icon = if self.playing {
            self.icon(IconKind::Pause)
        } else {
            self.icon(IconKind::Play)
        };
        [
            make_button(ID_PREV, self.icon(IconKind::Prev), "上一曲"),
            make_button(ID_PLAY, play_icon, if self.playing { "暂停" } else { "播放" }),
            make_button(ID_NEXT, self.icon(IconKind::Next), "下一曲"),
        ]
    }

    fn register(&mut self) {
        // 启动时 WM_TASKBARCREATED 与 TaskbarButtonCreated 会先后到达，500ms 内只注册一次
        if self.last_register.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.last_register = Instant::now();
        let buttons = self.buttons();
        let hr = unsafe { self.taskbar.add_buttons(self.hwnd, &buttons) };
        if std::env::var_os("HWPLAYER_DEBUG").is_some() {
            eprintln!("[taskbar] ThumbBarAddButtons hr=0x{:08x}", hr as u32);
        }
    }

    fn update_play_state(&self) {
        let buttons = self.buttons();
        let hr = unsafe { self.taskbar.update_buttons(self.hwnd, &buttons) };
        if std::env::var_os("HWPLAYER_DEBUG").is_some() {
            eprintln!("[taskbar] ThumbBarUpdateButtons hr=0x{:08x}", hr as u32);
        }
    }
}

static STATE: OnceLock<Mutex<Option<State>>> = OnceLock::new();

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    if msg == WM_COMMAND {
        let id = (wp & 0xFFFF) as u32;
        let act = match id {
            ID_PREV => Some(Action::Prev),
            ID_PLAY => Some(Action::TogglePlay),
            ID_NEXT => Some(Action::Next),
            _ => None,
        };
        if let Some(a) = act {
            if let Some(st) = STATE.get().and_then(|m| m.lock().ok()) {
                if let Some(s) = st.as_ref() {
                    if let Ok(mut q) = s.queue.lock() {
                        if q.len() < 64 {
                            q.push(a);
                        }
                    }
                    s.ctx.request_repaint();
                }
            }
            if std::env::var_os("HWPLAYER_DEBUG").is_some() {
                eprintln!("[taskbar] button clicked: {a:?}");
            }
            return 0;
        }
    }
    if msg == WM_TASKBARCREATED || msg == TASKBAR_CREATED_MSG.load(Ordering::SeqCst) {
        if let Some(mut st) = STATE.get().and_then(|m| m.lock().ok()) {
            if let Some(s) = st.as_mut() {
                s.register();
            }
        }
    }
    let orig = ORIG_WNDPROC.load(Ordering::SeqCst);
    let orig_proc: WNDPROC = std::mem::transmute(orig);
    CallWindowProcW(orig_proc, hwnd, msg, wp, lp)
}

fn find_main_window() -> Option<HWND> {
    struct Find {
        pid: u32,
        best: HWND,
        best_area: i64,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> i32 {
        let st = &mut *(lp as *mut Find);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == st.pid && IsWindowVisible(hwnd) != 0 {
            let mut r = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &mut r) != 0 {
                let area = (r.right - r.left).max(0) as i64 * (r.bottom - r.top).max(0) as i64;
                if area > st.best_area {
                    st.best = hwnd;
                    st.best_area = area;
                }
            }
        }
        1
    }
    let mut st = Find {
        pid: std::process::id(),
        best: std::ptr::null_mut(),
        best_area: 0,
    };
    unsafe {
        EnumWindows(Some(cb), &mut st as *mut Find as LPARAM);
        if !st.best.is_null() && st.best_area >= 20_000 {
            return Some(st.best);
        }
    }
    None
}

pub struct TaskbarButtons {
    queue: Arc<Mutex<Vec<Action>>>,
    playing: bool,
    ready: bool,
}

impl TaskbarButtons {
    pub fn new() -> Self {
        Self {
            queue: Arc::new(Mutex::new(Vec::new())),
            playing: false,
            ready: false,
        }
    }

    /// 首帧调用：原生窗口已创建，子类化并注册三按钮。
    pub fn install(&mut self, ctx: &egui::Context) {
        if self.ready {
            return;
        }
        let Some(hwnd) = find_main_window() else {
            return;
        };
        // 显式把 EXE 内嵌的 1 号图标设为窗口图标，避免系统缓存/默认图标导致
        // 标题栏和任务栏仍显示旧图标（图标资源由 build.rs 编进 exe）
        unsafe {
            let hmod = GetModuleHandleW(std::ptr::null());
            let icon = LoadIconW(hmod, 1 as *const u16);
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, icon as LPARAM);
                SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, icon as LPARAM);
            }
        }
        let Some(taskbar) = Taskbar::new() else {
            return;
        };
        let icons = [
            make_icon(IconKind::Prev),
            make_icon(IconKind::Play),
            make_icon(IconKind::Pause),
            make_icon(IconKind::Next),
        ];
        if icons.iter().any(|h| h.is_null()) {
            return;
        }
        TASKBAR_CREATED_MSG.store(
            unsafe { RegisterWindowMessageW("TaskbarButtonCreated\0".encode_utf16().collect::<Vec<u16>>().as_ptr()) },
            Ordering::SeqCst,
        );
        if ORIG_WNDPROC.load(Ordering::SeqCst) == 0 {
            let orig = unsafe {
                SetWindowLongPtrW(hwnd, GWLP_WNDPROC, subclass_proc as *const () as isize)
            };
            ORIG_WNDPROC.store(orig, Ordering::SeqCst);
        }
        let mut state = State {
            hwnd,
            ctx: ctx.clone(),
            queue: self.queue.clone(),
            taskbar,
            icons,
            playing: self.playing,
            last_register: Instant::now() - Duration::from_secs(1),
        };
        state.register();
        if let Ok(mut guard) = STATE.get_or_init(|| Mutex::new(None)).lock() {
            *guard = Some(state);
        }
        self.ready = true;
    }

    pub fn set_playing(&mut self, playing: bool) {
        if self.playing == playing {
            return;
        }
        self.playing = playing;
        if let Some(st) = STATE.get().and_then(|m| m.lock().ok()) {
            if let Some(s) = st.as_ref() {
                s.update_play_state();
            }
        }
    }

    pub fn drain(&self) -> Vec<Action> {
        match self.queue.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => Vec::new(),
        }
    }
}
