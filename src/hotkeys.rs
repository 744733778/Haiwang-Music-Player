//! 全局热键：↑/↓ 音量，←/→ 切歌，Esc 退出。
//!
//! 做法照搬 `744733778/txt-reader`：
//! - Linux（X11）：`global-hotkey` 0.6 用 `XGrabKey` 注册，不需要 root、不用常驻守护进程；
//!   事件通过 `GlobalHotKeyEvent` 的全局 channel 送达，工作线程转成动作队列，
//!   由主线程在 `update()` 里消费（UI 状态只能在主线程改）。
//! - Windows：必须把 `GlobalHotKeyManager::new()` / `register()` 和 `GetMessageW` 消息泵
//!   放在**同一个专用线程**。`RegisterHotKey` 产生的 `WM_HOTKEY` 投递到注册线程的队列，
//!   由 `global_hotkey_proc` 转成 `GlobalHotKeyEvent`；以前把 manager 建在主线程，
//!   eframe/winit 的窗口循环不会泵 global-hotkey 的隐藏消息窗口，结果只有窗口内
//!   方向键生效、全局热键全失效。独立泵线程与主线程解耦，窗口失焦/最小化也照常触发。
//!
//! 代价要说清楚：不带修饰键的方向键一旦被 grab，运行期间**别的程序收不到方向键**。
//! 这是需求本身决定的（后台控制），设置里给了总开关，关掉就完全退回应用内快捷键。

use eframe::egui;
use global_hotkey::hotkey::{Code, HotKey};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    VolumeUp,
    VolumeDown,
    Prev,
    Next,
    Quit,
}

impl Action {
    /// 去抖槽位
    pub fn slot(self) -> usize {
        match self {
            Action::VolumeUp => 0,
            Action::VolumeDown => 1,
            Action::Prev => 2,
            Action::Next => 3,
            Action::Quit => 4,
        }
    }

    /// 连按去抖：切歌必须比音量更钝，否则按住 ←/→ 的自动重复会连跳十几首。
    /// 退出给更长间隔，避免长按 Esc 时反复触发关闭。
    pub fn min_gap(self) -> Duration {
        match self {
            Action::Prev | Action::Next => Duration::from_millis(220),
            Action::VolumeUp | Action::VolumeDown => Duration::from_millis(45),
            Action::Quit => Duration::from_millis(500),
        }
    }
}

/// 固定键位。顺序即注册顺序，方便日志排查。
const BINDINGS: [(Code, Action); 5] = [
    (Code::ArrowUp, Action::VolumeUp),
    (Code::ArrowDown, Action::VolumeDown),
    (Code::ArrowLeft, Action::Prev),
    (Code::ArrowRight, Action::Next),
    (Code::Escape, Action::Quit),
];

pub const HINT: &str = "↑/↓ 音量 · ←/→ 切歌 · Esc 退出";

/// Windows 专用：热键泵线程的生命周期守卫。
/// 关闭/重开全局热键时向泵线程投递 WM_QUIT，让它在同一线程 Drop manager（注销热键）并退出，
/// 避免设置页反复切换导致线程与热键注册泄漏。
#[cfg(windows)]
mod win32_pump {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Arc;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, PostThreadMessageW, TranslateMessage, MSG, WM_QUIT,
    };

    #[link(name = "user32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    pub struct Guard {
        thread_id: Arc<AtomicU32>,
        alive: Arc<AtomicBool>,
    }

    impl Guard {
        pub fn new() -> (Self, Arc<AtomicU32>, Arc<AtomicBool>) {
            let thread_id = Arc::new(AtomicU32::new(0));
            let alive = Arc::new(AtomicBool::new(true));
            (
                Self {
                    thread_id: thread_id.clone(),
                    alive: alive.clone(),
                },
                thread_id,
                alive,
            )
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            self.alive.store(false, Ordering::SeqCst);
            let tid = self.thread_id.swap(0, Ordering::SeqCst);
            if tid != 0 {
                unsafe {
                    PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
        }
    }

    /// 阻塞泵出本线程消息队列；WM_HOTKEY 由 global_hotkey 的窗口过程处理并投递到 channel。
    /// 返回 false 表示收到 WM_QUIT 或出错，应退出线程。
    pub fn pump_once() -> bool {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            let ret = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
            if ret <= 0 {
                return false;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        true
    }

    pub fn current_thread_id() -> u32 {
        unsafe { GetCurrentThreadId() }
    }
}

pub struct Hotkeys {
    /// Linux：持有它才算保持注册；Drop 时自动注销
    #[cfg(not(windows))]
    #[allow(dead_code)]
    manager: Option<GlobalHotKeyManager>,
    /// Windows：泵线程守卫，Drop 时发 WM_QUIT 让该线程注销热键并退出
    #[cfg(windows)]
    #[allow(dead_code)]
    guard: Option<win32_pump::Guard>,
    queue: Arc<Mutex<Vec<Action>>>,
    /// 泵线程写回的实时状态（仅 Windows 使用）
    live_status: Arc<Mutex<Option<String>>>,
    /// 给设置界面看的状态
    pub status: String,
    /// 是否真的注册成功（决定还要不要走应用内方向键兜底）
    pub active: bool,
}

impl Hotkeys {
    pub fn inactive(reason: impl Into<String>) -> Self {
        Self {
            #[cfg(not(windows))]
            manager: None,
            #[cfg(windows)]
            guard: None,
            queue: Arc::new(Mutex::new(Vec::new())),
            live_status: Arc::new(Mutex::new(None)),
            status: reason.into(),
            active: false,
        }
    }

    pub fn install(ctx: &egui::Context, enabled: bool) -> Self {
        if !enabled {
            return Self::inactive("已关闭（仅窗口内方向键可用）");
        }

        #[cfg(windows)]
        {
            Self::install_windows(ctx)
        }
        #[cfg(not(windows))]
        {
            Self::install_linux(ctx)
        }
    }

    /// Windows：热键管理器、注册、消息泵、事件消费全部在同一个专用线程完成。
    #[cfg(windows)]
    fn install_windows(ctx: &egui::Context) -> Self {
        let queue = Arc::new(Mutex::new(Vec::new()));
        let live_status = Arc::new(Mutex::new(None::<String>));
        let debug = std::env::var_os("HWPLAYER_DEBUG").is_some();
        let (guard, thread_id, alive) = win32_pump::Guard::new();

        let q = queue.clone();
        let st = live_status.clone();
        let ctx2 = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("hotkey-pump".to_string())
            .spawn(move || {
                thread_id.store(
                    win32_pump::current_thread_id(),
                    std::sync::atomic::Ordering::SeqCst,
                );
                // WM_HOTKEY 投递到本线程队列，manager 也必须在本线程创建与 Drop
                let manager = match GlobalHotKeyManager::new() {
                    Ok(m) => m,
                    Err(e) => {
                        *st.lock().unwrap_or_else(|p| p.into_inner()) = Some(format!("不可用：{e}"));
                        return;
                    }
                };
                let mut map: HashMap<u32, Action> = HashMap::new();
                let mut failed: Vec<String> = Vec::new();
                for (code, act) in BINDINGS {
                    let hk = HotKey::new(None, code);
                    match manager.register(hk) {
                        Ok(_) => {
                            map.insert(hk.id(), act);
                        }
                        Err(e) => failed.push(format!("{code:?}: {e}")),
                    }
                }
                if map.is_empty() {
                    *st.lock().unwrap_or_else(|p| p.into_inner()) =
                        Some(format!("注册失败：{}", failed.join("；")));
                    return;
                }
                let status = if failed.is_empty() {
                    format!("已启用（{HINT}）")
                } else {
                    format!("部分键位被占用：{}；其余已启用（{HINT}）", failed.join("；"))
                };
                if debug {
                    eprintln!("[hotkey] win32 pump running, {} key(s): {}", map.len(), status);
                }
                *st.lock().unwrap_or_else(|p| p.into_inner()) = Some(status);

                // 事件通道唯一消费者在本线程：派发（WM_HOTKEY→channel）与消费同线程完成
                let rx = GlobalHotKeyEvent::receiver().clone();
                while alive.load(std::sync::atomic::Ordering::SeqCst) && win32_pump::pump_once() {
                    while let Ok(ev) = rx.try_recv() {
                        if ev.state != HotKeyState::Pressed {
                            continue;
                        }
                        if let Some(a) = map.get(&ev.id) {
                            if debug {
                                eprintln!("[hotkey] grab fired: {a:?}");
                            }
                            if let Ok(mut v) = q.lock() {
                                if v.len() < 64 {
                                    v.push(*a);
                                }
                            }
                            ctx2.request_repaint();
                        }
                    }
                }
                // manager 在此 Drop，注销本线程注册的全部热键
            })
            .is_ok();

        if !spawned {
            return Self::inactive("热键泵线程启动失败");
        }
        Self {
            guard: Some(guard),
            queue,
            live_status,
            status: "正在启用全局热键…".to_string(),
            active: true,
        }
    }

    /// Linux（X11）：X 服务器接管 grab，主线程建 manager + 独立事件接收线程即可。
    #[cfg(not(windows))]
    fn install_linux(ctx: &egui::Context) -> Self {
        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => m,
            Err(e) => {
                return Self::inactive(format!("不可用：{e}（Wayland 会话需要 X11 才能全局 grab）"))
            }
        };

        let mut map: HashMap<u32, Action> = HashMap::new();
        let mut failed: Vec<String> = Vec::new();
        for (code, act) in BINDINGS {
            let hk = HotKey::new(None, code);
            match manager.register(hk) {
                Ok(_) => {
                    map.insert(hk.id(), act);
                }
                Err(e) => failed.push(format!("{code:?}: {e}")),
            }
        }
        if map.is_empty() {
            return Self::inactive(format!("注册失败：{}", failed.join("；")));
        }

        let queue = Arc::new(Mutex::new(Vec::new()));
        let q = queue.clone();
        let ctx2 = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("hotkey-evt".to_string())
            .spawn(move || {
                let debug = std::env::var_os("HWPLAYER_DEBUG").is_some();
                let rx = GlobalHotKeyEvent::receiver().clone();
                while let Ok(ev) = rx.recv() {
                    if ev.state != HotKeyState::Pressed {
                        continue;
                    }
                    if let Some(a) = map.get(&ev.id) {
                        if debug {
                            eprintln!("[hotkey] grab fired: {a:?}");
                        }
                        if let Ok(mut v) = q.lock() {
                            if v.len() < 64 {
                                v.push(*a);
                            }
                        }
                        ctx2.request_repaint();
                    }
                }
            })
            .is_ok();

        let status = if failed.is_empty() {
            format!("已启用（{HINT}）")
        } else {
            format!("部分键位被占用：{}；其余已启用（{HINT}）", failed.join("；"))
        };
        if !spawned {
            return Self::inactive("事件线程启动失败");
        }
        Self {
            manager: Some(manager),
            queue,
            live_status: Arc::new(Mutex::new(None)),
            status,
            active: true,
        }
    }

    pub fn drain(&mut self) -> Vec<Action> {
        // 同步 Windows 泵线程写回的注册状态
        if let Ok(mut st) = self.live_status.lock() {
            if let Some(s) = st.take() {
                self.status = s;
            }
        }
        match self.queue.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => Vec::new(),
        }
    }
}
