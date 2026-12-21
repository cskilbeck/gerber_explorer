use std::sync::Arc;

use craft_host::target::{Backend, ShellInfo};
use craft_theme::{RadiusSeed, ShapeSeed, Size, ThemeDef, builtins};
use craft_ui::runtime::InstallSpec;
use craft_ui::runtime::env::{RootEnv, SystemReader, WindowKey};
use craft_ui::runtime::frame::{FrameInput, FrameOutput};
use craft_ui::shell::{AppShell, embed};
use craft_window::Prefix;
use craft_window::policy::{TitleBarPref, decide_for};
use gerber_app::AppState;
use gerber_ui::chrome::dialogs_ui;
use gerber_ui::i18n::I18n;
use gerber_ui::icons::build_ui_fonts;

fn build_test_theme() -> Arc<ThemeDef> {
    let base = builtins()
        .iter()
        .find(|t| t.id.as_str() == "craft.pro")
        .unwrap_or(&builtins()[0]);
    let mut theme = base.clone();
    let rounded_buttons = ShapeSeed {
        radius: Some(RadiusSeed {
            button: Some(4.0),
            control: Some(3.0),
            ..Default::default()
        }),
        radius_offset: None,
        edge: None,
        knob: None,
        wells: None,
    };
    theme.shape = Some(match theme.shape {
        Some(existing) => rounded_buttons.over(existing),
        None => rounded_buttons,
    });
    Arc::new(theme)
}

fn find_vertical_scrollbars(shapes: &[egui::epaint::ClippedShape]) -> Vec<egui::Rect> {
    let mut bars = Vec::new();
    fn visit(shape: &egui::Shape, bars: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Rect(r) => {
                let sz = r.rect.size();
                if sz.x >= 1.5 && sz.x <= 16.0 && sz.y >= 100.0 {
                    bars.push(r.rect);
                }
            }
            egui::Shape::Vec(v) => {
                for s in v {
                    visit(s, bars);
                }
            }
            _ => {}
        }
    }
    for cs in shapes {
        visit(&cs.shape, &mut bars);
    }
    bars
}

#[test]
fn preferences_dialog_has_no_redundant_scrollbar_at_fractional_dpi() {
    for &(w, h, ppp) in &[
        (1280.0_f32, 720.0_f32, 1.0_f32),
        (1280.0, 720.0, 1.1),
        (1280.0, 720.0, 1.15),
        (1280.0, 720.0, 1.25),
        (1280.0, 720.0, 1.33),
        (1280.0, 720.0, 1.5),
        (1280.0, 720.0, 1.75),
        (1280.0, 720.0, 2.0),
        (1536.0, 864.0, 1.25),
    ] {
        let ctx = egui::Context::default();
        let frame_decision =
            decide_for(Prefix::default(), Backend::from_env(), TitleBarPref::Integrated);
        let shell_info = ShellInfo::default().backend(Backend::from_env());
        let window_system: Arc<dyn craft_window::system::WindowSystem> =
            Arc::new(craft_window::system::SystemWindows);
        let install = InstallSpec::new(shell_info, window_system)
            .system(SystemReader::start(|| {}))
            .frame(frame_decision)
            .app_id("gerber-viewer-test".to_string());
        let ui_fonts = build_ui_fonts("en");
        embed::install(&ctx, install, &ui_fonts).expect("install");
        build_ui_fonts("en").stack().install(&ctx);

        let mut root_env = RootEnv::new().library_theme(build_test_theme());
        root_env.density = Size::Compact;

        let mut state = AppState::new();
        state.show_preferences = true;
        let i18n = I18n::new("en");
        let msaa = vec![1, 4];

        let mut bars = Vec::new();
        for _ in 0..6 {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h))),
                ..Default::default()
            };
            raw.viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(ppp);
            let root = root_env.clone();
            embed::before_input(&ctx, |_output: FrameOutput| FrameInput::new(root));
            let mut out = ctx.run_ui(raw, |ui| {
                embed::logic(ui.ctx(), || embed::CloseDecision::Close);
                let mut dummy = ();
                AppShell::new(WindowKey::main())
                    .title_bar(|_| None, |ui, _, _: &mut ()| {
                        ui.label("Title");
                    })
                    .options_bar(true, |_| None, |ui, _, _: &mut ()| {
                        ui.label("Tools");
                    })
                    .status(true, |_| None, |ui, _, _: &mut ()| {
                        ui.label("Status");
                    })
                    .body_label("Gerber Viewer")
                    .body(|ui, _, _: &mut ()| {
                        ui.label("Canvas");
                    })
                    .show(ui, &mut dummy);
                dialogs_ui(ui, &mut state, &i18n, &msaa);
            });
            out.textures_delta.clear();
            bars = find_vertical_scrollbars(&out.shapes);
        }
        assert!(
            bars.is_empty(),
            "redundant vertical scrollbar detected at {w}x{h} @ {ppp}x: {bars:?}"
        );
    }
}
