use crate::config::Config;
use crate::library::{self, Song};
use crate::lyrics::{self, LyricLine};
use crate::lyrics_online;
use crate::mpv::Mpv;
use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// 等响度后台线程回报
enum LoudMsg {
    Done(std::path::PathBuf, crate::loudness::Entry),
    Progress(usize, usize, String),
    Finished,
}

/// 桌面歌词窗口的稳定标题（仅 egui 子 viewport 路径使用）
#[cfg(not(windows))]
pub const LYRIC_WINDOW_TITLE: &str = "hwplayer-desktop-lyric";

/// 内置目录浏览器（兜底）：系统没有 zenity / kdialog 等原生选择器时使用
pub struct DirBrowser {
    dir: PathBuf,
    entries: Vec<PathBuf>,
    err: Option<String>,
}

impl DirBrowser {
    fn new(start: PathBuf) -> Self {
        let mut b = Self {
            dir: start,
            entries: Vec::new(),
            err: None,
        };
        b.refresh();
        b
    }

    /// 重新列出当前目录下的子目录（只保留目录，跳过隐藏项）
    fn refresh(&mut self) {
        self.entries.clear();
        self.err = None;
        match std::fs::read_dir(&self.dir) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let p = e.path();
                    if !p.is_dir() {
                        continue;
                    }
                    let hidden = e
                        .file_name()
                        .to_str()
                        .map(|n| n.starts_with('.'))
                        .unwrap_or(false);
                    if hidden {
                        continue;
                    }
                    self.entries.push(p);
                }
                self.entries
                    .sort_by(|a, b| a.file_name().cmp(&b.file_name()));
            }
            Err(e) => self.err = Some(format!("无法读取目录：{}", e)),
        }
    }

    fn goto(&mut self, p: PathBuf) {
        self.dir = p;
        self.refresh();
    }
}

/// 设置窗口分页。选项太多堆一页放不下，分成四类，顶部标签切换。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsTab {
    Lyrics,  // 歌词外观 + 歌词源顺序
    Audio,   // 等响度
    Hotkey,  // 全局热键
    Library, // 曲库缓存 + 清除数据
}

pub struct App {
    cfg: Config,
    mpv: Option<Mpv>,
    mpv_err: Option<String>,

    songs: Vec<Song>,
    current: Option<usize>,
    /// 播放列表缓存里的文件夹快照（用于判断是否文件夹变了要强制全量重扫）
    library_folders: Vec<PathBuf>,
    /// 缓存的文件夹列表是否与当前一致（不一致时本次扫描忽略旧签名）
    library_cache_valid: bool,

    playing: bool,
    position: f64,
    duration: f64,

    lyrics: Vec<LyricLine>,
    lyric_index: Option<usize>,
    last_scrolled: Option<usize>,

    folder_input: String,
    status: String,

    dl_rx: Option<Receiver<String>>,
    scan_rx: Option<Receiver<Vec<Song>>>,
    /// 系统文件夹选择器（子进程）的异步结果：Ok(None) = 用户取消
    pick_rx: Option<Receiver<Result<Option<PathBuf>, String>>>,
    /// 内置目录浏览器：仅当系统没有任何原生文件选择器时兜底
    browser: Option<DirBrowser>,
    /// 等响度测量结果缓存
    loud_store: crate::loudness::Store,
    /// 响度扫描/单曲测量的回报
    loud_rx: Option<Receiver<LoudMsg>>,
    /// 当前曲目实际施加的增益（None = 未启用或未就绪）
    applied_gain: Option<f32>,

    seeking: bool,
    seek_value: f64,
    /// 启动恢复：mpv 异步 loadfile 完成后要跳到的位置（秒）。None=不需要跳转
    pending_seek: Option<f64>,
    /// 播放进度写盘节流：每 5 秒记一次 last_position，避免每帧写磁盘
    last_progress_save: Option<Instant>,
    /// 列表已自动滚动到的当前曲目；仅当 current 变化时滚一次，不打断手动滚动
    last_scrolled_song: Option<usize>,
    /// 刚切歌后短时间内忽略残余的结束状态，防止连锁跳歌
    eof_guard_until: Option<Instant>,
    /// 本曲的“播放结束”是否已处理过（每曲只切一次）
    ended_for_track: bool,
    /// 本曲开始播放的时刻：太短就“播完”属于异常（坏文件/无声卡瞬间 EOF），不当作续播
    track_started_at: Instant,

    /// 全局热键：首帧才注册（此时 egui Context 就绪，且确定在主线程）
    hotkeys: crate::hotkeys::Hotkeys,
    hotkey_ready: bool,
    /// Windows 任务栏缩略图三按钮（上一曲 / 播放暂停 / 下一曲）
    #[cfg(windows)]
    taskbar: crate::taskbar_win32::TaskbarButtons,
    /// 各动作上次触发时间，用于去抖（连按 ←/→ 不会连跳十几首）
    hotkey_last: [Option<Instant>; 5],
    /// 音量改动攒 800ms 再写配置，避免按住 ↑/↓ 时狂写磁盘
    volume_dirty_at: Option<Instant>,

    show_settings: bool,
    /// 设置窗口当前分页
    settings_tab: SettingsTab,
    /// 设置里"清除本程序所有数据"的二次确认：第一次点进入确认态，第二次才真删
    confirm_purge: bool,
    /// 桌面歌词窗口位置只在首帧设置，之后交给系统拖动，避免每帧回写导致抖动/不跟手
    #[cfg(not(windows))]
    lyric_pos_init: bool,
    /// 打乱前的原始顺序（退出随机时可恢复，和 folia 的 originalOrder 一致）
    original_order: Option<Vec<PathBuf>>,
    /// Windows：分层窗口自绘的桌面歌词（不依赖 GL 透明通道）
    #[cfg(windows)]
    overlay: crate::lyric_win32::Overlay,
    #[cfg(windows)]
    overlay_started: bool,
}

impl App {
    pub fn new(cfg: Config) -> Self {
        let (mpv, mpv_err) = match Mpv::new(cfg.volume) {
            Ok(m) => (Some(m), None),
            Err(e) => (None, Some(format!("libmpv 未就绪：{}", e))),
        };
        let folder_input = cfg
            .music_folders
            .last()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut app = Self {
            cfg,
            mpv,
            mpv_err,
            songs: Vec::new(),
            current: None,
            library_folders: Vec::new(),
            library_cache_valid: false,
            playing: false,
            position: 0.0,
            duration: 0.0,
            lyrics: Vec::new(),
            lyric_index: None,
            last_scrolled: None,
            folder_input,
            status: "就绪。选择一个音乐文件夹开始。".to_string(),
            dl_rx: None,
            scan_rx: None,
            pick_rx: None,
            browser: None,
            loud_store: crate::loudness::Store::load(),
            loud_rx: None,
            applied_gain: None,
            seeking: false,
            seek_value: 0.0,
            pending_seek: None,
            last_progress_save: None,
            last_scrolled_song: None,
            eof_guard_until: None,
            ended_for_track: false,
            track_started_at: Instant::now(),
            hotkeys: crate::hotkeys::Hotkeys::inactive("等待初始化"),
            hotkey_ready: false,
            #[cfg(windows)]
            taskbar: crate::taskbar_win32::TaskbarButtons::new(),
            hotkey_last: [None; 5],
            volume_dirty_at: None,
            show_settings: false,
            settings_tab: SettingsTab::Lyrics,
            confirm_purge: false,
            original_order: None,
            #[cfg(not(windows))]
            lyric_pos_init: false,
            #[cfg(windows)]
            overlay: crate::lyric_win32::Overlay::new(),
            #[cfg(windows)]
            overlay_started: false,
        };
        // 秒开：先把上次缓存的播放列表填进去，用户立刻能看到/播放，
        // 不必等全库 lofty 读标签。缓存里存的就是上次看到的顺序（含用户打乱后的结果），
        // 所以这里原样恢复，不再按时间种子重新 shuffle —— 只有用户点「打乱」才重排。
        let had_cache = if let Some(cache) = library::load_cache() {
            app.songs = cache.songs;
            app.library_folders = cache.folders;
            !app.songs.is_empty()
        } else {
            false
        };
        if !had_cache && app.cfg.shuffle {
            // 缓存失效要全量重扫，列表会回到标题序，「已打乱」标记不再成立
            app.cfg.shuffle = false;
        }
        // 恢复「原顺序」能力：打乱前的顺序随配置落盘，重启后仍可一键还原
        app.original_order = app.cfg.original_order.clone();
        if had_cache {
            app.status = format!(
                "已载入上次的曲库（{} 首），后台增量更新中…",
                app.songs.len()
            );
        }
        // 恢复上次播放的歌曲与进度：loadfile 是异步的，先记下 pending_seek，
        // 等 poll_mpv 拿到真实时长后再 seek 过去并继续播放。
        if let Some(p) = app.cfg.last_playing.clone() {
            if let Some(i) = app.songs.iter().position(|s| s.path.to_string_lossy() == p.as_str()) {
                let song = app.songs[i].clone();
                app.current = Some(i);
                app.position = app.cfg.last_position.max(0.0);
                app.duration = if song.duration_ms > 0 {
                    song.duration_ms as f64 / 1000.0
                } else {
                    0.0
                };
                app.pending_seek = Some(app.position);
                app.apply_gain(&song);
                app.load_lyrics_for(&song);
                if let Some(m) = &app.mpv {
                    m.set_volume(app.cfg.volume);
                    m.load(&song.path.to_string_lossy(), true);
                }
                app.status = format!("已恢复上次播放：{}", song.display());
            }
        }
        // 文件夹列表变了（新增/删除），缓存可能整批失效，强制全量；否则增量。
        app.library_cache_valid = app.library_folders == app.cfg.music_folders;
        if app.cfg.rescan_on_start && !app.cfg.music_folders.is_empty() {
            app.start_scan("正在扫描上次的文件夹…");
        }
        app
    }

    // ---------------- 曲库 ----------------

    /// 后台扫描所有已导入文件夹
    fn start_scan(&mut self, msg: &str) {
        if self.scan_rx.is_some() {
            return;
        }
        let folders = self.cfg.music_folders.clone();
        if folders.is_empty() {
            self.status = "还没有导入任何文件夹。".to_string();
            return;
        }
        let (tx, rx) = mpsc::channel();
        // 文件夹没变才复用旧签名；变了就当空缓存全量扫，避免残留已删文件夹里的歌
        let old = if self.library_cache_valid {
            self.songs.clone()
        } else {
            Vec::new()
        };
        let debug = std::env::var_os("HWPLAYER_DEBUG").is_some();
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            // 增量：签名未变的文件直接复用旧标签，只对新文件/改动文件读 lofty
            let all = library::scan_folders_incremental(&folders, &old);
            // 保持上次看到的顺序（用户打乱过就维持打乱序），只把新增的歌追加到末尾；
            // 不再无条件按标题重排，否则每次启动/扫描列表都会变。
            let all = library::reorder_like(&old, all);
            if debug {
                eprintln!(
                    "[scan] {:.2}s, {} songs (old cache {})",
                    t0.elapsed().as_secs_f64(),
                    all.len(),
                    old.len()
                );
            }
            let _ = tx.send(all);
        });
        self.scan_rx = Some(rx);
        self.status = msg.to_string();
    }

    fn poll_scan(&mut self) {
        let received = match &self.scan_rx {
            Some(rx) => match rx.try_recv() {
                Ok(v) => Some(v),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scan_rx = None;
                    None
                }
            },
            None => None,
        };
        if let Some(songs) = received {
            self.scan_rx = None;
            // 缓存写的是 shuffle 前的稳定顺序，下次秒开再按当前设置决定是否打乱
            library::save_cache(&library::LibraryCache {
                version: library::CACHE_VERSION,
                folders: self.cfg.music_folders.clone(),
                songs: songs.clone(),
            });
            self.library_folders = self.cfg.music_folders.clone();
            self.library_cache_valid = true;

            let cur_path = self.current.and_then(|i| self.songs.get(i).map(|s| s.path.clone()));
            // 不再按 cfg.shuffle 重新随机：顺序由缓存/扫描结果原样决定，
            // 只有用户点「打乱」按钮才 change 顺序（见 shuffle_playlist）。
            self.songs = songs;
            self.current = cur_path.and_then(|p| self.songs.iter().position(|s| s.path == p));
            if let Some(idx) = self.current {
                let s = self.songs[idx].clone();
                self.load_lyrics_for(&s);
            }
            self.status = format!("扫描完成，曲库共 {} 首。", self.songs.len());
        }
    }

    /// 打开系统自带的文件夹选择器（后台线程，避免阻塞界面）。
    /// 若系统没有任何原生选择器，自动退到内置目录浏览器。
    fn start_pick_folder(&mut self) {
        if self.pick_rx.is_some() || self.browser.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(pick_folder());
        });
        self.pick_rx = Some(rx);
        self.status = "正在打开系统文件选择器…".to_string();
    }

    fn poll_pick_folder(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.pick_rx.take() else { return };
        match rx.try_recv() {
            Ok(Ok(Some(p))) => {
                self.folder_input = p.to_string_lossy().into_owned();
                self.import_folder(p);
            }
            Ok(Ok(None)) => {
                self.status = "已取消选择。".to_string();
            }
            Ok(Err(msg)) => {
                // 系统缺少原生选择器 → 用内置浏览器兜底，保证任何环境都能选目录
                self.status = msg;
                let start = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
                self.browser = Some(DirBrowser::new(start));
                ctx.request_repaint();
            }
            Err(mpsc::TryRecvError::Empty) => {
                // 选择器还开着，放回去继续等
                self.pick_rx = Some(rx);
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.status = "系统文件选择器已退出。".to_string();
            }
        }
    }

    fn import_folder(&mut self, path: PathBuf) {
        if !path.is_dir() {
            self.status = "路径不是有效文件夹。".to_string();
            return;
        }
        if !self.cfg.music_folders.contains(&path) {
            self.cfg.music_folders.push(path);
            self.cfg.save();
            // 文件夹列表变了：缓存签名不可用，本次强制全量
            self.library_cache_valid = false;
        }
        // 统一走后台重扫，避免大库卡界面
        self.start_scan("正在扫描文件夹…");
    }

    /// 清除本程序在这台电脑上的所有数据与缓存（含旧版残留），回到全新状态。
    /// 只删程序专属目录，不碰用户的音乐/歌词文件。停掉后台任务并清空内存状态，
    /// 避免被清掉的缓存又被 scan/loud 线程写回来。用户随后重新选一次文件夹即可。
    fn purge_everything(&mut self) {
        let res = crate::cleanup::purge_all();
        // 终止在途的后台任务：接收端 drop 后，线程发的消息无人收，自然不会落盘
        self.scan_rx = None;
        self.dl_rx = None;
        self.loud_rx = None;
        self.browser = None;

        // 清空曲库与所有缓存态
        self.songs.clear();
        self.current = None;
        self.original_order = None;
        self.library_folders.clear();
        self.library_cache_valid = false;
        self.loud_store.items.clear();
        self.applied_gain = None;
        if let Some(mpv) = &self.mpv {
            mpv.stop();
        }
        self.lyrics.clear();
        self.lyric_index = None;
        self.playing = false;
        self.eof_guard_until = None;
        self.ended_for_track = false;
        self.folder_input.clear();

        // 配置恢复默认：music_folders 清空，下次启动不再沿用失效的旧路径。
        // 落一份全新的空配置（等价于首次安装）；旧目录已删，会写到新的 hwplayer 目录。
        self.cfg = Config::default();
        self.cfg.save();

        self.confirm_purge = false;
        self.show_settings = false;
        let n = res.removed.len();
        let fail = if res.failed.is_empty() {
            String::new()
        } else {
            format!(
                "，{} 处未能删除：{}",
                res.failed.len(),
                res.failed
                    .iter()
                    .map(|(p, e)| format!("{} ({})", p.display(), e))
                    .collect::<Vec<_>>()
                    .join("；")
            )
        };
        self.status = format!(
            "已清除本程序全部数据（{} 项{}）。请重新选择音乐文件夹。",
            n, fail
        );
    }

    /// 把当前列表顺序写进缓存，保证重启后看到的就是此刻的顺序（含打乱结果）
    fn save_library_order(&self) {
        library::save_cache(&library::LibraryCache {
            version: library::CACHE_VERSION,
            folders: self.cfg.music_folders.clone(),
            songs: self.songs.clone(),
        });
    }

    /// 打乱歌单顺序：直接重排列表本身，下一首就是列表里的下一首
    fn shuffle_playlist(&mut self) {
        if self.songs.len() < 2 {
            self.status = "曲目太少，不需要打乱。".to_string();
            return;
        }
        let cur_path = self.current.and_then(|i| self.songs.get(i).map(|s| s.path.clone()));
        // 只在第一次打乱前记一次，后续再打乱不会覆盖原始顺序
        if self.original_order.is_none() {
            self.original_order = Some(self.songs.iter().map(|s| s.path.clone()).collect());
        }
        shuffle(&mut self.songs);
        self.current = cur_path.and_then(|p| self.songs.iter().position(|s| s.path == p));
        // 把打乱结果与原始顺序都落盘：重启后保持这个顺序，且仍能一键还原
        self.cfg.original_order = self.original_order.clone();
        self.cfg.save();
        self.save_library_order();
        let pos = self
            .current
            .map(|i| format!("（当前曲目现在第 {} 位）", i + 1))
            .unwrap_or_default();
        self.status = format!("已打乱歌单顺序{}，左侧列表就是播放顺序。", pos);
    }

    /// 恢复打乱前的原始顺序（按路径找回，期间增删的歌不受影响）
    fn restore_order(&mut self) {
        let Some(order) = self.original_order.take() else {
            self.status = "还没有打乱过歌单。".to_string();
            return;
        };
        let cur_path = self.current.and_then(|i| self.songs.get(i).map(|s| s.path.clone()));
        let mut by_path: std::collections::HashMap<PathBuf, Song> =
            self.songs.drain(..).map(|s| (s.path.clone(), s)).collect();
        for p in &order {
            if let Some(s) = by_path.remove(p) {
                self.songs.push(s);
            }
        }
        // 不在原始顺序里的（打乱后新导入的）保持排在后面
        let mut rest: Vec<Song> = by_path.into_values().collect();
        sort_songs(&mut rest);
        self.songs.extend(rest);
        self.current = cur_path.and_then(|p| self.songs.iter().position(|s| s.path == p));
        self.cfg.original_order = None;
        self.cfg.save();
        self.save_library_order();
        self.status = "已恢复原始顺序。".to_string();
    }

    // ---------------- 播放 ----------------

    fn play_index(&mut self, idx: usize) {
        if idx >= self.songs.len() {
            return;
        }
        self.current = Some(idx);
        let song = self.songs[idx].clone();
        if std::env::var_os("HWPLAYER_DEBUG").is_some() {
            eprintln!("[switch] idx={} song={}", idx, song.display());
        }
        // 先定增益再 load，避免开头一瞬间音量跳一下
        self.apply_gain(&song);
        if let Some(m) = &self.mpv {
            // 切歌前排空滞留的结束事件：上一曲的迟到 EOF 不能落到新曲上
            let _ = m.take_end_file();
            m.load(&song.path.to_string_lossy(), true);
        }
        self.duration = if song.duration_ms > 0 {
            song.duration_ms as f64 / 1000.0
        } else {
            0.0
        };
        self.position = 0.0;
        self.playing = true;
        self.ended_for_track = false;
        self.track_started_at = Instant::now();
        // loadfile 是异步的：给 mpv 500ms 完成切换，期间收到的结束信号一律丢弃
        self.eof_guard_until = Some(Instant::now() + Duration::from_millis(500));
        self.last_scrolled = None;
        self.last_scrolled_song = Some(idx);
        self.load_lyrics_for(&song);
        // 记住正在播的曲目，进度由 update 里的节流逻辑持续更新
        self.cfg.last_playing = Some(song.path.to_string_lossy().into_owned());
        self.cfg.last_position = 0.0;
        self.cfg.save();
        self.status = format!("正在播放：{}", song.display());
    }

    /// 节流持久化播放进度：每 5 秒写一次，避免每帧写盘
    fn remember_progress(&mut self) {
        let due = self
            .last_progress_save
            .map(|t| t.elapsed() >= Duration::from_secs(5))
            .unwrap_or(true);
        if !due {
            return;
        }
        self.last_progress_save = Some(Instant::now());
        if let Some(i) = self.current {
            if let Some(song) = self.songs.get(i) {
                self.cfg.last_playing = Some(song.path.to_string_lossy().into_owned());
                self.cfg.last_position = self.position.max(0.0);
                self.cfg.save();
            }
        }
    }

    /// 结算并施加等响度增益；没有数据且允许自动测量时，顺带起个后台测量
    fn apply_gain(&mut self, song: &Song) {
        let cfg = self.cfg.loudness.clone();
        if !cfg.enabled {
            self.applied_gain = None;
            if let Some(m) = &self.mpv {
                m.set_gain_db(None);
            }
            return;
        }
        let gain = crate::loudness::resolve_gain(&cfg, song, &self.loud_store);
        self.applied_gain = gain;
        if std::env::var_os("HWPLAYER_DEBUG").is_some() {
            eprintln!("[gain] {} -> {:?} dB", song.display(), gain);
        }
        if let Some(m) = &self.mpv {
            m.set_gain_db(gain);
        }
        // 没有标签、缓存里也没有 → 现场测一首
        let tags = crate::loudness::read_tags(&song.path);
        let has_gain = tags.track_gain.is_some() || tags.album_gain.is_some();
        if !has_gain && cfg.auto_analyze && self.loud_store.get_valid(song).is_none() {
            if self.loud_rx.is_none() {
                let (tx, rx) = mpsc::channel();
                let s2 = song.clone();
                let max_sec = cfg.max_analyze_sec;
                let target = cfg.target_db;
                std::thread::spawn(move || {
                    if let Some(rep) = crate::loudness::analyze_file(&s2.path, max_sec, target) {
                        if let Some((size, mtime)) = crate::loudness::file_sig(&s2.path) {
                            let _ = tx.send(LoudMsg::Done(
                                s2.path.clone(),
                                crate::loudness::Entry {
                                    gain_db: rep.gain_db,
                                    peak: rep.peak,
                                    size,
                                    mtime,
                                    ver: crate::loudness::CACHE_VERSION,
                                },
                            ));
                        }
                    }
                    let _ = tx.send(LoudMsg::Finished);
                });
                self.loud_rx = Some(rx);
                self.status = format!("正在测量响度：{}", song.display());
            }
        }
    }

    /// 全库扫描响度（已有有效缓存的跳过，可中断后续跑）
    fn start_loud_scan(&mut self) {
        if self.loud_rx.is_some() {
            self.status = "响度测量已在运行。".to_string();
            return;
        }
        if self.songs.is_empty() {
            return;
        }
        let songs = self.songs.clone();
        let cfg = self.cfg.loudness.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut store = crate::loudness::Store::load();
            let total = songs.len();
            for (i, s) in songs.iter().enumerate() {
                if store.get_valid(s).is_some() {
                    let _ = tx.send(LoudMsg::Progress(
                        i + 1,
                        total,
                        format!("跳过（已测过）：{}", s.display()),
                    ));
                    continue;
                }
                let _ = tx.send(LoudMsg::Progress(
                    i + 1,
                    total,
                    format!("测量中：{}", s.display()),
                ));
                match crate::loudness::analyze_file(&s.path, cfg.max_analyze_sec, cfg.target_db) {
                    Some(rep) => {
                        if let Some((size, mtime)) = crate::loudness::file_sig(&s.path) {
                            let e = crate::loudness::Entry {
                                gain_db: rep.gain_db,
                                peak: rep.peak,
                                size,
                                mtime,
                                ver: crate::loudness::CACHE_VERSION,
                            };
                            store.put(&s.path, e.clone());
                            store.save(); // 边测边存，中途关掉也不白测
                            let _ = tx.send(LoudMsg::Done(s.path.clone(), e));
                        }
                    }
                    None => {
                        let _ = tx.send(LoudMsg::Progress(
                            i + 1,
                            total,
                            format!("测量失败：{}", s.display()),
                        ));
                    }
                }
            }
            let _ = tx.send(LoudMsg::Finished);
        });
        self.loud_rx = Some(rx);
        self.status = "开始扫描响度…".to_string();
    }

    fn poll_loudness(&mut self) {
        let mut msgs = Vec::new();
        let mut done = false;
        if let Some(rx) = &self.loud_rx {
            loop {
                match rx.try_recv() {
                    Ok(m) => msgs.push(m),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
        }
        let mut last_status = None;
        for m in msgs {
            match m {
                LoudMsg::Done(path, e) => {
                    // 只关心当前曲目的结果，其余进缓存就够
                    let is_current = self
                        .current
                        .and_then(|i| self.songs.get(i))
                        .map(|s| s.path == path)
                        .unwrap_or(false);
                    self.loud_store.put(&path, e);
                    if is_current {
                        if let Some(i) = self.current {
                            let song = self.songs[i].clone();
                            self.apply_gain(&song);
                        }
                    }
                }
                LoudMsg::Progress(i, total, msg) => {
                    last_status = Some(format!("[{}/{}] {}", i, total, msg));
                }
                LoudMsg::Finished => {
                    self.loud_store.save();
                    last_status = Some("响度测量完成。".to_string());
                }
            }
        }
        if let Some(s) = last_status {
            self.status = s;
        }
        if done {
            self.loud_rx = None;
            self.loud_store.save();
        }
    }

    fn toggle_play(&mut self) {
        if self.current.is_none() {
            if !self.songs.is_empty() {
                self.play_index(0);
            }
            return;
        }
        if let Some(m) = &self.mpv {
            if m.paused() {
                m.set_pause(false);
                self.playing = true;
            } else {
                m.set_pause(true);
                self.playing = false;
            }
        }
    }

    fn next(&mut self) {
        if self.songs.is_empty() {
            return;
        }
        let i = match self.current {
            Some(i) => (i + 1) % self.songs.len(),
            None => 0,
        };
        self.play_index(i);
    }

    fn prev(&mut self) {
        if self.songs.is_empty() {
            return;
        }
        let i = match self.current {
            Some(i) => (i + self.songs.len() - 1) % self.songs.len(),
            None => 0,
        };
        self.play_index(i);
    }

    // ---------------- 全局热键 / 音量 ----------------

    /// 首帧才真正注册：此时 egui Context 就绪，且确定跑在主线程上
    fn init_hotkeys(&mut self, ctx: &egui::Context) {
        if self.hotkey_ready {
            return;
        }
        self.hotkey_ready = true;
        self.hotkeys = crate::hotkeys::Hotkeys::install(ctx, self.cfg.hotkey_enabled);
        if std::env::var_os("HWPLAYER_DEBUG").is_some() {
            eprintln!("[hotkey] {}", self.hotkeys.status);
        }
    }

    fn poll_hotkeys(&mut self, ctx: &egui::Context) {
        self.init_hotkeys(ctx);

        // 正在输入框里打字时，方向键归输入框，别拿来切歌/调音量；
        // Esc 也一样让给输入框（原生输入框用它取消编辑）。
        let typing = ctx.wants_keyboard_input();
        for a in self.hotkeys.drain() {
            if typing {
                continue;
            }
            self.act_hotkey(ctx, a);
        }

        // 全局热键没生效时（Wayland / 键位被其他程序占用 / 用户关掉）兜底：
        // 窗口有焦点也能用方向键/Esc，功能不至于完全消失。
        if !self.hotkeys.active && !typing {
            let acts = ctx.input(|i| {
                let mut v: Vec<crate::hotkeys::Action> = Vec::new();
                if i.key_pressed(egui::Key::ArrowUp) {
                    v.push(crate::hotkeys::Action::VolumeUp);
                }
                if i.key_pressed(egui::Key::ArrowDown) {
                    v.push(crate::hotkeys::Action::VolumeDown);
                }
                if i.key_pressed(egui::Key::ArrowLeft) {
                    v.push(crate::hotkeys::Action::Prev);
                }
                if i.key_pressed(egui::Key::ArrowRight) {
                    v.push(crate::hotkeys::Action::Next);
                }
                if i.key_pressed(egui::Key::Escape) {
                    v.push(crate::hotkeys::Action::Quit);
                }
                v
            });
            for a in acts {
                self.act_hotkey(ctx, a);
            }
        }

        // 音量写盘防抖：按住 ↑/↓ 时不要每个事件都落一次盘
        if let Some(t) = self.volume_dirty_at {
            if t.elapsed() >= Duration::from_millis(800) {
                self.cfg.save();
                self.volume_dirty_at = None;
            }
        }
    }

    fn act_hotkey(&mut self, ctx: &egui::Context, a: crate::hotkeys::Action) {
        let now = Instant::now();
        if let Some(t) = self.hotkey_last[a.slot()] {
            if now.duration_since(t) < a.min_gap() {
                return;
            }
        }
        self.hotkey_last[a.slot()] = Some(now);
        if std::env::var_os("HWPLAYER_DEBUG").is_some() {
            eprintln!("[hotkey] action={:?} volume={:.0}", a, self.cfg.volume);
        }
        match a {
            crate::hotkeys::Action::VolumeUp => {
                let step = self.cfg.hotkey_volume_step as f64;
                self.change_volume(step);
            }
            crate::hotkeys::Action::VolumeDown => {
                let step = self.cfg.hotkey_volume_step as f64;
                self.change_volume(-step);
            }
            crate::hotkeys::Action::Prev => self.prev(),
            crate::hotkeys::Action::Next => self.next(),
            crate::hotkeys::Action::Quit => {
                // 关闭前先落盘音量/设置，避免刚调完音量就按 Esc 丢掉。
                self.cfg.save();
                if std::env::var_os("HWPLAYER_DEBUG").is_some() {
                    eprintln!("[quit] ESC -> close viewport");
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn change_volume(&mut self, delta: f64) {
        let v = (self.cfg.volume + delta).clamp(0.0, 130.0);
        if (v - self.cfg.volume).abs() < 0.01 {
            return;
        }
        self.cfg.volume = v;
        if let Some(m) = &self.mpv {
            m.set_volume(v);
        }
        self.status = format!("音量 {:.0}%", v);
        self.volume_dirty_at = Some(Instant::now());
    }

    fn poll_mpv(&mut self) {
        let (pos, dur, paused, eof_reached, ev_ended) = match &self.mpv {
            Some(m) => (
                m.time_pos(),
                m.duration(),
                m.paused(),
                m.eof_reached(),
                // 每帧排空事件队列：END_FILE(EOF/ERROR) 是「播完了」的主判据，
                // keep-open=no 下每首恰好发一次，与 libmpv 版本/音频后端/格式无关。
                m.take_end_file(),
            ),
            None => return,
        };
        self.position = pos;
        if dur > 0.0 {
            self.duration = dur;
        }
        if self.current.is_some() {
            self.playing = !paused;
        }

        // 启动恢复：mpv loadfile 异步，等拿到真实时长后跳到上次的位置（只跳一次）
        if let Some(target) = self.pending_seek {
            if dur > 0.0 {
                self.pending_seek = None;
                if let Some(m) = &self.mpv {
                    m.seek_abs(target);
                }
                // 刚恢复时位置已从 0 跳到 target，给一小段保护窗避免瞬时 EOF 误判
                self.eof_guard_until = Some(Instant::now() + Duration::from_millis(500));
                self.track_started_at = Instant::now();
                if std::env::var_os("HWPLAYER_DEBUG").is_some() {
                    eprintln!("[resume] seek to {:.2}s", target);
                }
            }
        }

        if std::env::var_os("HWPLAYER_DEBUG").is_some() {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n % 40 == 0 {
                eprintln!(
                    "[poll] pos={:.2} dur={:.2} paused={} eof={} ev_ended={}",
                    pos, dur, paused, eof_reached, ev_ended
                );
            }
        }

        // 切歌保护窗：loadfile 是异步的，窗口内取到的结束信号一律丢弃。
        // 不缓存——若缓存，坏文件 / 无声卡等「几十毫秒就 EOF」的异常会每
        // 500ms 跳一首，把整个列表连锁跳光。正常曲目（秒级以上）播完时窗口早已结束。
        if let Some(until) = self.eof_guard_until {
            if Instant::now() < until {
                return;
            }
            self.eof_guard_until = None;
        }
        if self.current.is_none() || self.ended_for_track {
            return;
        }
        // 本曲必须真的播放过一段时间：文件损坏、格式不支持或音频设备异常时
        // mpv 会瞬间发出 EOF，那不算「播完了一首」，不应续播。
        if self.track_started_at.elapsed() < Duration::from_millis(700) {
            return;
        }

        // 结束信号：事件为主，属性为辅；三者 EOF 后都不会持续为真，
        // 配合 ended_for_track 保证每曲只切一次。
        //  a) END_FILE 事件（keep-open=no 下必发）
        //  b) eof-reached 属性
        //  c) 进度接近结尾且已暂停 —— 宽松兜底，容差从 0.2s 放宽到 1s，
        //    且不再把 pause 当成所有路径的硬条件
        let progress_end = dur > 0.5 && pos > 0.0 && pos >= dur - 1.0 && paused;
        if !(ev_ended || eof_reached || progress_end) {
            return;
        }
        self.ended_for_track = true;
        if std::env::var_os("HWPLAYER_DEBUG").is_some() {
            if let Some(i) = self.current {
                let name = self.songs.get(i).map(|s| s.display()).unwrap_or_default();
                eprintln!("[advance] from={} song={}", i, name);
            }
        }
        self.next();
    }

    // ---------------- 歌词 ----------------

    fn load_lyrics_for(&mut self, song: &Song) {
        self.lyrics.clear();
        self.lyric_index = None;

        let stem = song
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let dir = song.path.parent().map(|p| p.to_path_buf());

        let mut main: Option<Vec<LyricLine>> = None;
        if let Some(dir) = &dir {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
                    if !ext.eq_ignore_ascii_case("lrc") {
                        continue;
                    }
                    let ps = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                    if ps.to_lowercase().ends_with(".tlyric") {
                        continue;
                    }
                    if ps.eq_ignore_ascii_case(&stem) {
                        if let Some(l) = lyrics::load_lrc_file(&p) {
                            main = Some(l);
                            break;
                        }
                    }
                }
            }
        }

        if main.is_none() {
            if let Some(text) = library::embedded_lyrics(&song.path) {
                let l = lyrics::parse_str(&text);
                if !l.is_empty() {
                    main = Some(l);
                }
            }
        }

        if let Some(mut m) = main {
            if let Some(dir) = &dir {
                let tp = dir.join(format!("{}.tlyric.lrc", stem));
                if let Some(t) = lyrics::load_lrc_file(&tp) {
                    lyrics::merge_translation(&mut m, &t);
                }
            }
            self.lyrics = m;
        }

        let pos_ms = self.pos_ms();
        self.lyric_index = self.current_lyric_index(pos_ms);
    }

    fn pos_ms(&self) -> u64 {
        ((self.position * 1000.0) as i64 + self.cfg.lyric_offset_ms).max(0) as u64
    }

    fn current_lyric_index(&self, pos_ms: u64) -> Option<usize> {
        if self.lyrics.is_empty() {
            return None;
        }
        let mut lo = 0usize;
        let mut hi = self.lyrics.len();
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.lyrics[mid].time() <= pos_ms {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Some(lo.saturating_sub(1))
    }

    fn download_current(&mut self) {
        let Some(idx) = self.current else {
            self.status = "还没有选中歌曲。".to_string();
            return;
        };
        let song = self.songs[idx].clone();
        self.status = format!("正在搜索歌词：{}", song.display());
        match lyrics_online::download_for_song(&song, &self.cfg.source_order) {
            Ok(Some((path, m))) => {
                self.status = format!(
                    "已保存（{}，匹配 {} 分：{} - {}）→ {}",
                    m.source_label,
                    m.song.score,
                    m.song.name,
                    m.song.artist(),
                    path.file_name().and_then(|s| s.to_str()).unwrap_or("")
                );
                self.load_lyrics_for(&song);
            }
            Ok(None) => {
                self.status = format!(
                    "未找到足够可信的歌词（阈值 {} 分）：{}",
                    lyrics_online::MIN_SCORE,
                    song.display()
                )
            }
            Err(e) => self.status = format!("下载失败：{}", e),
        }
    }

    fn download_all(&mut self) {
        if self.dl_rx.is_some() {
            self.status = "批量下载进行中…".to_string();
            return;
        }
        if self.songs.is_empty() {
            return;
        }
        let songs = self.songs.clone();
        let order = self.cfg.source_order.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            lyrics_online::download_missing(&songs, &order, |i, total, msg| {
                let _ = tx.send(format!("[{}/{}] {}", i, total, msg));
            });
            let _ = tx.send("批量下载完成。".to_string());
        });
        self.dl_rx = Some(rx);
        self.status = "开始批量下载歌词…".to_string();
    }

    fn poll_download(&mut self) {
        let mut msgs = Vec::new();
        let mut done = false;
        if let Some(rx) = &self.dl_rx {
            loop {
                match rx.try_recv() {
                    Ok(m) => msgs.push(m),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
        }
        if let Some(last) = msgs.pop() {
            self.status = last;
        }
        if done {
            self.dl_rx = None;
            if let Some(i) = self.current {
                let s = self.songs[i].clone();
                self.load_lyrics_for(&s);
            }
        }
    }

    // ---------------- 界面 ----------------

    fn draw_top(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top")
            .frame(
                egui::Frame::NONE
                    .fill(crate::theme::PANEL)
                    .inner_margin(egui::Margin::symmetric(14, 11))
                    .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_gray(42))),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("♫")
                            .size(19.0)
                            .color(crate::theme::MINT),
                    );
                    ui.label(
                        egui::RichText::new("音乐文件夹")
                            .color(crate::theme::TEXT_DIM),
                    );
                    let resp = ui.add_sized(
                        [420.0, 26.0],
                        egui::TextEdit::singleline(&mut self.folder_input)
                            .hint_text("输入或粘贴文件夹路径"),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

                    let picking = self.pick_rx.is_some();
                    if ui
                        .add_enabled(!picking, egui::Button::new("浏览…"))
                        .on_hover_text("调用系统自带的文件夹选择器")
                        .clicked()
                    {
                        self.start_pick_folder();
                        ui.ctx().request_repaint();
                    }
                    if ui
                        .add(egui::Button::new("导入").fill(crate::theme::MINT_DIM))
                        .clicked()
                        || enter
                    {
                        let p = normalize_input_path(&self.folder_input);
                        self.folder_input = p.to_string_lossy().into_owned();
                        self.import_folder(p);
                    }
                    let scanning = self.scan_rx.is_some();
                    if ui
                        .add_enabled(!scanning, egui::Button::new("重新扫描"))
                        .clicked()
                    {
                        self.start_scan("正在重新扫描…");
                    }
                    let downloading = self.dl_rx.is_some();
                    if ui
                        .add_enabled(!downloading, egui::Button::new("批量下载歌词"))
                        .clicked()
                    {
                        self.download_all();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(egui::Button::new("⚙ 设置").fill(crate::theme::MINT_DIM))
                            .clicked()
                        {
                            self.show_settings = !self.show_settings;
                        }
                    });
                });
            });
    }

    fn draw_song_list(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("songs")
            .resizable(true)
            .default_width(340.0)
            .frame(
                egui::Frame::NONE
                    .fill(crate::theme::PANEL)
                    .inner_margin(egui::Margin::symmetric(10, 12))
                    .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_gray(42))),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("♫ 曲库")
                            .heading()
                            .color(crate::theme::TEXT),
                    );
                    ui.label(
                        egui::RichText::new(format!("{} 首", self.songs.len()))
                            .size(13.0)
                            .color(crate::theme::MINT),
                    );
                    if self.cfg.shuffle {
                        ui.label(
                            egui::RichText::new("已打乱")
                                .size(12.0)
                                .color(crate::theme::TEXT_DIM),
                        );
                    }
                });
                ui.separator();
                let mut clicked = None;
                let mut new_scroll_song = None;
                let scrolled_song = self.last_scrolled_song;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.songs.is_empty() {
                            ui.label("（空）导入一个音乐文件夹后，这里会列出歌曲。");
                        }
                        for (i, s) in self.songs.iter().enumerate() {
                            let selected = self.current == Some(i);
                            let mut text = format!("{:>3}. {}", i + 1, s.display());
                            if s.has_lyric_file() {
                                text.push_str("  ♪");
                            }
                            let resp = ui.selectable_label(selected, text);
                            if resp.clicked() {
                                clicked = Some(i);
                            }
                            // 正在播放的曲目滚到可见处；只在 current 变化时触发一次，
                            // 不打断用户自己拖动滚动条（和歌词区同一套思路）
                            if selected && scrolled_song != Some(i) {
                                resp.scroll_to_me(Some(egui::Align::Center));
                                new_scroll_song = Some(i);
                            }
                            resp.on_hover_text(s.path.to_string_lossy().to_string());
                        }
                    });
                if let Some(i) = new_scroll_song {
                    self.last_scrolled_song = Some(i);
                }
                if let Some(i) = clicked {
                    self.play_index(i);
                }
            });
    }

    fn draw_center(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(crate::theme::BG)
                    .inner_margin(8.0),
            )
            .show(ctx, |ui| {
            let (title, artist) = match self.current {
                Some(i) => (
                    self.songs[i].title.clone(),
                    self.songs[i].artist.clone(),
                ),
                None => ("未播放".to_string(), String::new()),
            };

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(&title)
                        .heading()
                        .color(crate::theme::TEXT),
                );
                if !artist.is_empty() {
                    ui.label(
                        egui::RichText::new(&artist)
                            .size(16.0)
                            .color(crate::theme::MINT),
                    );
                }
            });
            ui.add_space(14.0);

            // 进度条
            let dur = self.duration.max(0.0);
            let mut cur = if self.seeking { self.seek_value } else { self.position };
            ui.horizontal(|ui| {
                ui.label(fmt_time(cur));
                // egui 0.32 的 Slider 用 spacing.slider_width 分配宽度，add_sized 会被忽略；
                // 这里临时把 slider_width 设为可用宽度，进度条就会跟着窗口一起拉长。
                let width = (ui.available_width() - 60.0).max(120.0);
                let resp = ui.scope(|ui| {
                    ui.spacing_mut().slider_width = width;
                    ui.add(egui::Slider::new(&mut cur, 0.0..=dur.max(1.0)).show_value(false))
                }).inner;
                if resp.drag_started() {
                    self.seeking = true;
                }
                if self.seeking {
                    self.seek_value = cur;
                }
                if resp.drag_stopped() {
                    self.seeking = false;
                    if let Some(m) = &self.mpv {
                        m.seek_abs(self.seek_value);
                    }
                }
                ui.label(fmt_time(dur));
            });

            ui.add_space(6.0);

            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(egui::Button::new("⏮").min_size(egui::vec2(38.0, 32.0)))
                    .on_hover_text("上一首")
                    .clicked()
                {
                    self.prev();
                }
                let play = if self.playing { "⏸" } else { "▶" };
                if ui
                    .add(
                        egui::Button::new(egui::RichText::new(play).size(18.0))
                            .fill(crate::theme::MINT)
                            .min_size(egui::vec2(58.0, 34.0)),
                    )
                    .on_hover_text("播放/暂停")
                    .clicked()
                {
                    self.toggle_play();
                }
                if ui
                    .add(egui::Button::new("⏭").min_size(egui::vec2(38.0, 32.0)))
                    .on_hover_text("下一首")
                    .clicked()
                {
                    self.next();
                }

                if ui
                    .button("🔀 打乱歌单")
                    .on_hover_text("把左侧列表的顺序打乱（不是随机播放，下一首就是列表里的下一首）")
                    .clicked()
                {
                    self.cfg.shuffle = true;
                    self.shuffle_playlist();
                    self.cfg.save();
                }
                if ui
                    .add_enabled(
                        self.original_order.is_some(),
                        egui::Button::new("↩ 原顺序"),
                    )
                    .on_hover_text("恢复到打乱之前的排列")
                    .clicked()
                {
                    self.cfg.shuffle = false;
                    self.restore_order();
                    self.cfg.save();
                }

                let mut vol = self.cfg.volume;
                if ui
                    .add(egui::Slider::new(&mut vol, 0.0..=130.0).text("音量"))
                    .changed()
                {
                    self.cfg.volume = vol;
                    if let Some(m) = &self.mpv {
                        m.set_volume(vol);
                    }
                }

                if ui
                    .selectable_label(self.cfg.lyric.visible, "桌面歌词")
                    .clicked()
                {
                    self.cfg.lyric.visible = !self.cfg.lyric.visible;
                    // 重新显示时窗口是新建的，位置要重新按配置摆一次，否则会跳回左上角
                    #[cfg(not(windows))]
                    {
                        self.lyric_pos_init = false;
                    }
                    #[cfg(windows)]
                    self.overlay.set_visible(self.cfg.lyric.visible);
                    self.cfg.save();
                }
                if ui
                    .button(if self.cfg.lyric.locked {
                        "解锁歌词"
                    } else {
                        "锁定歌词"
                    })
                    .on_hover_text("锁定后歌词窗鼠标穿透，不会挡住别的窗口")
                    .clicked()
                {
                    self.cfg.lyric.locked = !self.cfg.lyric.locked;
                    #[cfg(not(windows))]
                    if let Some(id) = self.lyric_viewport_id() {
                        ctx.send_viewport_cmd_to(
                            id,
                            egui::ViewportCommand::MousePassthrough(self.cfg.lyric.locked),
                        );
                    }
                    #[cfg(windows)]
                    self.overlay.set_locked(self.cfg.lyric.locked);
                    self.cfg.save();
                }
                if ui.button("下载歌词").clicked() {
                    self.download_current();
                }
            });

            ui.add_space(6.0);
            ui.separator();

            ui.horizontal(|ui| {
                ui.label("歌词偏移：");
                if ui.button("-0.3s").clicked() {
                    self.cfg.lyric_offset_ms -= 300;
                    self.cfg.save();
                }
                ui.label(format!("{} ms", self.cfg.lyric_offset_ms));
                if ui.button("+0.3s").clicked() {
                    self.cfg.lyric_offset_ms += 300;
                    self.cfg.save();
                }
                if let Some(g) = self.applied_gain {
                    ui.separator();
                    ui.label(format!("响度 {:+.1} dB", g));
                }
                if ui.button("重新加载歌词").clicked() {
                    if let Some(i) = self.current {
                        let s = self.songs[i].clone();
                        self.load_lyrics_for(&s);
                    }
                }
            });

            ui.add_space(8.0);

            let pos_ms = self.pos_ms();
            let active = self.current_lyric_index(pos_ms);
            let base = self.cfg.lyric.font_size;
            let active_sung = c32(self.cfg.lyric.sung);
            let active_unsung = c32(self.cfg.lyric.unsung);
            let trans_color = c32(self.cfg.lyric.translation);

            if self.lyrics.is_empty() {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("♪  暂无歌词")
                        .size(15.0)
                        .color(crate::theme::TEXT_DIM),
                );
                ui.label(
                    egui::RichText::new("点「下载歌词」，或把同名 .lrc 放到音频同目录。")
                        .size(12.0)
                        .color(crate::theme::TEXT_FAINT),
                );
            } else {
                let mut new_scroll: Option<usize> = None;
                let mut scroll = egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .auto_shrink([false, false]);
                if self.last_scrolled.is_none() {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                {
                    let lyrics = &self.lyrics;
                    let last_scrolled = self.last_scrolled;
                    scroll.show(ui, |ui| {
                        for (i, line) in lyrics.iter().enumerate() {
                            let is_active = Some(i) == active;
                            let text = line.text();
                            let resp = if is_active {
                                let end = lyrics
                                    .get(i + 1)
                                    .map(|l| l.time())
                                    .unwrap_or_else(|| line.time() + 5000);
                                let frac = line.sung_fraction(pos_ms, end);
                                ui.label(styled_job(
                                    &text,
                                    frac,
                                    base * 0.66,
                                    active_sung,
                                    active_unsung,
                                ))
                            } else {
                                ui.label(
                                    egui::RichText::new(text)
                                        .size(base * 0.42)
                                        .color(egui::Color32::from_gray(150)),
                                )
                            };
                            // 当前行滚到中间
                            if is_active && last_scrolled != Some(i) {
                                resp.scroll_to_me(Some(egui::Align::Center));
                                new_scroll = Some(i);
                            }
                            if let Some(t) = line.translation() {
                                ui.label(
                                    egui::RichText::new(format!("　{}", t))
                                        .size(base * 0.34)
                                        .color(trans_color),
                                );
                            }
                        }
                    });
                }
                if let Some(i) = new_scroll {
                    self.last_scrolled = Some(i);
                }
            }
        });
    }

    fn draw_settings(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let mut open = self.show_settings;
        egui::Window::new(egui::RichText::new("⚙  设置").color(crate::theme::TEXT).heading())
            .open(&mut open)
            .default_width(520.0)
            .resizable(true)
            .show(ctx, |ui| {
                // 顶部标签栏：选项太多，分页放，一页一屏看得完
                ui.add_space(2.0);
                egui::Grid::new("settings_tabs")
                    .num_columns(4)
                    .spacing([4.0, 0.0])
                    .show(ui, |ui| {
                        ui.selectable_value(&mut self.settings_tab, SettingsTab::Lyrics, "歌词");
                        ui.selectable_value(&mut self.settings_tab, SettingsTab::Audio, "音效");
                        ui.selectable_value(&mut self.settings_tab, SettingsTab::Hotkey, "热键");
                        ui.selectable_value(&mut self.settings_tab, SettingsTab::Library, "曲库与数据");
                        ui.end_row();
                    });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(6.0);

                match self.settings_tab {
                    SettingsTab::Lyrics => self.settings_lyrics(ui),
                    SettingsTab::Audio => self.settings_audio(ui),
                    SettingsTab::Hotkey => self.settings_hotkey(ui, ctx),
                    SettingsTab::Library => self.settings_library(ui),
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new("保存设置")
                                .fill(crate::theme::MINT_DIM)
                                .min_size(egui::vec2(100.0, 30.0)),
                        )
                        .clicked()
                    {
                        self.cfg.save();
                        self.status = "设置已保存。".to_string();
                    }
                });
            });
        self.show_settings = open;
    }

    // ---------------- 设置页：歌词 ----------------
    fn settings_lyrics(&mut self, ui: &mut egui::Ui) {
        ui.heading("歌词外观");
        {
            let lw = &mut self.cfg.lyric;
            ui.add(
                egui::Slider::new(&mut lw.font_size, 16.0..=72.0)
                    .text("字号")
                    .suffix(" px"),
            );
            ui.horizontal(|ui| {
                ui.label("已唱颜色");
                let mut c = lw.sung;
                if ui.color_edit_button_srgb(&mut c).changed() {
                    lw.sung = c;
                }
                ui.label("未唱颜色");
                let mut c = lw.unsung;
                if ui.color_edit_button_srgb(&mut c).changed() {
                    lw.unsung = c;
                }
            });
            ui.horizontal(|ui| {
                ui.label("翻译颜色");
                let mut c = lw.translation;
                if ui.color_edit_button_srgb(&mut c).changed() {
                    lw.translation = c;
                }
            });
            let mut alpha_pct = lw.background_alpha as f32 / 255.0 * 100.0;
            if ui
                .add(
                    egui::Slider::new(&mut alpha_pct, 0.0..=100.0)
                        .text("歌词窗背景")
                        .suffix(" %"),
                )
                .changed()
            {
                lw.background_alpha = (alpha_pct / 100.0 * 255.0).round() as u8;
            }
            ui.checkbox(&mut lw.show_translation, "显示翻译");
            ui.checkbox(&mut lw.show_next, "显示下一句");
            ui.add(
                egui::Slider::new(&mut lw.width, 320.0..=2400.0)
                    .text("歌词窗宽度")
                    .suffix(" px"),
            );
            ui.add(
                egui::Slider::new(&mut lw.height, 70.0..=500.0)
                    .text("歌词窗高度")
                    .suffix(" px"),
            );
        }

        ui.separator();
        ui.heading("歌词源顺序");
        ui.label(
            egui::RichText::new("按顺序尝试，命中高分的源就直接用；分数不够再往下找。")
                .size(12.0)
                .color(egui::Color32::from_gray(150)),
        );
        let mut swap: Option<(usize, usize)> = None;
        let len = self.cfg.source_order.len();
        for i in 0..len {
            let id = self.cfg.source_order[i].clone();
            ui.horizontal(|ui| {
                ui.label(format!("{}. {}", i + 1, lyrics_online::source_label(&id)));
                if i > 0 && ui.small_button("↑").clicked() {
                    swap = Some((i, i - 1));
                }
                if i + 1 < len && ui.small_button("↓").clicked() {
                    swap = Some((i, i + 1));
                }
            });
        }
        if let Some((a, b)) = swap {
            self.cfg.source_order.swap(a, b);
            self.cfg.save();
        }
    }

    // ---------------- 设置页：音效（等响度） ----------------
    fn settings_audio(&mut self, ui: &mut egui::Ui) {
        ui.heading("等响度（ReplayGain）");
        ui.label(
            egui::RichText::new(
                "把每首歌的响度拉到同一水平。先看文件里的 ReplayGain 标签，没有就本地测：\
                解码 → K 加权（38Hz 高通 + 1.5kHz +4dB 高架）→ 400ms 窗口 RMS → \
                95 分位 → 目标响度 − 实测。默认只衰减不放大（上限 −1 dBFS），要抬音量得手动允许。",
            )
            .size(12.0)
            .color(egui::Color32::from_gray(150)),
        );
        let mut loud_changed = false;
        {
            let lc = &mut self.cfg.loudness;
            loud_changed |= ui.checkbox(&mut lc.enabled, "启用等响度").changed();
            loud_changed |= ui
                .add(
                    egui::Slider::new(&mut lc.target_db, -26.0..=-12.0)
                        .text("目标响度")
                        .suffix(" dBFS"),
                )
                .changed();
            loud_changed |= ui
                .add(
                    egui::Slider::new(&mut lc.preamp_db, -12.0..=12.0)
                        .text("预增益")
                        .suffix(" dB"),
                )
                .changed();
            loud_changed |= ui
                .add(
                    egui::Slider::new(&mut lc.missing_gain_db, -12.0..=12.0)
                        .text("无数据时的缺省增益")
                        .suffix(" dB"),
                )
                .changed();
            loud_changed |= ui
                .checkbox(&mut lc.peak_protection, "峰值保护（用测量峰值限制增益，避免削波）")
                .changed();
            loud_changed |= ui
                .checkbox(
                    &mut lc.allow_boost,
                    "允许正向放大（关闭时只衰减，保留 1 dB 余量）",
                )
                .on_hover_text(
                    "关闭（推荐）：mp3gain 式只压不抬。安静的歌不会被抬到底噪、也不会削波，\
                     整体再留 1 dB 余量给 EQ 和系统混音。\n\
                     打开：完整 ReplayGain 对齐，安静曲目抬到目标响度，但底噪同步变大，\
                     峰值数据不准时会削波。",
                )
                .changed();
            loud_changed |= ui
                .checkbox(&mut lc.auto_analyze, "没有标签时自动现场测量（播放时后台跑）")
                .changed();
            loud_changed |= ui.checkbox(&mut lc.album_mode, "优先使用专辑增益").changed();
            loud_changed |= ui
                .add(
                    egui::Slider::new(&mut lc.max_analyze_sec, 15..=300)
                        .text("每首最多解码")
                        .suffix(" 秒"),
                )
                .changed();
        }
        ui.horizontal(|ui| {
            let running = self.loud_rx.is_some();
            if ui
                .add_enabled(!running && !self.songs.is_empty(), egui::Button::new("扫描全库响度"))
                .on_hover_text("只测还没测过的，边测边存，可以随时关掉下次接着测")
                .clicked()
            {
                self.start_loud_scan();
            }
            if ui
                .add_enabled(!running && !self.loud_store.is_empty(), egui::Button::new("清除测量结果"))
                .clicked()
            {
                self.loud_store.items.clear();
                self.loud_store.save();
                self.status = "已清除响度测量结果。".to_string();
                if let Some(i) = self.current {
                    let s = self.songs[i].clone();
                    self.apply_gain(&s);
                }
            }
            ui.label(format!("已测 {} 首", self.loud_store.len()));
            if let Some(g) = self.applied_gain {
                ui.label(format!("当前：{:+.1} dB", g));
            }
        });
        if loud_changed {
            self.cfg.save();
            if let Some(i) = self.current {
                let s = self.songs[i].clone();
                self.apply_gain(&s);
            }
        }
    }

    // ---------------- 设置页：全局热键 ----------------
    fn settings_hotkey(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("全局热键");
        ui.label(
            egui::RichText::new(
                "↑ 音量加，↓ 音量减，← 上一首，→ 下一首，Esc 退出程序。\
                 Linux/X11 用 XGrabKey 注册，Windows 用独立消息泵 + RegisterHotKey，\
                 窗口不在前台也生效。\
                 注意：运行期间这些键会被本程序独占，其他程序收不到；\
                 不需要时请关掉（关掉后仅在窗口内可用）。",
            )
            .size(12.0)
            .color(egui::Color32::from_gray(150)),
        );
        let mut hk_on = self.cfg.hotkey_enabled;
        if ui.checkbox(&mut hk_on, "启用全局热键（方向键 + Esc）").changed() {
            self.cfg.hotkey_enabled = hk_on;
            self.hotkeys = crate::hotkeys::Hotkeys::install(ctx, hk_on);
            self.cfg.save();
        }
        if ui
            .add(
                egui::Slider::new(&mut self.cfg.hotkey_volume_step, 1.0..=20.0)
                    .text("每次调整")
                    .suffix(" %"),
            )
            .changed()
        {
            self.cfg.save();
        }
        ui.label(
            egui::RichText::new(format!(
                "状态：{}｜当前音量 {:.0}%",
                self.hotkeys.status, self.cfg.volume
            ))
            .size(12.0)
            .color(egui::Color32::from_gray(170)),
        );
    }

    // ---------------- 设置页：曲库与数据 ----------------
    fn settings_library(&mut self, ui: &mut egui::Ui) {
        ui.heading("曲库缓存");
        if ui
            .checkbox(
                &mut self.cfg.rescan_on_start,
                "启动时后台增量刷新曲库（列表会先用上次的缓存秒开）",
            )
            .changed()
        {
            self.cfg.save();
        }
        ui.label(
            egui::RichText::new(format!(
                "曲库缓存：{} 首｜改文件夹或增删歌曲后会自动更新",
                self.songs.len()
            ))
            .size(11.0)
            .color(egui::Color32::from_gray(140)),
        );

        ui.separator();
        ui.heading("清除本程序数据");
        ui.label(
            egui::RichText::new(
                "换过电脑、删过旧版本，或怎么选文件夹都读不到歌时，用这里把本程序\
                 保存的配置、曲库缓存、响度测量和旧版残留全部清空，恢复到首次安装状态。\
                 只会删除本程序自己的数据目录，不会删除你的音乐和歌词文件。",
            )
            .size(12.0)
            .color(egui::Color32::from_gray(150)),
        );
        // 展示将要删除的实际路径，让用户心里有数
        let existing = crate::cleanup::existing_data_dirs();
        if existing.is_empty() {
            ui.label(
                egui::RichText::new("（当前没有可清除的程序数据）")
                    .size(11.0)
                    .color(egui::Color32::from_gray(130)),
            );
        } else {
            for p in &existing {
                ui.label(
                    egui::RichText::new(format!("  · {}", p.display()))
                        .size(11.0)
                        .color(egui::Color32::from_gray(160)),
                );
            }
        }
        if !self.confirm_purge {
            if ui
                .button("清除本程序的所有数据与缓存…")
                .on_hover_text("删除配置/缓存/旧版残留；不会删除音乐文件")
                .clicked()
            {
                self.confirm_purge = true;
            }
        } else {
            ui.horizontal(|ui| {
                ui.colored_label(
                    egui::Color32::from_rgb(255, 170, 90),
                    "确定清除？此操作不可撤销。",
                );
                if ui.button("确认清除").clicked() {
                    self.purge_everything();
                }
                if ui.button("取消").clicked() {
                    self.confirm_purge = false;
                }
            });
        }
    }

    fn draw_status(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::NONE
                    .fill(crate::theme::BG)
                    .inner_margin(egui::Margin::symmetric(14, 7))
                    .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_gray(36))),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(&self.status)
                            .size(12.0)
                            .color(crate::theme::TEXT_DIM),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(err) = &self.mpv_err {
                            ui.colored_label(egui::Color32::LIGHT_RED, err.as_str());
                        } else {
                            ui.label(
                                egui::RichText::new("libmpv ✓")
                                    .size(12.0)
                                    .color(crate::theme::MINT_DIM),
                            );
                        }
                    });
                });
            });
    }

    /// 内置目录浏览器：系统没有 zenity/kdialog 时的兜底，纯 egui 实现、零外部依赖
    fn draw_browser(&mut self, ctx: &egui::Context) {
        let Some(mut b) = self.browser.take() else {
            return;
        };
        let mut open = true;
        let mut cancelled = false;
        let mut nav: Option<PathBuf> = None;
        let mut chosen: Option<PathBuf> = None;

        egui::Window::new(
            egui::RichText::new("📁  选择音乐文件夹")
                .color(crate::theme::TEXT)
                .heading(),
        )
            .collapsible(false)
            .resizable(true)
            .default_size([540.0, 440.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("⬆ 上级").clicked() {
                        if let Some(p) = b.dir.parent() {
                            nav = Some(p.to_path_buf());
                        }
                    }
                    ui.label(
                        egui::RichText::new(b.dir.to_string_lossy().to_string())
                            .monospace()
                            .size(12.0),
                    );
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(e) = &b.err {
                            ui.colored_label(egui::Color32::LIGHT_RED, e);
                        }
                        if b.entries.is_empty() && b.err.is_none() {
                            ui.label("（没有子文件夹）");
                        }
                        for e in &b.entries {
                            let name = e
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            if ui.selectable_label(false, format!("📁 {}", name)).clicked() {
                                nav = Some(e.clone());
                            }
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("选择此文件夹").clicked() {
                        chosen = Some(b.dir.clone());
                    }
                    if ui.button("取消").clicked() {
                        cancelled = true;
                    }
                });
            });

        if let Some(p) = nav {
            b.goto(p);
        }
        let picked = chosen.is_some();
        if let Some(p) = chosen {
            self.folder_input = p.to_string_lossy().into_owned();
            self.import_folder(p);
        }
        let keep = open && !cancelled && !picked;
        if keep {
            self.browser = Some(b);
        }
    }

    #[cfg(not(windows))]
    fn lyric_viewport_id(&self) -> Option<egui::ViewportId> {
        if self.cfg.lyric.visible {
            Some(egui::ViewportId::from_hash_of(LYRIC_WINDOW_TITLE))
        } else {
            None
        }
    }

    fn draw_lyric_window(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        {
            let _ = ctx;
            self.update_native_lyric();
        }
        #[cfg(not(windows))]
        self.draw_lyric_viewport(ctx);
    }

    /// Windows 版：把当前画面推给分层窗口线程
    #[cfg(windows)]
    fn update_native_lyric(&mut self) {
        // 拖动结束后窗口线程会回报新位置
        if let Some((x, y)) = self.overlay.take_moved() {
            let (fx, fy) = (x as f32, y as f32);
            if (self.cfg.lyric.x - fx).abs() > 0.5 || (self.cfg.lyric.y - fy).abs() > 0.5 {
                self.cfg.lyric.x = fx;
                self.cfg.lyric.y = fy;
                self.cfg.save();
            }
        }
        self.overlay.set_locked(self.cfg.lyric.locked);
        self.overlay.set_visible(self.cfg.lyric.visible);
        if !self.cfg.lyric.visible {
            return;
        }

        let pos_ms = self.pos_ms();
        let lw = &self.cfg.lyric;
        let mut lines: Vec<crate::lyric_win32::Line> = Vec::new();
        let mut start = 0u64;
        let mut end = 0u64;

        match self.current_lyric_index(pos_ms) {
            Some(idx) => {
                let line = &self.lyrics[idx];
                start = line.time();
                end = self
                    .lyrics
                    .get(idx + 1)
                    .map(|l| l.time())
                    .unwrap_or(start + 5000);
                lines.push(crate::lyric_win32::Line {
                    text: line.text().to_string(),
                    size: lw.font_size,
                    color: lw.unsung,
                    sung: Some((lw.sung, line.sung_fraction(pos_ms, end) as f32)),
                });
                if lw.show_translation {
                    if let Some(t) = line.translation() {
                        lines.push(crate::lyric_win32::Line {
                            text: t.to_string(),
                            size: lw.font_size * 0.5,
                            color: lw.translation,
                            sung: None,
                        });
                    }
                }
                if lw.show_next {
                    if let Some(n) = self.lyrics.get(idx + 1) {
                        lines.push(crate::lyric_win32::Line {
                            text: n.text().to_string(),
                            size: lw.font_size * 0.62,
                            color: [
                                (lw.unsung[0] as f32 * 0.55) as u8,
                                (lw.unsung[1] as f32 * 0.55) as u8,
                                (lw.unsung[2] as f32 * 0.55) as u8,
                            ],
                            sung: None,
                        });
                    }
                }
            }
            None => {
                let title = self
                    .current
                    .and_then(|i| self.songs.get(i))
                    .map(|s| format!("♪ {}", s.title))
                    .unwrap_or_else(|| "♪ hwplayer".to_string());
                lines.push(crate::lyric_win32::Line {
                    text: title,
                    size: lw.font_size,
                    color: lw.unsung,
                    sung: None,
                });
            }
        }

        self.overlay.push(crate::lyric_win32::Paint {
            lines,
            width: lw.width,
            height: lw.height,
            bg_alpha: lw.background_alpha,
            pos_ms,
            playing: self.playing,
            line_start_ms: start,
            line_end_ms: end,
        });
    }

    /// 其它平台：仍用 egui 子 viewport（依赖 GL 帧缓冲 alpha）
    #[cfg(not(windows))]
    fn draw_lyric_viewport(&mut self, ctx: &egui::Context) {
        if !self.cfg.lyric.visible {
            return;
        }

        let pos_ms = self.pos_ms();
        let (cur, frac, trans, next) = match self.current_lyric_index(pos_ms) {
            Some(idx) => {
                let line = &self.lyrics[idx];
                let end = self
                    .lyrics
                    .get(idx + 1)
                    .map(|l| l.time())
                    .unwrap_or_else(|| line.time() + 5000);
                (
                    line.text(),
                    line.sung_fraction(pos_ms, end),
                    line.translation().map(|s| s.to_string()),
                    self.lyrics
                        .get(idx + 1)
                        .map(|l| l.text())
                        .unwrap_or_default(),
                )
            }
            None => {
                let fallback = self
                    .current
                    .and_then(|i| self.songs.get(i))
                    .map(|s| format!("♪ {}", s.title))
                    .unwrap_or_else(|| "♪ hwplayer".to_string());
                (fallback, 0.0, None, String::new())
            }
        };

        let lw = self.cfg.lyric.clone();
        let id = egui::ViewportId::from_hash_of(LYRIC_WINDOW_TITLE);

        let mut builder = egui::ViewportBuilder::default()
            .with_title(LYRIC_WINDOW_TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_resizable(true)
            .with_mouse_passthrough(lw.locked)
            .with_inner_size([lw.width, lw.height]);
        // 位置只在首帧设置：之后交给系统拖动，避免每帧回写导致"拖不动/不跟手"
        if !self.lyric_pos_init {
            builder = builder.with_position([lw.x, lw.y]);
        }

        let sung = c32(lw.sung);
        let unsung = c32(lw.unsung);
        let tr = c32(lw.translation);
        let bg = egui::Color32::from_rgba_unmultiplied(0, 0, 0, lw.background_alpha);
        let fs = lw.font_size;

        let mut want_drag = false;
        let mut lock_clicked = false;
        let mut hide_clicked = false;
        let mut pos_after_drag: Option<egui::Pos2> = None;

        ctx.show_viewport_immediate(id, builder, |ctx, _class| {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::NONE
                        .fill(bg)
                        .inner_margin(egui::Margin::same(8)),
                )
                .show(ctx, |ui| {
                    let resp = ui.interact(
                        ui.max_rect(),
                        egui::Id::new("lyric_drag_area"),
                        if lw.locked {
                            egui::Sense::hover()
                        } else {
                            egui::Sense::click_and_drag()
                        },
                    );
                    // 按下即交给系统拖动（winit 的 drag_window），比每帧算增量跟手得多
                    if !lw.locked && resp.is_pointer_button_down_on() {
                        if ctx.input(|i| i.pointer.any_pressed()) {
                            want_drag = true;
                        }
                    }

                    ui.vertical_centered(|ui| {
                        ui.add_space(2.0);
                        ui.label(styled_job(&cur, frac, fs, sung, unsung));
                        if lw.show_translation {
                            if let Some(t) = &trans {
                                ui.label(egui::RichText::new(t).size(fs * 0.5).color(tr));
                            }
                        }
                        if lw.show_next && !next.is_empty() {
                            ui.label(
                                egui::RichText::new(&next)
                                    .size(fs * 0.62)
                                    .color(unsung.gamma_multiply(0.55)),
                            );
                        }
                    });

                    if !lw.locked {
                        ui.horizontal(|ui| {
                            if ui
                                .small_button("🔒")
                                .on_hover_text("锁定（鼠标穿透）")
                                .clicked()
                            {
                                lock_clicked = true;
                            }
                            if ui.small_button("✕").on_hover_text("隐藏歌词").clicked() {
                                hide_clicked = true;
                            }
                        });
                    }
                });

            // 拖动结束后把真实位置读回来存进配置
            if let Some(rect) = ctx.input(|i| i.viewport().outer_rect) {
                pos_after_drag = Some(rect.min);
            }
        });

        if !self.lyric_pos_init {
            self.lyric_pos_init = true;
        }
        if want_drag {
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::StartDrag);
        }
        if let Some(p) = pos_after_drag {
            if (self.cfg.lyric.x - p.x).abs() > 0.5 || (self.cfg.lyric.y - p.y).abs() > 0.5 {
                self.cfg.lyric.x = p.x;
                self.cfg.lyric.y = p.y;
                self.cfg.save();
            }
        }
        if lock_clicked {
            self.cfg.lyric.locked = true;
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::MousePassthrough(true));
            self.cfg.save();
        }
        if hide_clicked {
            self.cfg.lyric.visible = false;
            self.cfg.save();
        }
    }

    /// 主窗口透明后必须自己铺一层不透明底，否则会漏出桌面（仅非 Windows：那边歌词窗
    /// 已经换成独立的分层窗口，主窗口不再需要开透明）
    #[cfg(not(windows))]
    fn draw_backdrop(&self, ctx: &egui::Context) {
        let rect = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::background());
        painter.rect_filled(rect, 0.0, ctx.style().visuals.panel_fill);
    }
}

impl eframe::App for App {
    /// 主窗口开了透明（为了给桌面歌词窗提供 alpha 通道），所以这里清成全透明，
    /// 主窗口由各 panel 自己填不透明背景。
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        #[cfg(not(windows))]
        {
            let _ = visuals;
            [0.0, 0.0, 0.0, 0.0]
        }
        #[cfg(windows)]
        visuals.window_fill.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_hotkeys(ctx);
        #[cfg(windows)]
        self.taskbar.install(ctx);
        self.poll_mpv();
        #[cfg(windows)]
        {
            self.taskbar.set_playing(self.playing);
            for a in self.taskbar.drain() {
                match a {
                    crate::taskbar_win32::Action::Prev => self.prev(),
                    crate::taskbar_win32::Action::TogglePlay => self.toggle_play(),
                    crate::taskbar_win32::Action::Next => self.next(),
                }
            }
        }
        self.remember_progress();
        self.poll_download();
        self.poll_loudness();
        self.poll_scan();
        self.poll_pick_folder(ctx);

        // 支持把文件夹直接拖进窗口：与「浏览…」等价，走系统拖放
        if self.browser.is_none() && self.pick_rx.is_none() {
            let dropped: Option<PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .find(|p| p.is_dir())
            });
            if let Some(p) = dropped {
                self.folder_input = p.to_string_lossy().into_owned();
                self.import_folder(p);
            }
        }

        self.lyric_index = self.current_lyric_index(self.pos_ms());

        #[cfg(not(windows))]
        self.draw_backdrop(ctx);
        #[cfg(windows)]
        if !self.overlay_started {
            self.overlay.spawn();
            self.overlay_started = true;
        }
        self.draw_top(ctx);
        self.draw_status(ctx);
        self.draw_song_list(ctx);
        self.draw_center(ctx);
        self.draw_settings(ctx);
        self.draw_browser(ctx);
        self.draw_lyric_window(ctx);

        // 播放中把重绘提到 20fps：桌面歌词窗靠插值走逐字高亮，
        // 但换行、进度、状态还是要靠这里推
        let ms = if self.playing { 50 } else { 100 };
        ctx.request_repaint_after(Duration::from_millis(ms));
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        if let Some(i) = self.current {
            if let Some(song) = self.songs.get(i) {
                self.cfg.last_playing = Some(song.path.to_string_lossy().into_owned());
                self.cfg.last_position = self.position.max(0.0);
            }
        }
        self.cfg.save();
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(i) = self.current {
            if let Some(song) = self.songs.get(i) {
                self.cfg.last_playing = Some(song.path.to_string_lossy().into_owned());
                self.cfg.last_position = self.position.max(0.0);
            }
        }
        self.cfg.save();
    }
}

// ---------------- 工具函数 ----------------

fn c32(c: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(c[0], c[1], c[2])
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{:02}:{:02}", s / 60, s % 60)
}

fn sort_songs(v: &mut [Song]) {
    v.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then(a.artist.cmp(&b.artist))
    });
}

/// 生成「已唱部分高亮 + 未唱部分」的富文本
fn styled_job(
    text: &str,
    frac: f64,
    size: f32,
    sung: egui::Color32,
    unsung: egui::Color32,
) -> egui::text::LayoutJob {
    let chars: Vec<char> = text.chars().collect();
    let n = ((chars.len() as f64) * frac.clamp(0.0, 1.0)).round() as usize;
    let a: String = chars[..n].iter().collect();
    let b: String = chars[n..].iter().collect();
    let font = egui::FontId::new(size, egui::FontFamily::Proportional);
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &a,
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color: sung,
            ..Default::default()
        },
    );
    job.append(
        &b,
        0.0,
        egui::TextFormat {
            font_id: font,
            color: unsung,
            ..Default::default()
        },
    );
    job
}

fn shuffle<T>(v: &mut [T]) {
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15)
        | 1;
    for i in (1..v.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let j = (seed as usize) % (i + 1);
        v.swap(i, j);
    }
}

// ---------------- 文件夹选择 ----------------

/// 调用系统自带的文件夹选择器。
///
/// Linux 没有跨桌面的统一选择器 API，这里按「系统自带程序」依次尝试：
/// `zenity`(GTK) → `kdialog`(KDE/UKUI) → `yad` → `qarma`。
///
/// 用子进程而不是链接 GTK/Qt：我方 deb/AppImage 把运行时库私有化在
/// `/opt/haiwang-music/lib`，一旦链接 libgtk-3 就得连带打包整套 GTK，
/// 反而与目标机桌面自带的 GTK 冲突。子进程方式零链接依赖、天然隔离。
///
/// `Ok(None)` = 用户主动取消；`Err(msg)` = 系统没有可用选择器（由调用方兜底）。
fn pick_folder() -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        Ok(rfd::FileDialog::new().pick_folder())
    }

    #[cfg(not(windows))]
    {
        use std::process::Command;

        let start = dirs::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".to_string());

        // (程序名, 参数)。统一成 Vec<String> 以兼容 kdialog 的 `--title X` 风格
        let candidates: [(&str, Vec<String>); 4] = [
            (
                "zenity",
                vec![
                    "--file-selection".into(),
                    "--directory".into(),
                    "--title=选择音乐文件夹".into(),
                    format!("--filename={}/", start),
                ],
            ),
            (
                "kdialog",
                vec![
                    "--getexistingdirectory".into(),
                    start.clone(),
                    "--title".into(),
                    "选择音乐文件夹".into(),
                ],
            ),
            (
                "yad",
                vec![
                    "--file".into(),
                    "--directory".into(),
                    "--title=选择音乐文件夹".into(),
                ],
            ),
            (
                "qarma",
                vec![
                    "--file-selection".into(),
                    "--directory".into(),
                    "--title=选择音乐文件夹".into(),
                ],
            ),
        ];

        let mut tried: Vec<String> = Vec::new();
        // 说明：zenity 的参数解析依赖当前 locale。若 locale 不是 UTF-8（如 LANG=C），
        // 中文标题会被判为非法选项并直接退出——这正是"选择器打不开"的隐蔽原因。
        // 因此非 UTF-8 环境下强制给子进程 C.UTF-8（几乎全部发行版内置）。
        let force_utf8 = !locale_is_utf8();
        for (prog, args) in candidates {
            let mut cmd = Command::new(prog);
            cmd.args(&args);
            if force_utf8 {
                cmd.env("LC_ALL", "C.UTF-8");
            }
            match cmd.output() {
                Ok(out) => {
                    if out.status.success() {
                        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        return Ok(if s.is_empty() { None } else { Some(PathBuf::from(s)) });
                    }
                    // zenity / kdialog 约定：退出码 1 = 用户点了取消
                    if out.status.code() == Some(1) {
                        return Ok(None);
                    }
                    tried.push(format!(
                        "{}: {}",
                        prog,
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    tried.push(format!("{}: 未安装", prog));
                }
                Err(e) => tried.push(format!("{}: {}", prog, e)),
            }
        }

        if !tried.is_empty() {
            eprintln!("[pick_folder] 原生选择器均不可用: {}", tried.join(" | "));
        }
        Err(
            "系统未提供文件选择器（zenity/kdialog），已改用内置浏览器；\
             安装 zenity 后可用系统原生对话框。"
                .to_string(),
        )
    }
}

/// 当前 locale 是否为 UTF-8（按 LC_ALL > LC_CTYPE > LANG 的优先级取第一个非空值）
fn locale_is_utf8() -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.trim().is_empty())
        .map(|v| {
            let u = v.to_ascii_uppercase();
            u.contains("UTF-8") || u.contains("UTF8")
        })
        .unwrap_or(false)
}

/// 把输入框里键入/粘贴的内容整理成可用路径：
/// - 去掉首尾空白
/// - 去掉成对包裹的引号（文件管理器「复制路径」常见）
/// - 识别并解码 `file://` URI（从浏览器/文件管理器拖来的形式）
/// - 展开开头的 `~`
fn normalize_input_path(s: &str) -> PathBuf {
    let mut t = s.trim().to_string();

    if t.len() >= 2 {
        let b = t.as_bytes();
        let q = b[0];
        if (q == b'"' || q == b'\'') && b[b.len() - 1] == q {
            t = t[1..t.len() - 1].trim().to_string();
        }
    }

    if let Some(rest) = t.strip_prefix("file://") {
        t = percent_decode(rest);
    }

    if t == "~" {
        if let Some(h) = dirs::home_dir() {
            return h;
        }
    } else if let Some(rest) = t.strip_prefix("~/") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }

    PathBuf::from(t)
}

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex_val(b[i + 1]), hex_val(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
