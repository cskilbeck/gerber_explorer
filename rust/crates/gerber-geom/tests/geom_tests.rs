use gerber_geom::*;
use gerber_lib::{GerberFile, Rect, Vec2d};

#[test]
fn test_sdf_stencil_picking_and_mask() {
    let gbr = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,2.0*%\n%ADD11R,4.0X2.0*%\nD10*\nX0Y0D03*\nX0Y0D02*\nX10000000Y0D01*\nD11*\nX20000000Y5000000D03*\nG36*\nX0Y10000000D02*\nX10000000Y10000000D01*\nX10000000Y20000000D01*\nX5000000Y15000000D01*\nX0Y20000000D01*\nX0Y10000000D01*\nG37*\nM02*\n";
    let mut file = GerberFile::new();
    file.parse_memory(gbr).unwrap();

    let mut geom = LayerGeometry::build(&file, true);
    assert!(geom.has_geometry());
    assert!(geom.has_stencil_regions); // concave 5-vertex region uses stencil-then-cover
    assert!(!geom.sdf_primitives.is_empty());
    assert!(!geom.fill_indices.is_empty());
    assert!(geom.got_mask && !geom.mask.is_empty());

    // Exact picking on circle at (0,0), capsule at (5,0), rectangle at (20,5), concave region at (2,12)
    assert!(!geom.find_entities_at_point(Vec2d::new(0.0, 0.0)).is_empty());
    assert!(!geom.find_entities_at_point(Vec2d::new(5.0, 0.0)).is_empty());
    assert!(!geom.find_entities_at_point(Vec2d::new(20.0, 5.0)).is_empty());
    assert!(!geom.find_entities_at_point(Vec2d::new(2.0, 12.0)).is_empty());
    // Concave notch at (5, 19) is outside the V-shaped region
    assert!(geom.find_entities_at_point(Vec2d::new(5.0, 19.0)).is_empty());

    // Box selection
    let touched = geom.flag_touching_entities(
        Rect::new(-2.0, -2.0, 12.0, 2.0),
        entity_flags::ALL_SELECT,
        entity_flags::HOVERED,
    );
    assert!(touched >= 2);
    geom.select_hovered_entities();
    assert!(geom.sync_entity_flags());
}

#[test]
fn test_real_profile_outline_masks() {
    for name in ["wch554g_Profile.gbr", "clock_Profile.gbr"] {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../gerber_test_files")
            .join(name);
        let mut file = GerberFile::new();
        file.parse_file(&path).unwrap();
        let geom = LayerGeometry::build(&file, true);
        eprintln!(
            "{name}: layer_type={:?} ({}), sdf={}, contours={}, got_mask={}, mask_verts={}, mask_indices={}",
            file.layer_type,
            file.layer_type.name(),
            geom.sdf_primitives.len(),
            geom.pick_contours.len(),
            geom.got_mask,
            geom.mask.vertices.len(),
            geom.mask.indices.len()
        );
        assert!(
            file.layer_type.is_band(gerber_lib::LayerType::OUTLINE)
                || file.layer_type.is_band(gerber_lib::LayerType::BOARD),
            "{name} should classify as outline/board, got {:?}",
            file.layer_type
        );
        assert!(geom.got_mask, "{name} should build outline mask");
        assert!(!geom.mask.indices.is_empty(), "{name} mask should have triangles");
    }
}
