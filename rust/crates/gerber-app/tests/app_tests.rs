use gerber_app::{
    AppCommand, AppState, BoardView, CameraState, CurveQuality, MapResolution, OrbitMode,
    ProjectionMode, Settings, SoldermaskPreset, SurfaceFinish, ThemePreference, Units, View3dMode,
};
use gerber_lib::{Rect, Vec2d};

#[test]
fn camera_roundtrip_and_zoom_clamping() {
    let mut cam = CameraState {
        viewport_size: Vec2d::new(1000.0, 800.0),
        view_rect: Rect::new(-10.0, -5.0, 90.0, 75.0),
        ..Default::default()
    };

    let vp = Vec2d::new(320.0, 610.0);
    let world = cam.world_pos_from_viewport_pos(vp);
    let back = cam.viewport_pos_from_world_pos(world);
    assert!((back.x - vp.x).abs() < 1e-9);
    assert!((back.y - vp.y).abs() < 1e-9);

    // Flip X and Y preserve round-trip between viewport and board space
    cam.board_center = Vec2d::new(20.0, 30.0);
    cam.flip_xy = Vec2d::new(-1.0, -1.0);
    let board = cam.board_pos_from_viewport_pos(vp);
    let expected = cam
        .board_center
        .add(world.subtract(cam.board_center).multiply(cam.flip_xy));
    assert!((board.x - expected.x).abs() < 1e-9);
    assert!((board.y - expected.y).abs() < 1e-9);

    // Zooming repeatedly should remain finite and non-degenerate
    let anchor = cam.world_pos_from_viewport_pos(vp);
    for _ in 0..50 {
        cam.zoom_at_point(anchor, 0.5);
    }
    assert!(cam.view_rect.width().is_finite() && cam.view_rect.width() > 0.0);
    for _ in 0..50 {
        cam.zoom_at_point(anchor, 2.0);
    }
    assert!(cam.view_rect.width().is_finite() && cam.view_rect.width() > 0.0);
}

#[test]
fn settings_roundtrip_and_malformed_json_fallback() {
    let s = Settings {
        theme: ThemePreference::Light as i32,
        units: Units::Inch as i32,
        multisamples: 8,
        outline_width: 3.25,
        language: "ja".to_string(),
        ..Default::default()
    };

    let tmp = std::env::temp_dir().join("gerber_viewer_test_settings.json");
    s.save_to_path(&tmp).expect("save settings");
    let loaded = Settings::load_from_path(&tmp).expect("load settings");
    assert_eq!(ThemePreference::from_i32(loaded.theme), ThemePreference::Light);
    assert_eq!(loaded.units_enum(), Units::Inch);
    assert_eq!(loaded.multisamples, 8);
    assert!((loaded.outline_width - 3.25).abs() < 1e-6);
    assert_eq!(loaded.language, "ja");

    // Malformed JSON should safely return None (caller falls back to default)
    std::fs::write(&tmp, "{not valid json!!!").expect("write bad json");
    assert!(Settings::load_from_path(&tmp).is_none());

    // Verify 3D settings round-trip through AppState::save_settings_to / LoadSettingsFrom
    let mut state = AppState::new_empty();
    state.dispatch(AppCommand::Set3dView(true));
    state.dispatch(AppCommand::Set3dMode(View3dMode::Model));
    state.dispatch(AppCommand::Set3dCurveQuality(CurveQuality::Ultra));
    state.dispatch(AppCommand::Set3dSoldermask(SoldermaskPreset::FromLayer));
    state.dispatch(AppCommand::Set3dFinish(SurfaceFinish::HaslSilver));
    state.dispatch(AppCommand::Set3dMapResolution(MapResolution::High4096));
    state.dispatch(AppCommand::Set3dOrbitMode(OrbitMode::Freeform));
    state.dispatch(AppCommand::Set3dProjection(ProjectionMode::Orthographic));
    state.dispatch(AppCommand::Set3dThickness(2.0));
    state.view3d.settings.show_paste = true;
    state.view3d.settings.explode_mm = 4.5;
    state.save_settings_to(&tmp, false);

    let mut reloaded = AppState::new_empty();
    reloaded.dispatch(AppCommand::LoadSettingsFrom(tmp.clone()));
    assert!(reloaded.view3d.enabled);
    assert_eq!(reloaded.view3d.settings.mode, View3dMode::Model);
    assert_eq!(reloaded.view3d.settings.curve_quality, CurveQuality::Ultra);
    assert_eq!(reloaded.view3d.settings.soldermask, SoldermaskPreset::FromLayer);
    assert_eq!(reloaded.view3d.settings.finish, SurfaceFinish::HaslSilver);
    assert_eq!(reloaded.view3d.settings.map_resolution, MapResolution::High4096);
    assert_eq!(reloaded.view3d.settings.orbit_mode, OrbitMode::Freeform);
    assert_eq!(reloaded.view3d.camera.orbit_mode, OrbitMode::Freeform);
    assert_eq!(reloaded.view3d.settings.projection, ProjectionMode::Orthographic);
    assert_eq!(reloaded.view3d.camera.projection, ProjectionMode::Orthographic);
    assert!((reloaded.view3d.settings.thickness_mm - 2.0).abs() < 1e-4);
    assert!(reloaded.view3d.settings.show_paste);
    assert!((reloaded.view3d.settings.explode_mm - 4.5).abs() < 1e-4);

    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn app_state_commands_and_loading_real_gerber() {
    let mut state = AppState::new_empty();
    assert_eq!(state.layers.len(), 0);

    state.dispatch(AppCommand::ToggleFlipX);
    assert_eq!(state.camera.flip_xy.x, -1.0);
    state.dispatch(AppCommand::ToggleFlipY);
    assert_eq!(state.camera.flip_xy.y, -1.0);
    state.dispatch(AppCommand::ToggleWireframe);
    assert!(state.settings.wireframe);
    state.dispatch(AppCommand::SetBoardView(BoardView::Top));
    assert_eq!(state.settings.board_view_enum(), BoardView::Top);
    state.dispatch(AppCommand::SetUnits(Units::Inch));
    assert_eq!(state.settings.units_enum(), Units::Inch);

    // Open a real Gerber file via background JobPool and poll until loaded
    let sample = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../gerber_test_files/2-13-2_Polarities_and_Apertures.gbr");
    assert!(sample.exists(), "sample gerber file must exist");
        state.dispatch(AppCommand::OpenFiles(vec![sample]));
        let start = std::time::Instant::now();
        while state.layers.is_empty() && start.elapsed().as_secs() < 5 {
            state.poll_jobs();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(state.layers.len(), 1);
        assert!(!state.layers[0].geom.entities.is_empty());
        assert!(state.layers[0].visible);

        // Close all layers
        state.dispatch(AppCommand::CloseAllLayers);
        assert!(state.layers.is_empty());
        assert_eq!(state.removed_gpu_layers.len(), 1);
}

#[test]
fn step_export_includes_hidden_classified_layers_and_excludes_unclassified() {
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../gerber_test_files");
    let mut state = AppState::new_empty();
    let files = vec![
        ("wch554g_Profile.gbr".to_owned(), std::fs::read(base.join("wch554g_Profile.gbr")).unwrap()),
        ("wch554g_Copper_Signal_Bot.gbr".to_owned(), std::fs::read(base.join("wch554g_Copper_Signal_Bot.gbr")).unwrap()),
        ("wch554g_Soldermask_Bot.gbr".to_owned(), std::fs::read(base.join("wch554g_Soldermask_Bot.gbr")).unwrap()),
        // Unclassified layer that must be excluded from STEP export
        ("unclassified_notes.gbr".to_owned(), b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,2.0*%\nD10*\nX5000000Y5000000D03*\nM02*\n".to_vec()),
    ];
    state.dispatch(AppCommand::OpenMemoryFiles(files));
    let start = std::time::Instant::now();
    while state.layers.len() < 4 && start.elapsed().as_secs() < 5 {
        state.poll_jobs();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(state.layers.len(), 4);

    // Hide EVERY layer so we prove STEP export ignores visibility
    for l in &mut state.layers {
        l.visible = false;
    }

    state.dispatch(AppCommand::Set3dView(true));
    state.dispatch(AppCommand::Set3dMode(View3dMode::Model));
    let out_path = std::env::temp_dir().join("gerber_viewer_test_all_classified.step");
    let _ = std::fs::remove_file(&out_path);
    state.dispatch(AppCommand::ExportStep {
        out_path: out_path.clone(),
    });

    let start = std::time::Instant::now();
    while !out_path.exists() && start.elapsed().as_secs() < 10 {
        state.poll_jobs();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // Wait until status finishes updating
    while state.jobs.active_jobs() > 0 && start.elapsed().as_secs() < 10 {
        state.poll_jobs();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    state.poll_jobs();

    let text = std::fs::read_to_string(&out_path).expect("read exported STEP");
    assert!(text.starts_with("ISO-10303-21;"));
    assert!(text.contains("'FR4_Core'"), "STEP must contain FR4_Core even when hidden");
    assert!(text.contains("'Bottom_Soldermask'"), "STEP must contain Bottom_Soldermask even when hidden");
    assert!(text.contains("'Bottom_Copper'") || text.contains("'Bottom_Pads'"), "STEP must contain bottom copper/pads even when hidden");
    assert!(!text.contains("'Top_Copper'"), "unclassified layer must NOT leak into Top_Copper");
    assert!(!text.contains("'Top_Silkscreen'"), "unclassified layer must NOT leak into Top_Silkscreen");
    let _ = std::fs::remove_file(&out_path);
}
