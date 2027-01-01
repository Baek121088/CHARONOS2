#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod analysis;
mod annotation;
mod app;
mod audio;
mod canvas;
mod channel;
mod chrome;
mod controls;
mod deck;
mod dialog;
mod dock;
mod download;
mod export;
mod frames;
mod grid;
mod home;
mod lang;
mod library;
mod mask;
mod media;
mod menu;
mod motion;
mod net;
mod onion;
mod package;
mod palette;
mod playback;
mod playblast;
mod playblast_render;
mod project;
mod rich;
mod scrub;
mod settings;
mod setup;
mod shortcuts;
mod streaming_audio;
mod system;
mod timeline;
mod update;
mod upscale;
mod visual;
mod window;
mod ytdlp;

use eframe::egui;
use std::path::PathBuf;

const MAIN_TITLE: &str = concat!("CHARONOS v", env!("CARGO_PKG_VERSION"));

fn main() {
    lang::set(lang::Language::of_system());
    explain_crashes();
    if let Err(error) = run() {
        // Without a console the program would just not open, and nobody would know why.
        let text = lang::tr(
            "화면을 열 수 없습니다. 그래픽 드라이버를 업데이트한 뒤 다시 실행하세요. CHARONOS에는 OpenGL 2.0 이상이 필요합니다.",
        );
        system::message(update::NAME, &format!("{text}\n\n{error}"));
        std::process::exit(1);
    }
}

/// Say it when the program ends by a mistake of its own. Work in the background reports its
/// mistakes to the window.
fn explain_crashes() {
    let before = std::panic::take_hook();
    let main = std::thread::current().id();
    std::panic::set_hook(Box::new(move |panic| {
        before(panic);
        if std::thread::current().id() == main {
            let text = lang::tr("예기치 않은 문제로 CHARONOS를 닫습니다.");
            system::message(update::NAME, &format!("{text}\n\n{panic}"));
        }
    }));
}

fn run() -> eframe::Result {
    let mut args = std::env::args_os().skip(1);
    let mut capture_path = None;
    let mut startup_files = Vec::new();
    while let Some(argument) = args.next() {
        if argument == "--capture-preview" {
            capture_path = args.next().map(PathBuf::from);
        } else {
            startup_files.push(PathBuf::from(argument));
        }
    }
    if startup_files
        .first()
        .is_some_and(|first| first == setup::UNINSTALL)
    {
        return setup::uninstall(startup_files.into_iter().nth(1));
    }
    let program = std::env::current_exe().ok();
    if let Some(package) = program.as_deref().and_then(setup::Package::find) {
        return setup::install(package);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1380.0, 842.0])
            .with_min_inner_size([930.0, 640.0])
            .with_icon(app::app_icon())
            .with_decorations(false),
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        MAIN_TITLE,
        options,
        Box::new(|creation| {
            creation.egui_ctx.set_embed_viewports(false);
            window::keep_frameless(creation);
            std::thread::spawn(setup::note_version);
            Ok(Box::new(app::Prototype::new(
                &creation.egui_ctx,
                capture_path,
                startup_files,
            )))
        }),
    )
}
