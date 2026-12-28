<p align="center">
  <img src="icon.png" width="160" alt="海王音乐播放器">
</p>

<h1 align="center">海王音乐播放器</h1>

<p align="center">libmpv + egui 写的桌面音乐播放器 · 纯本地 · Windows 解压即用 · 也可跑在银河麒麟 / Linux</p>

<p align="center"><b>当前版本 0.1.0-14</b> —— Windows 全局热键 / 深色主题 / 任务栏按钮 / EXE 图标 / 配色修复</p>

---

从 [BYD-AplayerFoliaMix](https://github.com/744733778/BYD-AplayerFoliaMix) 提炼的最小桌面原型。只保留最必要的能力，重点做好**歌词**：多源在线匹配、取匹配度最高的歌词，保存到音频同目录。

### 下载

| 平台 | 文件 | 说明 |
| --- | --- | --- |
| Windows 7 / 10 / 11 (64 位) | `haiwang-music-player-win64-0.1.0-14.zip` | 解压即用，内含 `rust-music.exe`（已嵌入图标）+ `libmpv-2.dll` + `icon.png`；热键/主题/任务栏/配色修复 |
| 银河麒麟 V10 SP1 (x86_64) | `hwplayer_0.1.0-12_amd64.deb` | **离线自包含**，`dpkg -i` 装完即用，无需预装 libmpv（与 0.1.0-12 相同，本版仅 Windows 修复） |
| 银河麒麟 / 其它 Linux | `hwplayer-x86_64.AppImage` | 免安装单文件，跑前 `chmod +x` |
| 排障 / 二次开发 | `hwplayer-linux-x86_64.elf`、`hwplayer-0.1.0-12.patch`、`SHA256SUMS` | 原始 ELF、完整补丁、校验值（麒麟产物沿用 0.1.0-12） |

都在 [Releases](../../releases) 里。

- **项目图标**：`icon.png`
- **麒麟 / Linux 版说明**：构建方式、依赖取舍、排障见 [`kylin/README.md`](kylin/README.md) 与 [`kylin/run-on-kylin.md`](kylin/run-on-kylin.md)

### 0.1.0-14 更新（Windows 热键 / 主题 / 任务栏 / 图标 / 配色）

- **全局热键恢复**：此前 Windows 上 `RegisterHotKey` 虽然成功，但 `GlobalHotKeyManager` 建在主线程，eframe/winit 的窗口循环不会泵 global-hotkey 隐藏消息窗口的 `WM_HOTKEY`，于是只有窗口内方向键生效。参考 [`744733778/txt-reader`](https://github.com/744733778/txt-reader)，改为在**专用 `hotkey-pump` 线程**里创建管理器、注册热键并运行 `GetMessageW` 消息泵，事件消费也在同线程；窗口失焦/最小化时 ↑/↓ 音量、←/→ 切歌、Esc 退出均生效。关闭热键时投递 `WM_QUIT` 让该线程注销热键并退出，切换开关不泄漏线程。
- **主界面大面积白色修复**：egui 0.32 会跟随 Windows 浅色系统主题切到 Light style，而 `theme::apply` 只设置了当前 theme 的 visuals；顶栏/侧栏/底栏都显式填了深色，唯独中央歌词面板用 `style.visuals.panel_fill`，结果整块变成白色、标题几乎看不见。现在锁定 `Theme::Dark` 并给 Dark/Light 两套 style 都写入深色 visuals，同时给中央面板显式深色底，全界面统一深色炭灰 + 薄荷绿。
- **任务栏缩略图三按钮**：用 `ITaskbarList3::ThumbBarAddButtons` 在任务栏悬停缩略图上加「上一曲 / 播放暂停 / 下一曲」三个按钮，点击经 WndProc 子类化转成动作队列；播放/暂停图标随播放状态实时更新，任务栏重启会自动重注册（`src/taskbar_win32.rs`）。
- **EXE 自身图标**：`build.rs` 用 `windres` 把 `icon.ico`（由 `icon.png` 生成，16~256px 多尺寸）编成资源链进 exe，并显式 `WM_SETICON` 设置窗口图标。资源管理器、标题栏、任务栏现在都显示「海王」图标，不再只靠随包 png。
- **默认歌词配色更协调**：已唱由蓝色 `#3B82F6` 改为与主题统一的薄荷绿 `#4AD295`，未唱由纯白 `#F2F2F2` 降到柔和浅灰蓝 `#B8C5CE`，翻译 `#8A9AA6`，降低白字压黑底的强反差。配置版本升到 `v3`，**仅自动升级仍在使用旧默认三色的用户**，自定义过的颜色原样保留。
- **自定义颜色反色修复**：桌面歌词窗的 32 位 DIB 字节序是 BGRA，着色时误把 R 写进 B 通道、B 写进 R 通道，导致自定义色红蓝互换（例如蓝色显示成橙色）。已按 BGRA 正确写回，设置里选什么颜色就显示什么颜色。

### 0.1.0-13 更新（Windows 韩文字体修复）

Windows 版实测韩文歌词/歌名显示成方框：主窗口只加载了微软雅黑 `msyh.ttc`，而微软雅黑**不含 Hangul 字形**（`GetGlyphIndicesW` 验证 "한글노래가사" 6/6 全部缺字）；桌面歌词窗也硬编码了 `Microsoft YaHei`。

- `src/main.rs`：字体加载改为**按优先级的中/韩/日回退链**（中文微软雅黑 → 韩文 Malgun Gothic → 日文 Yu Gothic），利用 egui 逐字回退机制；`HWPLAYER_DEBUG=1` 会打印 `[font] loaded N fallback font(s)`。
- `src/lyric_win32.rs`：桌面歌词窗按行检测 Hangul，含韩文时改用 `Malgun Gothic`（同时含汉字，中韩混排也正常），其余行仍用微软雅黑。
- 麒麟 / Linux 产物未变（NotoSansCJK 已覆盖韩文），无需重新下载。

### 0.1.0-12 更新

从麒麟版 0.1.0-12 同步，**跨平台行为修复**，Windows 版用同一份源码重新编译：

- **进度条宽度**：适配 egui 0.32 的 `slider_width` 布局，进度条现在随窗口一起拉长（此前 `add_sized` 被忽略、宽度固定）。
- **列表顺序持久化**：只有手动点「打乱」才重排列表；后台扫描只增删不打乱——仍在的歌保持原位，真正新增的歌按标题追加到末尾。打乱结果与原顺序都写盘，重启后保持，仍可一键「恢复原顺序」。
- **断点续播**：记住上次播放的歌曲与进度（每 5 秒节流写盘），下次打开接着播；mpv 加载是异步的，拿到真实时长后再 seek 过去。
- **中文乱码修复**：Linux 下 GBK 文件名按字节解码；老式 ID3 标签被 lofty 误当 Latin-1 的中文（mojibake）按 GBK 还原，只在还原出中日韩汉字时才采纳，避免误伤真 Latin-1。缓存版本升到 `ver=2`，首次升级会重扫一次曲库（一次性，之后照常秒开）。
- **播放曲目自动滚动**：当前播放的曲目变化时滚到列表可见处，只在切换时滚一次，不打断手动滚动。

### 0.1.0-7 ~ 0.1.0-11 累积更新

从仓库原有的 0.1.0-6 直接同步到麒麟版 0.1.0-11，中间五个版本一起带上。**全部是跨平台逻辑与界面改动**，Windows 版同样更新（同一份源码重新编译）。

- **0.1.0-11 · UI 美化**：参考 LX Music（Fluent Dark）与 YesPlayMusic，换成深色炭灰 + 薄荷绿主题（`src/theme.rs`：圆角卡片、主按钮高亮、选中项高亮）。功能逻辑一行没改；桌面歌词窗的逐字颜色仍由你在设置里自定义 —— 主题代码刻意没有设置 `override_text_color`，否则会把歌词颜色覆盖掉。
- **0.1.0-10 · 设置分页**：设置窗口改成顶部四个标签——「歌词」（外观 + 源顺序）、「音效」（等响度）、「热键」（方向键 + Esc）、「曲库与数据」（缓存开关 + 清除数据）。原有选项全部保留，只是重新分组，底部「保存设置」常驻。
- **0.1.0-9 · 一键清除程序数据**：新增 `src/cleanup.rs`，解决换机 / 旧版残留配置导致「怎么选文件夹都读不到歌」。设置最底部点两次确认，删除 `~/.config/hwplayer`、`~/.config/rust-music` 以及 cache/data 下同名目录（Windows 上是 AppData 下对应目录）。**只删程序自己的数据目录，音乐文件、歌词文件一个不碰，也不卸载程序本体**。
- **0.1.0-8 · 曲库缓存秒开**：修「每次打开都要重扫、启动很慢」。扫描本来就在后台线程，真正的问题是播放列表从不保存。现在扫描结果写到 `library.json`（路径 + 标签 + 大小/mtime 签名），启动时立即读回显示，列表秒开；后台只对新增/改动的文件读 `lofty`，删除的文件自动剔除。写盘用「临时文件 + rename」原子替换。`HWPLAYER_DEBUG=1` 会打印 `[scan] 耗时, N songs (old cache M)`。
- **0.1.0-7 · Esc 全局退出**：与方向键共用 `global-hotkey 0.6`，窗口失焦 / 最小化 / 别的程序在前台时按 Esc 都能退出；退出前先写盘音量与设置。输入框聚焦时 Esc 归输入框，长按 500ms 去抖，注册失败自动退回窗口内 Esc。

> ⚠️ **方向键和 Esc 都是无修饰键注册的，运行期间会被本程序独占**，其他程序收不到。Linux/X11 用 `XGrabKey`，Windows 自 0.1.0-14 起由独立消息泵 + `RegisterHotKey` 驱动（此前仅注册成功、WM_HOTKEY 未被泵出，导致后台失效）。不需要时到「设置 → 热键」关掉。

#### 历史版本

- **0.1.0-6**：等响度安全增益（默认只衰减、封顶 −1 dBFS、峰值逐声道取最大、缓存 ver=2）+ 方向键全局热键。
- **0.1.0-5**：真正修好「一首播完不会自动播下一首」——改回 `keep-open=no`，以 `END_FILE(EOF)` 事件为主判据，配合每曲只切一次、500ms 保护窗、700ms 最短播放时长。
- v4 / 0.1.0-4 等旧发布页已加横幅指向新版，旧包带已知 bug，请勿下载。


## 已实现

### 播放与媒体库
- **手动导入文件夹**：输入/选择目录，递归扫描 `mp3 / flac / m4a / aac / ogg / opus / wav / ape / dsf ...`，用 `lofty` 读取标题/歌手/专辑/时长（失败时回退文件名）
- **曲库缓存 + 后台增量扫描**：扫描结果存到 `library.json`，启动时先秒开上次的列表，后台只对新增/改动的文件读标签，磁盘上已删除的文件自动剔除（可在设置里关掉自动刷新）
- **libmpv 播放**：`libloading` 运行时动态加载，Windows 只需同目录放 `libmpv-2.dll`，Linux 用 `libmpv.so.2`
- **播放控制**：播放/暂停、上一首/下一首、进度条拖动、音量
- **打乱歌单**：点「🔀 打乱歌单」把左侧列表**真正重排**（不是随机抽歌），所以下一首永远是列表里的下一行，看得见、猜得到；当前播放的那首会被保留并继续播，点「↩ 原顺序」可复原。思路与原项目 `ExoPlayback.shuffleQueue()` 一致——不开 ExoPlayer/mpv 的 shuffleModeEnabled，因为那会让每次切歌重新随机，队列就不可信了

### 歌词
- **本地歌词解析**：同名 `.lrc` / `.txt` 或内嵌歌词；支持
  - 标准 `[mm:ss.xx]`
  - 增强逐字 `<mm:ss.xx>词` / `<起始|结束>词`（标签在词后）
  - KuGou `<mm:ss.xx|mm:ss.xx>词`（带词结束时间）
  - 逐字 `词[mm:ss.xx]`
  - `[offset:±ms]`、一行多时间戳、翻译合并
- **在线歌词下载**：4 个源合并检索，移植自 folia-major / folia 的匹配算法
  - **AMLL TTML 逐字库**（人工校对，质量最高，按 `api.amll.dev`）
  - **QQ 音乐**（QRC 逐字，自定义 3DES 解密 + zlib）
  - **网易云**（逐行 LRC + 翻译 `tlyric`）
  - **酷狗**（KRC 逐字，16 字节 XOR + zlib）
  - 顺序可在设置里用 ↑/↓ 调整，先命中高置信度的源就直接用，否则取全部源里的最高分
- **桌面歌词窗**：置顶、透明、无边框；显示当前行（逐字/逐行高亮）+ 翻译 + 下一行
- **等响度（ReplayGain）**：见下节

### 桌面歌词窗（Windows：自绘分层窗口）
egui 的 `show_viewport_immediate + with_transparent(true)` 在 Windows 上**不可靠**：glutin 给 WGL 只传 `WGL_TRANSPARENT_ARB`，真正的 per-pixel alpha 要靠像素格式的 `cAlphaBits=8` + DWM 按像素合成，远程桌面 / 云端虚拟显卡上经常整窗黑底。所以 Windows 版改成自己开一个 **Win32 分层窗口**：

- 用 `UpdateLayeredWindow` + 32 位 DIB：文字先用 GDI 画成白色遮罩（`ANTIALIASED_QUALITY` 灰度抗锯齿），再把亮度当 alpha、按行上色、逐像素预乘，交给 DWM 合成 → **透明是确定的**，与 GL 驱动无关
- 拖动：`WM_LBUTTONDOWN` → `ReleaseCapture()` + `SendMessage(WM_NCLBUTTONDOWN, HTCAPTION)`，直接进系统的模态拖动循环，窗口由系统移动，零延迟、不抖
- 逐字高亮由窗口线程按 33ms 节拍对「当前位置 + 已过时间」插值，所以 30fps 平滑，不受主界面刷新率影响
- 锁定 → `WS_EX_TRANSPARENT`（鼠标穿透）；背景即使设成 0% 也会留 1/255 的 alpha，否则整块区域在分层窗口上点不到、拖不动
- 外观设置：字号 16–72、已唱/未唱/翻译三色取色器、背景不透明度 0–100%、窗口宽高
- 其它平台（Linux）仍走 egui 子 viewport + 透明主窗口的老路子（`draw_lyric_viewport`）

## 等响度（ReplayGain）

移植自 BYD-AplayerFoliaMix 的 `LoudnessAnalyzer.kt` / `ReplayGainController.kt` / `ReplayGainAudioProcessor.kt`：

1. **测**：用一个独立的 mpv 实例把文件解码成 48kHz 单声道 WAV（格式覆盖面和播放器完全一致，ape/dsf/wv 都在内）→ 单声道化 → K 加权（38Hz 高通 Q0.5 + 1.5kHz +4dB 高架 Q0.707）→ 400ms 窗口 RMS → 取 95 分位 → `gain = 目标(-18dBFS) - 20log10(rms)`，夹在 ±20dB；峰值按**每个声道**取绝对值最大（下混求和会相位抵消，用下混信号算峰值会低估）
2. **存**：`loudness.json` 按「路径 + 文件大小 + 修改时间 + 缓存版本」缓存，文件变了或版本升级自动重测；扫描边测边存，可以中断续跑
3. **用**：文件里的 ReplayGain 标签优先 → 本地测量（可自动/手动）→ 缺省增益；加 preamp；最后统一过 `clamp_gain()` —— 默认**只衰减不放大**、封顶 −1 dBFS 给下游留余量，峰值保护时再取 `min(上限, 1/peak)`，峰值缺失绝不作为放大许可；只有勾选「允许正向放大」才恢复完整 ReplayGain 对齐。通过 mpv 的 `af` 链（`volume` 滤镜）生效

> **0.1.0-6 修的 bug**：此前正向增益最高 +20 dB 且峰值缺失被当成「可以放大」，安静曲目被抬到目标响度时底噪同步抬高、下游再叠加就顶到 0 dBFS 削波，听感是「沙沙」的失真。缓存结构同时升到 `ver=2`，旧条目（峰值来自下混、会低估）自动重测。详见上方「0.1.0-6 改了什么」。

> 移植时修了原实现的一个 bug：RBJ 高架的 `a1` 应为 `2*((A-1)-(A+1)cos)`，Kotlin 版写成了负号，等于把滤波器接反了。修好后 A=1（0dB）时 b≡a，退化为直通，`shelf_is_flat_at_0db` 这个单测就是在钉这个行为。
>
> 另外两处 mpv 的坑：`af clr` 在 0.37 上返回 `MPV_ERROR_OPTION_FORMAT(-4)`，要用 `af set ""`；增益值不能写成 `-4.5dB`（前导 `-` 会被当成下一个选项），改用线性倍数。

## 运行依赖

| 平台 | 需要 |
| --- | --- |
| Windows 7 / 10 / 11 (64 位) | `libmpv-2.dll` 放在 `rust-music.exe` 同目录 |
| Linux | `libmpv2`（提供 `libmpv.so.2`） |

`libmpv-2.dll` 可从 [mpv 官方 Windows 构建的 dev 包](https://sourceforge.net/projects/mpv-player-windows/files/libmpv/)（`mpv-dev-x86_64-*.7z`）或 MSYS2 的 `mingw-w64-x86_64-mpv` 中提取。

不过官方那种包是「什么都有」的全量构建，解压出来的 `libmpv-2.dll` **122 MB**（`.text` 就 97 MB），对一个只放歌的程序太重。仓库发布包里带的是自编译精简版，**5.7 MB**，见下节。

## 银河麒麟 / Linux 发行版

基于 `ubuntu:20.04`（glibc 2.31，与麒麟 V10 SP1 对齐）构建，图形后端是 `glow`（OpenGL），**不依赖 wgpu / Vulkan**，因此能跑在只有基础 OpenGL 的风华显卡上。

| 形态 | 大小 | 依赖策略 |
| --- | --- | --- |
| `.deb` 离线包 | ~77 MB | libmpv + 完整 ffmpeg 链、X11/xcb/wayland、字体栈、alsa/jack 共 282 个库私有化到 `/opt/hwplayer/lib`；**不写 `/usr/lib`、`/lib`、`/etc/ld.so*`**，不碰系统包 |
| `.AppImage` | ~89 MB | 内置 libmpv + ffmpeg + 文泉驿中文字体；GUI/显卡栈交给目标系统 |
| 原始 ELF | ~8 MB | 需系统自带 `libmpv.so.2`，排障用 |

装了 deb 之后命令是 `hwplayer`（`/usr/bin/hwplayer` → `/opt/hwplayer/bin/hwplayer`），卸载 `sudo dpkg -P hwplayer`。

两者都**不打包 glibc**（兼容性前提）、**不打包 `libGL/libEGL/libGLX/libdrm`**（必须由显卡驱动提供，打包反而破坏加速）。主程序最高只需 `GLIBC_2.30`。

构建脚本、依赖闭包收集、dpkg 装/卸演练结论见 [`kylin/README.md`](kylin/README.md)，运行与排障（FUSE、OpenGL、字体、音频）见 [`kylin/run-on-kylin.md`](kylin/run-on-kylin.md)。

## 精简版 libmpv 是怎么编出来的

只保留音频链路，把 GPU / 网络 / 字幕之外的重型依赖全部关掉。

依赖顺序（全部交叉编译成静态库，最后一起链进 DLL）：

| 组件 | 版本 | 关键开关 |
| --- | --- | --- |
| ffmpeg | 7.1 | `--disable-everything` + 显式白名单：mp3/mp3float/flac/vorbis/opus/aac/alac/ape/wavpack/dsd_*/pcm_*，封装 mp3/flac/ogg/wav/aiff/caf/mov/ape/dsf/wav/matroska/asf/mpc/tta，滤镜 volume/alimiter/aresample/aformat/format/anull/pan/amerge |
| freetype | 2.13.3 | 静态，不要 harfbuzz |
| fribidi | 1.0.16 | 静态 |
| libass | **0.14.0** | 静态；`--disable-fontconfig --disable-asm` |

> libass 0.15 起把 harfbuzz 变成**硬依赖**（0.15.2 里 `ass_shaper.c` 直接 `#include <hb.h>`，连 `CONFIG_HARFBUZZ` 开关都没有），而 harfbuzz 的源码包 19 MB，在这个网络下下不动。0.14.0 还有 `CONFIG_HARFBUZZ` 条件编译，关掉照样能编，mpv 用到的那几个 API（`ass_set_shaper` / `ass_set_storage_size`）它都有；mpv 里调用 `ass_track_set_feature` 的两处本来就有 `#if LIBASS_VERSION >=` 保护，会自动跳过。

mpv 本体（`v0.35.1`，这是最后一个把 libplacebo 做成可选项的版本）：

```bash
meson setup build --cross-file cross.txt --buildtype=release --default-library=shared \
  -Dlibmpv=true -Dcplayer=false -Dtests=false -Dbuild-date=false \
  -Dgl=disabled -Dplain-gl=disabled -Dlibplacebo=disabled -Dvulkan=disabled \
  -Dshaderc=disabled -Dspirv-cross=disabled -Dd3d11=disabled -Ddirect3d=disabled \
  -Dd3d-hwaccel=disabled -Dcuda-hwaccel=disabled -Dlua=disabled -Djavascript=disabled \
  -Duchardet=disabled -Dlibbluray=disabled -Ddvdnav=disabled -Dcdda=disabled \
  -Dlibarchive=disabled -Dlibavdevice=disabled -Drubberband=disabled -Dlcms2=disabled \
  -Dzimg=disabled -Dzlib=disabled -Diconv=disabled -Djpeg=disabled -Dsixel=disabled \
  -Dvapoursynth=disabled -Dcaca=disabled -Dsdl2=disabled
```

mpv 0.35.1 配 ffmpeg 7 需要三处小补丁（都是 ffmpeg 7 的 API 删除导致的）：

1. `demux/demux_lavf.c`：`AVFormatContext.io_close` 被删了 → 改用 `io_close2`（返回 `int`，可以直接 `return avio_close(pb)`）。
2. `video/decode/vd_lavc.c`：`AVFrame.pkt_duration` → `duration`；`video/sws_utils.c`：`avcodec_enum_to_chroma_pos` → `av_chroma_location_enum_to_pos`。
3. `filters/f_swresample.c`：`in_channel_layout` / `out_channel_layout` 两个 64 位掩码选项被 `in_chlayout` / `out_chlayout`（`AVChannelLayout`）取代。**这一处不改的话 DLL 能编能链接，但一放歌就报 `libswresample failed to initialize`** ——`av_opt_set_int` 失败不报错，声道布局留空，`swr_init` 直接失败，现象是「播了 0.9 秒就结束、没有任何声音」。

还有两个 Windows 侧的小坑：`ksmedia.h` 用到 `WAVE_FORMAT_DOLBY_AC3_SPDIF` / `WAVE_FORMAT_DTS` 时 mingw 的 `mmreg.h` 还没进来（在 `ao_wasapi_utils.c` 里先 `#include <mmreg.h>`）；`-pthread` 会把 `libwinpthread-1.dll` 变成外部依赖，换成 `-Wl,-Bstatic -lwinpthread -Wl,-Bdynamic` 就只剩 `msvcrt.dll` + 系统 DLL。

编完 `strip --strip-all`：19 MB → **5.7 MB**（原版 122 MB）。导入表只剩 `KERNEL32 / USER32 / GDI32 / ole32 / oleaut32 / advapi32 / shell32 / winmm / dwmapi / avrt / bcrypt / msvcrt`，没有 Win8+ 的 `GetSystemTimePreciseAsFileTime` / `WaitOnAddress` / `ProcessPrng`。


## 构建

### Windows（原生）

```bat
cargo build --release
:: 产物：target\release\rust-music.exe
:: 把 libmpv-2.dll 放到同目录
```

### Windows（Linux 交叉编译）

```bash
rustup target add x86_64-pc-windows-gnu
# 需要 mingw 或 llvm-mingw 的 x86_64-w64-mingw32-gcc
cargo build --release --target x86_64-pc-windows-gnu
# 产物：target/x86_64-pc-windows-gnu/release/rust-music.exe
```

### Windows 7 兼容构建（已验证）

普通 `x86_64-pc-windows-gnu` 产物会导入 `GetSystemTimePreciseAsFileTime` / `WaitOnAddress` / `ProcessPrng`（Win8+ 才有），Win7 上直接报“无法定位程序输入点”。用 `target_vendor="win7"` 重编标准库即可：

```bash
rustup toolchain install nightly-2026-10-02
rustup component add rust-src --toolchain nightly-2026-10-02
rustup target add x86_64-pc-windows-gnu --toolchain nightly-2026-10-02
# 需要 /opt/llvm-mingw-20260922/bin 在 PATH 里
RUSTFLAGS='--cfg target_vendor="win7" -A explicit_builtin_cfgs_in_flags' \
  cargo +nightly-2026-10-02 build --release -Z build-std=std --target x86_64-pc-windows-gnu
# 校验（不应有输出）：
x86_64-w64-mingw32-objdump -p target/x86_64-pc-windows-gnu/release/rust-music.exe \
  | grep -iE "GetSystemTimePreciseAsFileTime|WaitOnAddress|ProcessPrng|SetThreadDescription"
```

### Linux

```bash
sudo apt install libmpv2 libxkbcommon0
cargo run --release
```

## 歌词匹配怎么工作

对每个源：搜索候选 → 逐个打分 → 排序。任一个源的榜首 ≥ **75 分**（高置信度）就直接取用；都不够则记下全局最高分，若 ≥ **60 分**就退而求其次；再不行最后试一次 QQ「按歌名+歌手直取」（跳过搜索接口，绕开风控）。

打分（移植自 folia-major 的 `matchScore.ts`）：

- 标题 45 分、歌手 25 分、专辑 30 分
- 字符串相似度：完全相同 1.0；包含关系 `min/max` 长度比；否则字符集合 Jaccard
- 标题归一化会去掉 `feat./ft.` 和括号内容，但保留 `live / remix / instrumental / 伴奏` 等版本标记
- 歌手按 `, & 、 / feat 与` 拆分做 token 匹配，主歌手匹配有加成
- 时长倍率：≤1s `1.0`、≤3s `0.95`、≤5s `0.75`、≤10s `0.35`、更远 `0.1`
- **封顶**：歌手完全对不上（相似度 < 0.35）封顶 **68**；标题没命中或歌手/专辑都不可信封顶 **74**。这样「Lemon (粤语版) - 常颖杰」不会被当成原唱写进你的文件夹
- 低于 **60** 视为不可信，**不写入**

写入 `<音频文件名>.lrc`（统一转成增强 LRC 逐字格式）；有翻译时另存 `<音频文件名>.tlyric.lrc`。批量下载会跳过已有歌词的曲目。

> 受区域版权影响，个别歌曲（例如沙箱 IP 下的部分周杰伦原唱）搜不到，此时程序会判定“无可信匹配”而不是乱写。

## 目录结构

```
src/
  main.rs            入口、透明主窗口、中文字体加载
  app.rs             egui 界面、播放状态、桌面歌词窗口、设置
  mpv.rs             libmpv 动态绑定（libloading）
  library.rs         文件夹扫描、标签读取、内嵌歌词
  lyrics.rs          LRC 解析（标准/增强/逐字/offset/翻译）
  config.rs          配置持久化（歌词窗外观、源顺序、自动重扫）
  lyrics_online/
    mod.rs           源调度、阈值、保存、批量下载
    score.rs         匹配打分（标题/歌手/专辑/时长 + 封顶规则）
    convert.rs       QRC / KRC / TTML → 增强 LRC
    qq_crypt.rs      QQ QRC 的魔改 3DES 解密
    qq.rs / netease.rs / kugou.rs / amll.rs
  loudness.rs        等响度：K 加权测量、ReplayGain 标签、缓存、安全增益钳制
  hotkeys.rs         全局热键：↑/↓ 音量、←/→ 切歌、Esc 退出 + 动作队列去抖
  cleanup.rs         一键清除程序数据（只删自己的配置/缓存目录）
  theme.rs           深色炭灰 + 薄荷绿全局视觉主题（纯视觉，无业务逻辑）
  lyric_win32.rs     Windows 桌面歌词窗（分层窗口 + GDI 自绘，不依赖 GL 透明）
```

## 已知限制

- 桌面歌词鼠标穿透在 Windows 上稳定；Linux 取决于窗口管理器/合成器
- QQ 音乐搜索接口有风控，机房 IP 常返回 `code 2001`，代码里做了 3 次退避重试 + 「按名称直取」兜底，仍可能偶发失败
- 播放进度轮询刷新（播放 50ms / 暂停 100ms），未做 mpv 属性事件订阅
- 桌面歌词窗的拖动/透明只做了 Windows 实现；Linux 仍用 egui 子 viewport
- 逐字高亮取决于源：AMLL / QQ / 酷狗 有逐字，网易云通常只有逐行
- 全局热键只在 Linux/X11 做过实机验证；Windows 会用 `RegisterHotKey` 注册且实测能成功，但无修饰键的方向键与 Esc 会被独占，不想要就在设置 → 热键里关掉
- 「清除本程序数据」会删除配置目录下的 `hwplayer` 与旧名 `rust-music` 两个文件夹（含 `library.json` / `loudness.json`），音乐和歌词文件不受影响，但清完需要重新选一次音乐文件夹
