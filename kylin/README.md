# 海王音乐播放器 · 银河麒麟适配版

为 **银河麒麟 V10 SP1 (x86_64, glibc 2.31, 风华显卡走 OpenGL)** 编译的可运行版本。

- 上游仓库：[github.com/744733778/Haiwang-Music-Player](https://github.com/744733778/Haiwang-Music-Player)
- 图形后端：**egui / eframe `glow` (OpenGL)** —— 不依赖 wgpu/Vulkan，适配风华显卡
- 播放内核：**libmpv**（运行时动态加载，已随包内置 ffmpeg 解码链）
- 渲染验证：在本环境解包 + 加载冒烟测试通过（仅因无显示器报 `XOpenDisplayFailed`，所有内嵌动态库均能解析）

---

## 产物

| 文件 | 说明 |
|------|------|
| `artifacts/hwplayer-x86_64.AppImage` | **主交付物**：可直接在银河麒麟上运行的 AppImage（约 87MB，已内置 libmpv/ffmpeg、GTK/XCB 依赖、中文字体）|
| `artifacts/hwplayer_0.1.0-12_amd64.deb` | **deb 离线自包含安装包**（约 72MB）：libmpv+ffmpeg 全链、X11/xcb/wayland、字体栈、alsa/jack 等运行时库均内置到 `/opt/hwplayer`；离线机 `dpkg -i` 即可装（Depends 仅需 glibc/libgcc/显卡驱动栈）|
| `artifacts/hwplayer` | 编译出的原始 ELF（未打包 glibc，最高 GLIBC 需求 2.30 ≤ 2.31）|
| `artifacts/glibc_check.txt` | GLIBC 版本需求校验结论（兼容麒麟）|
| `assets/linuxdeploy-x86_64.AppImage` | 离线打包工具（linuxdeploy）|
| `assets/runtime-x86_64` | 离线 type2 runtime（appimagetool 打包用，免联网下载）|
| `assets/icon.png` / `icon_256.png` | 程序图标（256x256 为 AppImage 规范所需尺寸）|

> **版本说明**：`0.1.0-12` 修复进度条宽度/列表顺序/播放进度记忆/中文乱码；`0.1.0-11` UI 美化为深色+薄荷绿主题；`0.1.0-10` 设置窗口改为四标签分页；`0.1.0-9` 新增「一键清除程序数据」按钮（解决换机/旧版残留导致读不到歌）；`0.1.0-8` 修复「打开很慢」——播放列表现在会缓存到 `~/.config/hwplayer/library.json`，启动时**秒开显示上次的曲库**，后台再做增量扫描（只对新增/改动文件读标签）。`0.1.0-7` 增加了 `Esc` 全局退出热键；`0.1.0-6` 移植了等响度安全增益。详见下方[更新记录](#更新记录)。

> **兼容性结论**：主程序最高仅需求 `GLIBC_2.30`，低于麒麟 V10 SP1 的 `glibc 2.31`；AppImage **未打包 glibc**（运行时使用系统 glibc），符合发行版兼容目标。

---

## 在银河麒麟上运行

AppImage 需要 FUSE。详见 [`run-on-kylin.md`](./run-on-kylin.md)。要点：

```bash
# 1. 赋予执行权限
chmod +x hwplayer-x86_64.AppImage

# 2. 若系统未装 FUSE，二选一：
#    a) 安装 fuse:  sudo apt install fuse
#    b) 用抽取模式运行:  ./hwplayer-x86_64.AppImage --appimage-extract
#       然后执行解出的 squashfs-root/AppRun

# 3. 直接运行
./hwplayer-x86_64.AppImage
```

若麒麟上已有 `libmpv`（多数桌面版自带），也可不依赖 AppImage 直接跑；若缺失或版本不对，AppImage 自带副本即可。

### 方式二：deb 离线自包含安装包（推荐用于离线 / 受管环境）

**无需联网、无需预装 libmpv**：`dpkg -i` 直接安装即可使用。

```bash
# 离线机直接安装（Depends 仅需 glibc/libgcc/显卡驱动栈，桌面机均已具备）
sudo dpkg -i hwplayer_0.1.0-12_amd64.deb

# 也可用 apt（本地文件）
sudo apt install ./hwplayer_0.1.0-12_amd64.deb

# 运行：应用菜单「海王音乐播放器」，或命令行
hwplayer

# 卸载 / 彻底清除
sudo dpkg -r hwplayer
sudo dpkg -P hwplayer
```

**离线 deb 设计要点**：
- **运行时库私有化**：libmpv + 完整 ffmpeg 解码链、X11/xcb/wayland、fontconfig/freetype/harfbuzz、alsa/jack、SDL2/cdio/… 共 **282 个库**全部内置到 `/opt/hwplayer/lib`，精简/离线桌面也能跑。
- **绝不污染系统库路径**：包内**不含任何 `/usr/lib`、`/lib`、`/etc/ld.so*`**（已 `dpkg-deb -c` 复查）；私有库位于 `/opt`，不覆盖任何系统包。
- **显卡驱动栈绝不打包**：`libGL/libEGL/libGLX/libGLdispatch/libdrm/libgbm` 必须由目标机驱动（风华/Mesa）提供，写入 `Depends`，打包反而会破坏显卡加速。
- **Depends 极简**：`libc6 (>= 2.30), libgcc-s1 | libgcc1, libgl1, libegl1, libdrm2, libgbm1` —— 均为桌面机自带，离线 `dpkg -i` 即成功。
- **启动器**：`/usr/bin/hwplayer`（sh, 755）设置 `LD_LIBRARY_PATH=/opt/hwplayer/lib` 与 `APPDIR`（供内置 CJK 字体兜底）后 `exec` 真身 `/opt/hwplayer/bin/hwplayer`。
- **文件夹选择**：优先调用系统自带文件选择器（`zenity` / `kdialog` / `yad` / `qarma`，子进程方式，零链接依赖）；`Recommends: zenity` 只作建议、离线 `dpkg -i` 不会因缺它失败；若系统一个都没有，自动退到内置 egui 目录浏览器，**保证任何环境都能选目录**。
- **维护脚本仅应用级**：postinst/postrm 只刷新桌面/图标缓存（缺失则跳过），**无 ldconfig、无服务重启、无依赖安装**。
- **权限/字段**：真身与启动器 755、文档/desktop/icon 644、无 setuid；`Architecture: amd64`；`Exec=/usr/bin/hwplayer` 绝对路径；无 conffile。
- **软链**：仅 `libmpv.so.2 -> libmpv.so.1`（相对、包内）。
- **装前演练已做**：全新 ubuntu:20.04（glibc 2.31，同麒麟）仅装显卡栈、无 libmpv，`dpkg -i` → 运行 → `dpkg -r` → `dpkg -P` 全绿；`ldd` 确认 libmpv 依赖零缺口（除显卡驱动栈）。

---

## 目录结构

```
haiwang/
├── Dockerfile                  # 自包含复现构建镜像 (ubuntu:20.04 / glibc 2.31)
├── README.md                   # 本文件
├── run-on-kylin.md             # 麒麟上的运行/排障指南
├── folder-picker.patch         # 本次「系统原生文件夹选择器」改造的源码补丁（可 git apply）
├── assets/                     # 离线构建资产
│   ├── linuxdeploy-x86_64.AppImage
│   ├── runtime-x86_64
│   ├── icon.png  (1024)
│   └── icon_256.png
├── scripts/
│   ├── build.sh                # [1] 在 ubuntu:20.04 内 装依赖→装Rust→clone→字体补丁→编译→GLIBC校验
│   ├── build_tail.sh           # 源码已就位时的续跑脚本(跳过 clone)
│   ├── package.sh              # [2] linuxdeploy 部署 AppDir + 本地 runtime 打包 AppImage
│   ├── collect_libs.sh         # [3] 在 focal 内求 libmpv 完整闭包(离线 deb 的私有库集)
│   ├── build_deb.sh            # [4] 装配离线 deb（/opt 私有库 + 打包前后自查断言）
│   └── patch_eframe.py         # (备查) 曾尝试彻底移除 egui-wgpu 的方案，最终因 eframe 需 edition2024 未采用
└── artifacts/                  # 构建产物与日志
    ├── hwplayer-x86_64.AppImage
    ├── hwplayer_0.1.0-12_amd64.deb
    ├── hwplayer
    ├── glibc_check.txt
    └── *.log
```

---

## 更新记录

### 0.1.0-12（当前）

**行为修复四则**：① 进度条随窗口一起拉长；② 列表顺序持久化——只有手动点「打乱」
才重排，后台扫描只增删不打乱；③ 记住上次播放的歌曲与进度，打开接着播；④ 播放中
的曲目自动滚到列表可见处。另修复中文文件名/歌手/专辑的 GBK 乱码（首次会重扫一次）。

### 0.1.0-11

**UI 视觉美化**：参考 LX Music（Fluent Dark）与 YesPlayMusic，换成深色炭灰 +
薄荷绿主题——圆角卡片、主按钮薄荷绿高亮、选中项高亮、层次更清晰。功能逻辑
一行未改，桌面歌词窗颜色仍由你在设置里自定义。

### 0.1.0-10

设置窗口改为**顶部标签分页**：选项太多堆一页要一直往下滚，现在分成四页——
「歌词」（外观 + 歌词源顺序）、「音效」（等响度）、「热键」（方向键/Esc）、
「曲库与数据」（缓存开关 + 一键清除数据）。每页一屏看得完，底部「保存设置」
常驻。原有选项全部保留，只是重新分组。

### 0.1.0-9

新增「清除本程序数据」设置按钮，解决换机/删过旧版本后怎么选文件夹都读不到歌。

**原因**：程序改过名字（`rust-music` → `hwplayer`），为兼容旧版，只要新目录
没有 `config.json` 就一直沿用 `~/.config/rust-music/`。残留的旧配置或坏掉的
曲库缓存会让文件夹选择看起来「没反应」。

**用法**：打开 ⚙ 设置 → 最底部「清除本程序数据」→ 先看到将删除的目录清单
（`~/.config/hwplayer`、`~/.config/rust-music` 及 cache/data 下同名目录），点一次
进入确认态，再点「确认清除」即执行。清除后回到主界面重新选一次音乐文件夹即可，
等价于全新安装。

**安全边界**：只删程序自己的数据目录；你的音乐文件、歌词文件一个都不碰，
程序本体也不卸载（deb 用 `apt remove hwplayer`，AppImage 直接删文件）。

### 0.1.0-8

修复「每次打开都要重新扫描、启动很慢」。

先说结论：扫描本身一直在**后台线程**跑，不会卡住界面；真正让人觉得慢的是
**播放列表从不保存**——每次启动列表都是空的，`rescan_on_start` 打开就全量重扫，
每首歌都要 `lofty::read_from_path()` 打开文件读标签和时长。曲库一大，列表要等
扫描跑完才出现。关掉这个开关更糟：列表永远是空的。

改法（就是「先打开上次的列表，后台慢慢扫」）：

1. **列表缓存**：扫描结果存到 `~/.config/hwplayer/library.json`（含每首歌的
   `路径 + 标题/作者/专辑/时长 + 文件签名(大小+mtime)`）。启动时**立即读回并
   显示**，列表秒开、可以马上播放。写盘用「临时文件 + rename」原子替换，避免
   中途断电写出半个 JSON。
2. **后台增量扫描**：签名未变的文件直接复用缓存里的标签，只有新增/改动的文件
   才读 lofty；磁盘上已删除的文件会被剔除。400 首全不变的库，扫描从「400 次
   标签解析」降到「400 次 stat」。文件夹列表变化时强制全量，避免残留已删目录的歌。
3. `HWPLAYER_DEBUG=1` 会打印 `[scan] 耗时, N songs (old cache M)`，方便自查。

实测（容器内 400 首）：第二次启动 1 秒内列表已完整显示 400 首、状态栏「扫描
完成」；删 5 首加 2 首后增量扫描结果为 397 首，增删都被正确识别。

> 设置项文案相应改为「启动时后台增量刷新曲库（列表会先用上次的缓存秒开）」。
> 首次运行没有缓存时仍需全量扫一次；之后启动都是秒开。

### 0.1.0-7

新增全局 **`Esc` 退出程序**热键，与方向键共用同一套 `global-hotkey 0.6`（X11
`XGrabKey`）机制：窗口失焦、最小化、别的程序在前台时按 Esc 都能退出；全局注册
失败（Wayland / 键位被占）时自动退回「窗口内 Esc」。

- 退出前先把音量/设置写入 `~/.config/hwplayer/config.json`，避免刚调完音量就按
  Esc 丢掉改动。
- 输入框聚焦时 Esc 归输入框（保留原生「取消编辑」行为），不会误退出整个程序。
- 去抖 500 ms，长按 Esc 不会反复触发关闭。
- 设置面板文案同步为「启用全局热键（方向键 + Esc）」，状态栏照常显示注册情况。

> 提醒：`Esc` 同样是无修饰键，运行期间会被本程序独占，其他程序收不到。不需要时
> 到「设置 → 全局热键」关掉，关掉后只在窗口内生效。

### 0.1.0-6

本版把上游两个项目的新改动移植过来：`BYD-AplayerFoliaMix` 的等响度安全增益，
`txt-reader` 的 Linux 全局热键。

#### 1. 等响度：我们确实有同一个 Bug，已修

上游在 `a1689638`（feat: 等响度安全增益）里改了 `ReplayGainAudioProcessor.setGain()`。
对照我们的 `src/loudness.rs`，问题一模一样：

| 项 | 上游修复前（= 我们 0.1.0-5） | 上游修复后（= 本版） |
|---|---|---|
| 正向增益 | 允许，最高 +20 dB | **默认不允许**，整体封顶 **−1 dBFS**（`10^(-1/20)≈0.891`） |
| 峰值缺失 | 被当成「可以放大」 | 绝不作为放大许可 |
| 用户开关 | 无 | 「允许正向放大」，默认关 |

后果就是上游描述的那句：安静曲目被强行抬到目标响度，底噪同步抬高，
再叠加下游增益后顶到 0 dBFS 硬削波，听感是「沙沙」的失真。
修复后 `resolve_gain()` 统一走 `clamp_gain()`：

1. 不放大时上限 −1 dB（给 EQ / 淡入淡出 / 系统混音留余量）；
2. 峰值有效时再取 `min(上限, 1/peak)`；
3. 峰值缺失时最高只到 0 dBFS；
4. 只有勾选「允许正向放大」才恢复完整 ReplayGain 对齐。

同时修掉一个我们自己的测量缺陷：原来峰值取自**单声道下混**，左右反相的内容
会互相抵消，`peak` 被严重低估（极端情况下接近 0），`1/peak` 形同虚设。
现在按**每个声道**取绝对值最大，并把缓存结构升到 `ver=2`，旧条目自动重测。

实测（6 秒 440Hz，容器内真实 libmpv 解码）：

| 文件 | 实测需要的增益 | 默认施加 | 允许放大后 |
|---|---|---|---|
| 安静（幅度 0.05） | `+11.07 dB` | **`−1.0 dB`** | `+11.07 dB` |
| 响亮（幅度 0.90） | `−14.04 dB` | `−14.04 dB` | `−14.04 dB` |

#### 2. 全局热键：`↑/↓` 音量、`←/→` 切歌

照搬 `txt-reader` 的 Linux 实现：`global-hotkey 0.6`，X11 下走 `XGrabKey`，
不需要 root、不用常驻守护进程、不需要额外系统库（`x11-dl` 运行时 dlopen，
ELF 的 `NEEDED` 没有新增项）。

- 工作线程收 `GlobalHotKeyEvent`，投进动作队列并 `request_repaint()`，
  主线程在 `update()` 里消费（UI 状态只在主线程改）。
- 去抖：切歌 220ms、音量 45ms，按住 `←/→` 不会连跳十几首。
- 输入框获得焦点时自动让路，改路径时按方向键不会误切歌。
- 音量改动攒 800ms 再落盘，避免按住 `↑` 时狂写磁盘。
- 注册失败（Wayland 会话 / 键位被别的程序占用）时自动退回「窗口内方向键」，
  设置里能看到具体状态。

> **必须知道的取舍**：方向键是「无修饰键」注册的，运行期间会被本程序**独占**，
> 其他程序收不到方向键（已在 Xvfb 里用 `xev` 验证：焦点在 xev 上时它一个
> `Down` 都收不到，而 hwplayer 正常响应）。不需要时在「设置 → 全局热键」里关掉，
> 关掉后只在窗口内生效。

### 0.1.0-5

**修复：一首播完仍不会自动播下一首（实机复现，真正的根因）**

`0.1.0-4` 的修复在构建容器里测试通过，但在银河麒麟实机上仍不生效。用 ctypes 直接
驱动 libmpv 0.32 做对照实测后定位到两层根因：

| 场景 | EOF 时的真实状态 | 旧判据 `dur>0.5 && pos>=dur-0.2 && paused` |
|---|---|---|
| 构建容器 `ao=null` + wav | `pos 2.84 / dur 3.00 / pause=1` | 擦边通过（差 0.16s） |
| mp3 / flac | 差 0.19s / 0.18s | 擦边通过 |
| `keep-open-pause=no` | `pause=0`、`eof-reached=1` | **失效** |
| 真实 ALSA 音频后端 | 属性表现完全不同 | **失效** |

1. `keep-open=yes`（0.1.0-4 引入）会让 mpv 在 EOF 时把文件挂在末尾并暂停，
   **`MPV_EVENT_END_FILE` 事件永远不发** —— 这是 mpv 的设计，所有版本皆然。
   于是事件泵这条最可靠的路径被彻底屏蔽。
2. 只剩「进度 ≥ 时长−0.2 秒 且 `pause=1`」这一个判据。它同时依赖 `duration`
   可读、`time-pos` 贴着时长（容差仅 0.2 秒）、`pause` 属性为 true。真实声卡
   有缓冲、不同格式末帧位置不同、`pause` 也可能保持 0，任一条件不成立就永远
   卡在最后一首。容器测试恰好三个条件都擦边满足，所以被误判为「已修复」。

修复（`src/mpv.rs` + `src/app.rs`）：

- 改回 **`keep-open=no`**：EOF 时 mpv 卸载文件并发出且仅发出一次
  `MPV_EVENT_END_FILE(reason=EOF)`。这是跨 libmpv 版本、跨音频后端、跨音频
  格式都可靠的结束信号，与 `duration` / `time-pos` / `pause` 全部解耦。
- `poll_mpv()` 以该事件为主判据；`eof-reached` 属性与放宽到 1 秒容差的进度
  判据只作兜底。
- 保留「每曲只切一次」标志与 500ms 切歌保护窗；**窗口内到达的事件直接丢弃
  而不缓存**，并要求本曲至少播放 700ms —— 避免坏文件 / 无声卡等「瞬间 EOF」
  把整个列表连锁跳光。
- `HWPLAYER_DEBUG=1` 会打印 `eof` / `ev_ended` 及 `[pump] END_FILE reason=`、
  `[advance]`，便于实机抓日志排障。

验证（focal 容器，Xvfb + 真实程序，wav / mp3 / flac 各 3 秒）：

- `ao=null` 实时时钟：13 秒内 4 次切歌，严格 `01→02→03→01`，每首播满 3 秒，
  `END_FILE` 与 `[advance]` 一一对应。
- ALSA 假设备（瞬间 EOF）：不再连锁跳歌。

> 若实机仍有异常：`HWPLAYER_DEBUG=1 /usr/bin/hwplayer 2>~/hwplayer.log`，
> 日志里 `[pump] END_FILE reason=0` 表示 mpv 已正常报告播完，
> `[advance] from=N` 表示界面已切歌；把日志发回即可定位。

### 0.1.0-4


**问题 1：一首播完不会自动播下一首（初次修复，后被 0.1.0-5 取代）**

- 初版判断：`keep-open=no` 时文件播完会被卸载、`eof-reached` 属性失效，UI 轮询不到「播完了」。
- 初版做法：改为 `keep-open=yes`，用「进度到结尾 + mpv 自动暂停」判定，加每曲一次标志与 600ms 保护窗；容器里 3 首 10 秒音频实测通过。
- **但这一版在实机上仍然失效**：`keep-open=yes` 会让 mpv 永远不发 `END_FILE` 事件，只剩「进度+暂停」判据，而真实声卡的缓冲 / `pause=0` 会让它永远不成立。真正的修复见 `0.1.0-5`。
- 本版同时完成：程序更名为 hwplayer、AppImage 打包链路三处修复、离线自包含 deb、系统原生目录选择。

**问题 2：程序更名为 hwplayer**

- 包名 `haiwang-music` → `hwplayer`，并声明 `Provides/Conflicts/Replaces: haiwang-music`（与旧包互斥，升级前需先卸旧包）；
- 可执行 `/usr/bin/hwplayer`、真身 `/opt/hwplayer/bin/hwplayer`、`hwplayer.desktop`、窗口标题与 app_id 均为 `hwplayer`；
- 配置目录优先 `~/.config/hwplayer`；若新目录没有配置而旧 `~/.config/rust-music` 存在，则继续沿用旧文件，**老用户不会丢已导入的音乐文件夹和音量设置**。

**同时修掉的 AppImage 打包问题（否则真实桌面起不来）**

| 问题 | 后果 | 处理 |
|---|---|---|
| `AppDir/AppRun` 是指向二进制的软链 | `cat > AppRun` 顺着软链把 8.6MB 真二进制覆盖成 238 字节脚本 | 写入前先 `rm -f AppRun` |
| linuxdeploy 的 AppRun 不设 `LD_LIBRARY_PATH` | 运行时 `dlopen(libxkbcommon-x11.so.0)` 失败 → 启动即 panic | 改用自写 AppRun 脚本，设 `APPDIR` + `LD_LIBRARY_PATH` |
| linuxdeploy 把 `libasound/libjack/libusb` 当系统库跳过 | libmpv 起不来，界面红字报 `libmpv.so: cannot open shared object file` | 用完整依赖闭包（282 个库）补齐 `usr/lib` |

### 0.1.0-3

**问题 1：Linux 版没有「选择文件夹」按钮，手输路径不识别**

- 根因：`src/app.rs` 里 `pick_folder()` 与「浏览…」按钮整体被 `#[cfg(windows)]` 包裹，Linux 构建时被裁掉；输入框又只做了 `trim()`，`~/音乐`、带引号路径、`file://` URI 一律 `is_dir()` 失败。
- 修复：
  - 「浏览…」跨平台启用，Linux 走**系统自带文件选择器**（`zenity` → `kdialog` → `yad` → `qarma` 依次尝试），子进程调用，不链接 GTK/Qt，不破坏 `/opt` 私有库隔离。
  - 发现并规避 `zenity` 的隐蔽坑：locale 非 UTF-8 时中文 `--title` 会被判为非法选项直接退出 → 非 UTF-8 环境给子进程注入 `LC_ALL=C.UTF-8`；已是 UTF-8（麒麟默认 `zh_CN.UTF-8`）则原样继承，保持中文界面。
  - 系统一个选择器都没有时，自动弹出**内置 egui 目录浏览器**兜底（可上级导航、点选确认），任何环境都能选目录。
  - 输入框增强：支持 `~` 展开、成对引号剥离、`file://` URI 解码；**回车直接导入**。
  - 新增：可直接把文件夹**拖进窗口**导入。
- 验证：Xvfb 下模拟点击「浏览…」→ zenity 窗口弹出 → 回车确认 → 路径写入 `config.json`；移除 zenity 后 → 内置浏览器弹出 → 点「选择此文件夹」→ 路径写入成功。

**问题 2：离线安装后启动 panic（`libxkbcommon-x11.so could not be loaded`）**

- 根因：winit 通过 `xkbcommon-dl` 在**建立 X 连接之后**才 `dlopen("libxkbcommon-x11.so.0")`，该库不在 ELF 的 `NEEDED` 里，`ldd` 与「无 X 服务器」的冒烟测试都发现不了；之前的离线测试因为没有显示服务器，程序在更早阶段就退出了，恰好掩盖了它。
- 修复：把 `libxkbcommon-x11.so.0` 与其依赖 `libxcb-xkb.so.1` 纳入私有库集（deb）与 AppImage（`linuxdeploy --library` 显式收集）；`collect_libs.sh` 同步固化。
- 验证：在只装显卡栈、无 libmpv/zenity 的全新 focal 容器里，用 `LD_DEBUG=libs` 启动，**零 dlopen 失败**，进程稳定存活。

---

## 复现构建

> 受限于网络/工具链，下面给出可复现的容器化方案（与本次构建一致）。

```bash
# 镜像基于 ubuntu:20.04 (glibc 2.31)，Rust 用 stable，源码 clone 多镜像兜底
docker build -t haiwang-builder -f Dockerfile .
docker run --rm -v "$PWD/out:/out" haiwang-builder
# 产物: out/hwplayer-x86_64.AppImage
```

### 关键约束（为何这样配）

1. **基镜像 = ubuntu:20.04 (glibc 2.31)**：二进制 glibc 由 OS 决定，与 Rust 版本无关，据此对齐麒麟。
2. **Rust 用 `stable`**：仓库 `Cargo.toml` 写 `rust-version=1.82` 已失真；egui/eframe 0.32.3 栈需 edition2024（Rust≥1.85），传递依赖（lofty/image/icu 等）要求高达 rustc 1.89。1.82、1.85 实测均不可行，故用 stable（实测 rustc 1.99）。
3. **`glow` 后端已写死在 Cargo.toml**：直接 `cargo build --release`，无需也不该传 `--features glow`。
4. **字体兜底补丁**：`src/main.rs` 字体候选列表新增 `$APPDIR/usr/share/fonts/wqy-zenhei.ttc`，保证 AppImage 离线/麒麟上中文不乱码（原系统路径兜底保留）。
5. **libmpv 运行时 dlopen**：程序先试 `libmpv.so.2` 再回退 `.so.1`，故 `package.sh` 用 `--library libmpv.so.1` 收集并建 `.so.2` 软链，打包 ffmpeg 解码链。
6. **不打包 glibc / 不打包 libGL、libEGL**：glibc 由系统提供（兼容性前提）；`libGL/libEGL` 必须由目标机的显卡驱动（风华/Mesa）提供，打包反而会破坏显卡加速。

### 构建离线 deb

```bash
# 1) 在 focal 容器内求 libmpv 完整闭包（剔除 glibc/显卡驱动栈）
docker run --rm -v "$PWD/out:/out" ubuntu:20.04 bash -c '
  apt-get update -qq && apt-get install -y --no-install-recommends \
    libmpv1 libxcursor1 libxi6 libgl1 libegl1 libdrm2 libgbm1 \
    libxkbcommon-x11-0 fonts-wqy-zenhei
  bash /scripts/collect_libs.sh /out/libset /out/wqy-zenhei.ttc'   # 需挂载 scripts/
# 2) 用该库集装配离线 deb（宿主执行即可）
LIB_SRC="$PWD/out/libset" FONT_SRC="$PWD/out/wqy-zenhei.ttc" bash scripts/build_deb.sh
# 产物: artifacts/hwplayer_0.1.0-12_amd64.deb
```

---

## 已知说明

- **AppImage**：主程序直接链接的库极少（仅 libdl/libgcc_s/libpthread/libm/libc），GUI 依赖（libX11、libGL、libEGL 等）由目标系统/显卡驱动提供 —— 这是 Linux 图形 AppImage 的标准做法；已内置 `libxkbcommon`、**`libxkbcommon-x11`**、`libXcursor`、完整 mpv+ffmpeg 链与文泉驿中文字体。
- **deb（离线版）**：为保证离线可用，libmpv 的完整依赖（含 X11/xcb/wayland、字体栈、alsa/jack）已全部私有化到 `/opt/hwplayer/lib`；仅 `libGL/libEGL/libGLX/libGLdispatch/libdrm/libgbm` 交由显卡驱动提供（写入 Depends）。因此它比 AppImage 更"自足"，在无 libmpv 的离线桌面上也能直接用。
- 风华显卡请确保已安装对应 OpenGL 驱动（Mesa 或厂商驱动），否则 eframe 的 glow 后端无法初始化。
