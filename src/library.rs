use lofty::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use walkdir::WalkDir;

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

/// 把「按 Latin-1 误解码出来的中文」（mojibake，如 GBK 的 "张" 变成 "ÕÅ"）还原成中文。
///
/// lofty 读 ID3v1 / 老式 ID3v2（encoding=0）标签时按 ISO-8859-1 解码：GBK 字节
/// 0xA1..0xFF 会一一映射成 U+00A1..U+00FF。检测这种特征，把码点还原成字节再按
/// GBK 解码；只有解码结果里出现中日韩汉字才采纳，避免误伤法语 café 这类真 Latin-1。
fn fix_mojibake(s: &str) -> String {
    if s.is_empty() || !s.chars().any(|c| ('\u{00a1}'..='\u{00ff}').contains(&c)) {
        return s.to_string();
    }
    let bytes: Vec<u8> = s
        .chars()
        .filter_map(|c| {
            let u = c as u32;
            if u <= 0xff {
                Some(u as u8)
            } else {
                None // 串里已有真正的汉字/其它字符，说明不是纯 mojibake，交给下面的判断
            }
        })
        .collect();
    // 只有原串每个字符都在 Latin-1 范围内才尝试，否则保持原样
    if bytes.len() != s.chars().count() {
        return s.to_string();
    }
    let (fixed, _, _) = encoding_rs::GBK.decode(&bytes);
    let fixed = fixed.into_owned();
    let has_cjk = fixed
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
    if has_cjk {
        fixed
    } else {
        s.to_string()
    }
}

/// 文件名（路径）解码：Linux 下文件名是原始字节，可能是 GBK；用与 .lrc 相同的
/// UTF-8→GBK 回退逻辑。Windows 下文件名本身是 UTF-16，to_string_lossy 不会乱码。
fn os_str_to_string(s: &std::ffi::OsStr) -> String {
    #[cfg(unix)]
    {
        crate::lyrics::decode_bytes(s.as_bytes())
    }
    #[cfg(not(unix))]
    {
        s.to_string_lossy().into_owned()
    }
}

pub const AUDIO_EXTS: &[&str] = &[
    "mp3", "flac", "m4a", "aac", "ogg", "opus", "wav", "wma", "ape", "alac", "dsf", "dff", "aiff",
    "aif", "mka", "webm",
];

/// 文件签名：大小 + 修改时间（unix 秒）。增量扫描时用来判断标签是否需要重读。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FileSig {
    pub size: u64,
    pub mtime: i64,
}

impl FileSig {
    fn of(path: &Path) -> Option<Self> {
        let m = std::fs::metadata(path).ok()?;
        let mtime = m
            .modified()
            .ok()?
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Some(Self {
            size: m.len(),
            mtime,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Song {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    /// 缓存签名：文件没变就跳过 lofty 读标签
    #[serde(default)]
    pub sig: FileSig,
}

impl Song {
    pub fn display(&self) -> String {
        if self.artist.is_empty() {
            self.title.clone()
        } else {
            format!("{} - {}", self.title, self.artist)
        }
    }

    pub fn lrc_path(&self) -> PathBuf {
        self.path.with_extension("lrc")
    }

    pub fn has_lyric_file(&self) -> bool {
        let p = self.lrc_path();
        p.exists() || p.with_extension("LRC").exists()
    }
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            AUDIO_EXTS.contains(&e.as_str())
        })
        .unwrap_or(false)
}

/// 递归扫描文件夹，读取标签。读标签失败时退回文件名。
#[allow(dead_code)]
pub fn scan_folder(root: &Path, out: &mut Vec<Song>) {
    for entry in WalkDir::new(root)
        .follow_links(true)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if !is_audio(path) {
            continue;
        }
        if let Some(song) = read_song(path) {
            out.push(song);
        }
    }
}

/// 增量扫描：文件签名（大小 + mtime）与旧缓存一致的，直接复用旧 Song 的标签，
/// 只有新增或改动过的文件才调用 lofty 读标签。曲库越大、改动越少，提速越明显。
/// 同时会剔除已经从磁盘上删除的文件（不在 found 集合里就不收进结果）。
pub fn scan_folders_incremental(roots: &[PathBuf], old: &[Song]) -> Vec<Song> {
    let old_by_path: HashMap<&Path, &Song> = old.iter().map(|s| (s.path.as_path(), s)).collect();
    let mut out = Vec::new();
    for root in roots {
        for entry in WalkDir::new(root)
            .follow_links(true)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if !is_audio(path) {
                continue;
            }
            match FileSig::of(path) {
                Some(sig) => {
                    if let Some(prev) = old_by_path.get(path) {
                        if prev.sig == sig {
                            // 文件没变，整条元数据复用（连签名一起带上）
                            out.push((*prev).clone());
                            continue;
                        }
                    }
                    if let Some(mut song) = read_song(path) {
                        song.sig = sig;
                        out.push(song);
                    }
                }
                None => {
                    // metadata 拿不到就用 read_song 里现算的签名
                    if let Some(song) = read_song(path) {
                        out.push(song);
                    }
                }
            }
        }
    }
    out
}

/// 按旧顺序重排扫描结果：仍在的歌保持原位，真正新增的歌按标题追加到末尾。
///
/// 这样后台增量扫描不会打乱用户自己打乱过的顺序；删除的歌自然消失。
/// old 为空（首次扫描）时给一个按标题的稳定初始顺序。
pub fn reorder_like(old: &[Song], scanned: Vec<Song>) -> Vec<Song> {
    let by_title = |a: &Song, b: &Song| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then(a.artist.cmp(&b.artist))
    };
    if old.is_empty() {
        let mut v = scanned;
        v.sort_by(by_title);
        return v;
    }
    let mut by_path: HashMap<PathBuf, Song> =
        scanned.into_iter().map(|s| (s.path.clone(), s)).collect();
    let mut out = Vec::with_capacity(by_path.len());
    for o in old {
        if let Some(s) = by_path.remove(&o.path) {
            out.push(s);
        }
    }
    let mut rest: Vec<Song> = by_path.into_values().collect();
    rest.sort_by(by_title);
    out.extend(rest);
    out
}

// ---------------- 播放列表缓存（秒开） ----------------

#[derive(Default, Serialize, Deserialize)]
pub struct LibraryCache {
    #[serde(default)]
    pub version: u32,
    /// 缓存时的文件夹列表；变化了就强制全量重扫
    #[serde(default)]
    pub folders: Vec<PathBuf>,
    #[serde(default)]
    pub songs: Vec<Song>,
}

// v2：标签/文件名乱码修复后，需要强制重扫一次把旧的乱码标签换成正确的
pub const CACHE_VERSION: u32 = 2;

pub fn cache_path() -> PathBuf {
    crate::config::Config::path()
        .parent()
        .map(|p| p.join("library.json"))
        .unwrap_or_else(|| PathBuf::from("library.json"))
}

pub fn load_cache() -> Option<LibraryCache> {
    let s = std::fs::read_to_string(cache_path()).ok()?;
    let c: LibraryCache = serde_json::from_str(&s).ok()?;
    if c.version != CACHE_VERSION {
        return None;
    }
    Some(c)
}

pub fn save_cache(c: &LibraryCache) {
    let p = cache_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(s) = serde_json::to_string(c) {
        // 先写临时文件再 rename，避免中途断电写出半个 JSON 让下次秒开失败
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

pub fn read_song(path: &Path) -> Option<Song> {
    // 文件名可能是 GBK 字节（Linux），不能直接 to_str()，否则中文变"未知"或乱码
    let file_stem = path
        .file_stem()
        .map(os_str_to_string)
        .unwrap_or_else(|| "未知".to_string());

    // 文件名常见形式： "01. 艺术家 - 标题" / "标题 - 艺术家"
    let (mut fn_artist, mut fn_title) = (String::new(), file_stem.clone());
    if let Some((a, t)) = file_stem.split_once(" - ") {
        // 去掉开头的音轨号
        let a = a.trim().trim_start_matches(|c: char| c.is_ascii_digit())
            .trim_start_matches(['.', '-', ' ', '_'])
            .trim();
        fn_artist = a.to_string();
        fn_title = t.trim().to_string();
    }

    let mut title = String::new();
    let mut artist = String::new();
    let mut album = String::new();
    let mut duration_ms = 0u64;

    if let Ok(tagged) = lofty::read_from_path(path) {
        duration_ms = tagged.properties().duration().as_millis() as u64;
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
        if let Some(tag) = tag {
            // lofty 对老标签按 Latin-1 解码，GBK 中文会变 mojibake，这里还原
            title = tag.title().as_deref().map(fix_mojibake).unwrap_or_default();
            artist = tag.artist().as_deref().map(fix_mojibake).unwrap_or_default();
            album = tag.album().as_deref().map(fix_mojibake).unwrap_or_default();
        }
    }

    if title.trim().is_empty() {
        title = if fn_title.trim().is_empty() {
            file_stem
        } else {
            fn_title
        };
    }
    if artist.trim().is_empty() {
        artist = fn_artist;
    }

    Some(Song {
        path: path.to_path_buf(),
        title: title.trim().to_string(),
        artist: artist.trim().to_string(),
        album: album.trim().to_string(),
        duration_ms,
        sig: FileSig::of(path).unwrap_or_default(),
    })
}

/// 读取内嵌歌词（ID3 USLT / Vorbis LYRICS 等）
pub fn embedded_lyrics(path: &Path) -> Option<String> {
    let tagged = lofty::read_from_path(path).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    let text = tag.get_string(ItemKey::Lyrics)?;
    if text.trim().is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_wav() -> Vec<u8> {
        // 44 字节头 + 极少 PCM，够 lofty 解析出时长即可
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36u32 + 8).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&1u16.to_le_bytes()); // mono
        b.extend_from_slice(&8000u32.to_le_bytes());
        b.extend_from_slice(&16000u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&8u32.to_le_bytes());
        b.extend_from_slice(&[0u8; 8]);
        b
    }

    fn song(path: &str, title: &str) -> Song {
        Song {
            path: PathBuf::from(path),
            title: title.into(),
            artist: String::new(),
            album: String::new(),
            duration_ms: 0,
            sig: FileSig::default(),
        }
    }

    #[test]
    fn reorder_like_keeps_user_order_and_appends_new() {
        // 用户打乱后的顺序：c, a, b
        let old = vec![
            song("/m/c.mp3", "C"),
            song("/m/a.mp3", "A"),
            song("/m/b.mp3", "B"),
        ];
        // 扫描结果（walkdir 序）+ 一首新歌 d
        let scanned = vec![
            song("/m/a.mp3", "A"),
            song("/m/b.mp3", "B"),
            song("/m/c.mp3", "C"),
            song("/m/d.mp3", "D"),
        ];
        let out = reorder_like(&old, scanned);
        let paths: Vec<_> = out.iter().map(|s| s.path.to_string_lossy().into_owned()).collect();
        assert_eq!(paths, ["/m/c.mp3", "/m/a.mp3", "/m/b.mp3", "/m/d.mp3"],
                   "旧歌保持用户顺序，新歌 d 追加到末尾");
    }

    #[test]
    fn reorder_like_drops_deleted_songs() {
        let old = vec![song("/m/a.mp3", "A"), song("/m/gone.mp3", "Gone")];
        let scanned = vec![song("/m/a.mp3", "A")];
        let out = reorder_like(&old, scanned);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].path, PathBuf::from("/m/a.mp3"));
    }

    #[test]
    fn mojibake_gbk_chinese_is_repaired() {
        // GBK "张杰" 的字节被当作 Latin-1 解码后的字符串
        let gbk_bytes = encoding_rs::GBK.encode("张杰").0;
        let mojibake: String = gbk_bytes.iter().map(|&b| char::from_u32(b as u32).unwrap()).collect();
        assert_eq!(fix_mojibake(&mojibake), "张杰");
    }

    #[test]
    fn mojibake_leaves_real_latin1_and_clean_utf8_alone() {
        assert_eq!(fix_mojibake("café"), "café"); // 真 Latin-1，解码不出汉字→不动
        assert_eq!(fix_mojibake("周杰伦"), "周杰伦"); // 已是正确 UTF-8→不动
        assert_eq!(fix_mojibake(""), "");
    }

    #[test]
    fn cache_roundtrip_keeps_signatures() {
        let sig = FileSig {
            size: 12345,
            mtime: 1700000000,
        };
        let cache = LibraryCache {
            version: CACHE_VERSION,
            folders: vec![PathBuf::from("/music")],
            songs: vec![Song {
                path: PathBuf::from("/music/a.mp3"),
                title: "A".into(),
                artist: "B".into(),
                album: "C".into(),
                duration_ms: 1000,
                sig,
            }],
        };
        let s = serde_json::to_string(&cache).unwrap();
        let back: LibraryCache = serde_json::from_str(&s).unwrap();
        assert_eq!(back.songs.len(), 1);
        assert_eq!(back.songs[0].sig, sig);
        assert_eq!(back.folders, vec![PathBuf::from("/music")]);
    }

    #[test]
    fn incremental_reuses_unchanged_and_drops_deleted() {
        let dir = std::env::temp_dir().join(format!("hwlib-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let a = dir.join("a.wav");
        std::fs::write(&a, tiny_wav()).unwrap();

        // 第一次扫描：全空缓存 → 收到 a
        let first = scan_folders_incremental(&[dir.clone()], &[]);
        assert_eq!(first.len(), 1, "应扫到 a.wav");
        let sig_a = first[0].sig;
        assert!(sig_a.size > 0, "签名应带文件大小");

        // 第二次：文件没变 → 复用（签名一致，仍只有 a）
        let second = scan_folders_incremental(&[dir.clone()], &first);
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].sig, sig_a);

        // 删掉 a → 再扫应为空（已删除的文件被剔除）
        std::fs::remove_file(&a).unwrap();
        let third = scan_folders_incremental(&[dir.clone()], &second);
        assert!(third.is_empty(), "文件删除后不应再出现在结果里");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
