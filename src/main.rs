#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cleanup;
mod config;
mod hotkeys;
mod library;
mod loudness;
mod lyrics;
mod lyrics_online;
#[cfg(windows)]
mod lyric_win32;
#[cfg(windows)]
mod taskbar_win32;
mod mpv;
mod theme;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let cfg = config::Config::load();

    #[allow(unused_mut)]
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("hwplayer")
        .with_inner_size([1120.0, 720.0])
        .with_min_inner_size([900.0, 560.0]);
    // 只有非 Windows 才需要主窗口透明：那边桌面歌词还是 egui 子 viewport，
    // glutin 的 framebuffer alpha 只由主窗口的 GL config 决定。
    // Windows 上歌词窗已经换成独立的 Win32 分层窗口，主窗口保持普通不透明更稳。
    #[cfg(not(windows))]
    {
        viewport = viewport.with_transparent(true);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "hwplayer",
        options,
        Box::new(move |cc| {
            setup_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::App::new(cfg)))
        }),
    )
}

/// 加载中/韩/日字体回退链，否则中文/韩文歌词与歌名会显示成方块。
///
/// egui 的 `families` 是按优先级排列的字体列表：查找字形时从前到后依次尝试，
/// 前一个字体缺字就会回退到下一个。每组只取第一个存在的字体，避免一次加载
/// 太多大字体；微软雅黑不含 Hangul，必须额外挂 Malgun Gothic 才能显示韩文。
fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    // 每组依次是：中文主字体、韩文字体、日文字体（均按优先级）
    let groups: Vec<Vec<String>> = if cfg!(windows) {
        vec![
            vec![
                "C:/Windows/Fonts/msyh.ttc".to_string(),
                "C:/Windows/Fonts/msyhbd.ttc".to_string(),
                "C:/Windows/Fonts/simhei.ttf".to_string(),
                "C:/Windows/Fonts/simsun.ttc".to_string(),
                "C:/Windows/Fonts/Deng.ttf".to_string(),
            ],
            vec![
                "C:/Windows/Fonts/malgun.ttf".to_string(),
                "C:/Windows/Fonts/malgunbd.ttf".to_string(),
                "C:/Windows/Fonts/batang.ttf".to_string(),
                "C:/Windows/Fonts/gulim.ttc".to_string(),
            ],
            vec![
                "C:/Windows/Fonts/YuGothM.ttc".to_string(),
                "C:/Windows/Fonts/meiryo.ttc".to_string(),
            ],
        ]
    } else {
        let mut cjk = Vec::new();
        if let Ok(appdir) = std::env::var("APPDIR") {
            cjk.push(format!("{}/usr/share/fonts/wqy-zenhei.ttc", appdir));
        }
        cjk.extend([
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".to_string(),
            "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf".to_string(),
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc".to_string(),
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc".to_string(),
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc".to_string(),
        ]);
        // 文泉驿只覆盖中日韩汉字，不含完整 Hangul；NotoSansCJK 才覆盖韩文。
        // 把 NotoSansCJK 排在文泉驿前面，并在后面单独补一个韩文字体回退。
        vec![
            cjk,
            vec![
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".to_string(),
                "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc".to_string(),
                "/usr/share/fonts/truetype/unfonts-core/UnDotum.ttf".to_string(),
                "/usr/share/fonts/truetype/nanum/NanumGothic.ttf".to_string(),
            ],
        ]
    };

    let mut loaded: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (group_idx, group) in groups.iter().enumerate() {
        for path in group {
            if seen.iter().any(|p| p == path) {
                continue;
            }
            if let Ok(bytes) = std::fs::read(path) {
                let name = format!("cjk-{group_idx}");
                fonts.font_data.insert(
                    name.clone(),
                    std::sync::Arc::new(egui::FontData::from_owned(bytes)),
                );
                loaded.push(name);
                seen.push(path.clone());
                break;
            }
        }
    }

    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let list = fonts.families.entry(family).or_default();
        list.splice(0..0, loaded.iter().cloned());
    }

    if std::env::var_os("HWPLAYER_DEBUG").is_some() {
        eprintln!("[font] loaded {} fallback font(s): {}", loaded.len(), loaded.join(", "));
    }

    ctx.set_fonts(fonts);
}
