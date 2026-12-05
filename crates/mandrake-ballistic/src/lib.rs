pub mod app;
pub mod camera;
pub mod catalog;
pub mod data_dir;
pub mod defaults;
pub mod importers;
pub mod launch;
pub mod map_script;
pub mod mesh_edit;
pub mod mesh_editor;
pub mod mesh_header_editor;
pub mod os_dialog;
pub mod overlays;
pub mod picking;
pub mod project;
pub mod scene;
pub mod tag_editors;
pub mod txst_editor;
pub mod undo;
pub mod viewport;

use std::path::PathBuf;

use crate::app::BallisticApp;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BallisticCli {
    pub m3_data: Option<PathBuf>,
    pub plugin: Option<PathBuf>,
}

pub fn parse_cli(args: impl IntoIterator<Item = String>) -> Result<BallisticCli, String> {
    let mut cli = BallisticCli::default();
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--m3-data" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--m3-data requires a directory path".to_owned())?;
                cli.m3_data = Some(PathBuf::from(val));
            }
            "--plugin" => {
                let val = iter
                    .next()
                    .ok_or_else(|| "--plugin requires a .tag file path".to_owned())?;
                cli.plugin = Some(PathBuf::from(val));
            }
            "-h" | "--help" => {
                return Err(
                    "Usage: mandrake-ballistic [--m3-data DIR] [--plugin FILE.tag]".to_owned(),
                );
            }
            other => {
                return Err(format!("Unknown argument: {other}"));
            }
        }
    }
    Ok(cli)
}

pub fn run() -> anyhow::Result<()> {
    let cli = parse_cli(std::env::args()).map_err(|msg| anyhow::anyhow!("{msg}"))?;

    let mut wgpu_options = egui_wgpu::WgpuConfiguration::default();
    if let egui_wgpu::WgpuSetup::CreateNew(ref mut setup) = wgpu_options.wgpu_setup {
        setup.power_preference = wgpu::PowerPreference::HighPerformance;
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        viewport: egui::ViewportBuilder::default()
            .with_title("Mandrake Ballistic — Myth III Map Editor")
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([960.0, 620.0]),
        ..Default::default()
    };

    let m3_data = cli.m3_data;
    let plugin = cli.plugin;
    eframe::run_native(
        "Mandrake Ballistic",
        options,
        Box::new(move |cc| {
            BallisticApp::configure_style(&cc.egui_ctx);
            Ok(Box::new(BallisticApp::new_with_wgpu(
                m3_data,
                plugin,
                cc.wgpu_render_state.clone(),
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("Ballistic UI error: {e}"))
}
