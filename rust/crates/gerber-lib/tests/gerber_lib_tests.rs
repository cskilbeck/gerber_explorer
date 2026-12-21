use std::path::PathBuf;

use gerber_lib::*;

fn approx_eq(a: f64, b: f64, eps: f64) -> bool {
    a.is_finite() && b.is_finite() && (a - b).abs() <= eps
}

struct CountingDrawer {
    fill_calls: usize,
    total_elements: usize,
    non_finite_elements: usize,
    drawn_bounds: Rect,
}

impl Default for CountingDrawer {
    fn default() -> Self {
        Self {
            fill_calls: 0,
            total_elements: 0,
            non_finite_elements: 0,
            drawn_bounds: Rect::INVERTED_SENTINEL,
        }
    }
}

impl GerberDraw for CountingDrawer {
    fn fill_elements(
        &mut self,
        elements: &[GerberDrawElement],
        _polarity: GerberPolarity,
        _net: &GerberNet,
    ) -> GerberResult {
        self.fill_calls += 1;
        self.total_elements += elements.len();
        for el in elements {
            match *el {
                GerberDrawElement::Line { start, end } => {
                    if !start.x.is_finite()
                        || !start.y.is_finite()
                        || !end.x.is_finite()
                        || !end.y.is_finite()
                    {
                        self.non_finite_elements += 1;
                    } else {
                        self.drawn_bounds.expand_to_contain(start);
                        self.drawn_bounds.expand_to_contain(end);
                    }
                }
                GerberDrawElement::Arc {
                    center,
                    start_degrees,
                    end_degrees,
                    radius,
                } => {
                    if !center.x.is_finite()
                        || !center.y.is_finite()
                        || !start_degrees.is_finite()
                        || !end_degrees.is_finite()
                        || !radius.is_finite()
                        || radius < 0.0
                    {
                        self.non_finite_elements += 1;
                    } else {
                        let r = get_arc_extents(center, radius, start_degrees, end_degrees);
                        self.drawn_bounds.expand_to_contain(r.min_pos);
                        self.drawn_bounds.expand_to_contain(r.max_pos);
                    }
                }
            }
        }
        Ok(())
    }
}

#[test]
fn test_math_2d() {
    let rot = Matrix::rotate_around(90.0, Vec2d::new(10.0, 5.0));
    let pivot = transform_point(&rot, Vec2d::new(10.0, 5.0));
    assert!(approx_eq(pivot.x, 10.0, 1e-4) && approx_eq(pivot.y, 5.0, 1e-4));
    let p = transform_point(&rot, Vec2d::new(11.0, 5.0));
    assert!(approx_eq(p.x, 10.0, 1e-4) && approx_eq(p.y, 6.0, 1e-4));

    let m = Matrix::multiply(
        &Matrix::translate(Vec2d::new(3.5, -7.25)),
        &Matrix::multiply(&Matrix::rotate(37.0), &Matrix::scale(Vec2d::new(2.0, 0.5))),
    );
    let inv = Matrix::invert(&m);
    let id = Matrix::multiply(&m, &inv);
    assert!(approx_eq(id.a, 1.0, 1e-4));
    assert!(approx_eq(id.b, 0.0, 1e-4));
    assert!(approx_eq(id.c, 0.0, 1e-4));
    assert!(approx_eq(id.d, 1.0, 1e-4));
    assert!(approx_eq(id.x, 0.0, 1e-4));
    assert!(approx_eq(id.y, 0.0, 1e-4));

    let singular = Matrix::new(0.0, 0.0, 0.0, 0.0, 5.0, 6.0);
    let singular_inv = Matrix::invert(&singular);
    assert!(approx_eq(singular_inv.a, 1.0, 1e-4) && approx_eq(singular_inv.d, 1.0, 1e-4));

    let ccw = get_arc_extents(Vec2d::ZERO, 10.0, 0.0, 180.0);
    assert!(approx_eq(ccw.min_pos.x, -10.0, 1e-4) && approx_eq(ccw.max_pos.x, 10.0, 1e-4));
    assert!(approx_eq(ccw.min_pos.y, 0.0, 1e-4) && approx_eq(ccw.max_pos.y, 10.0, 1e-4));

    let cw = get_arc_extents(Vec2d::ZERO, 10.0, 180.0, 0.0);
    assert!(approx_eq(cw.min_pos.x, -10.0, 1e-4) && approx_eq(cw.max_pos.x, 10.0, 1e-4));
    assert!(approx_eq(cw.min_pos.y, 0.0, 1e-4) && approx_eq(cw.max_pos.y, 10.0, 1e-4));

    let cw_bottom = get_arc_extents(Vec2d::ZERO, 10.0, 0.0, -180.0);
    assert!(approx_eq(cw_bottom.min_pos.y, -10.0, 1e-4) && approx_eq(cw_bottom.max_pos.y, 0.0, 1e-4));

    assert!(Rect::INVERTED_SENTINEL.is_empty_rect());
    assert!(Rect::new(0.0, 0.0, 0.0, 0.0).is_empty_rect());
    assert!(Rect::new(5.0, 5.0, 2.0, 2.0).is_empty_rect());
    let unit = Rect::new(0.0, 0.0, 1.0, 1.0);
    assert!(!unit.is_empty_rect());

    let nan_rect = Rect::new(f64::NAN, 0.0, 1.0, 1.0);
    assert!(!nan_rect.overlaps_rect(&unit));
    assert!(!unit.overlaps_rect(&nan_rect));
    assert!(!line_intersects_rect(&nan_rect, Vec2f::new(0.0, 0.0), Vec2f::new(1.0, 1.0)));
    assert!(!line_intersects_rect(&unit, Vec2f::new(f32::NAN, 0.0), Vec2f::new(1.0, 1.0)));
    assert!(line_intersects_rect(&unit, Vec2f::new(-1.0, 0.5), Vec2f::new(2.0, 0.5)));
}

#[test]
fn test_reader() {
    let mut r = GerberReader::default();
    assert!(r.open_memory(b"-12.345").is_ok());
    let (d, len) = r.get_double().unwrap();
    assert!(approx_eq(d, -12.345, 1e-6));
    assert_eq!(len, 6);
    assert!(r.eof());

    assert!(r.open_memory(b"NaN").is_ok());
    assert!(r.get_double().is_err());

    assert!(r.open_memory(b"inf").is_ok());
    assert!(r.get_double().is_err());

    assert!(r.open_memory(b"123456789012").is_ok());
    assert_eq!(r.get_int64().unwrap().0, 123_456_789_012);

    assert!(r.open_memory(b"99999999999999999999999").is_ok());
    assert!(r.get_int64().is_err());

    assert!(r.open_memory(&[0xFF, 0x80]).is_ok());
    assert_eq!(r.read_short(2).unwrap(), 0xFF80);

    assert!(r.open_memory(b"abc").is_ok());
    r.skip(100);
    assert!(r.eof());
    assert_eq!(r.file_pos, 3);
    r.rewind(100);
    assert_eq!(r.file_pos, 0);

    let tokens = tokenize("a,,b,", ",", TokenizeOption::KeepEmpty);
    assert_eq!(tokens, vec!["a", "", "b", ""]);
}

#[test]
fn test_macros_and_expressions() {
    let expr_gbr = b"%FSLAX26Y26*%\n%MOMM*%\n%AMTESTM*\n1,1,2x(3+4-5),0,0*%\n%ADD10TESTM*%\nD10*\nX0Y0D03*\nM02*\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(expr_gbr).is_ok());
    let mut drawer = CountingDrawer::default();
    assert!(f.draw(&mut drawer).is_ok());
    assert!(drawer.fill_calls > 0 && drawer.non_finite_elements == 0);
    assert!(approx_eq(drawer.drawn_bounds.width(), 4.0, 0.05));
    assert!(approx_eq(drawer.drawn_bounds.height(), 4.0, 0.05));

    let bad_paren = b"%FSLAX26Y26*%\n%MOMM*%\n%AMBADP*\n1,1,2x(3+4,0,0*%\n%ADD10BADP*%\nD10*\nX0Y0D03*\nM02*\n";
    assert!(GerberFile::new().parse_memory(bad_paren).is_err());

    let div_zero = b"%FSLAX26Y26*%\n%MOMM*%\n%AMDIVZ*\n1,1,1/0,0,0*%\n%ADD10DIVZ*%\nD10*\nX0Y0D03*\nM02*\n";
    assert!(GerberFile::new().parse_memory(div_zero).is_err());

    let huge_var = b"%FSLAX26Y26*%\n%MOMM*%\n%AMDOS*\n$2000000000=1*\n1,1,$1,0,0*%\n%ADD10DOS,1.0*%\nD10*\nX0Y0D03*\nM02*\n";
    assert!(GerberFile::new().parse_memory(huge_var).is_err());

    let outline = b"%FSLAX26Y26*%\n%MOMM*%\n%AMTRI*\n4,1,3,0,0,2,0,1,2,0,0,0*%\n%ADD10TRI*%\nD10*\nX0Y0D03*\nM02*\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(outline).is_ok());
    let mut drawer = CountingDrawer::default();
    assert!(f.draw(&mut drawer).is_ok());
    assert!(approx_eq(drawer.drawn_bounds.width(), 2.0, 0.05));
    assert!(approx_eq(drawer.drawn_bounds.height(), 2.0, 0.05));

    let bad_outline = b"%FSLAX26Y26*%\n%MOMM*%\n%AMBADTRI*\n4,1,-5,0,0,1,0,0,1,0*%\n%ADD10BADTRI*%\nD10*\nX0Y0D03*\nM02*\n";
    assert!(GerberFile::new().parse_memory(bad_outline).is_err());
}

#[test]
fn test_gerber_parser_regressions() {
    let midfile = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\nX1000000Y1000000D03*\n%ADD11C,2.0*%\nG36*\nX5000000Y5000000D02*\nX7000000Y5000000D01*\nX7000000Y7000000D01*\nX5000000Y7000000D01*\nX5000000Y5000000D01*\nG37*\nX10000000Y10000000D03*\nM02*\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(midfile).is_ok());
    let mut drawer = CountingDrawer::default();
    assert!(f.draw(&mut drawer).is_ok());
    assert_eq!(drawer.fill_calls, 3);

    let stray_g37 = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\nG37*\nM02*\n";
    assert!(GerberFile::new().parse_memory(stray_g37).is_err());

    let poly = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10P,4.0X6X30X1.0*%\nD10*\nX0Y0D03*\nM02*\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(poly).is_ok());
    let mut drawer = CountingDrawer::default();
    assert!(f.draw(&mut drawer).is_ok());
    assert!(drawer.fill_calls >= 1);

    let bad_poly = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10P,4.0X999999*%\nD10*\nX0Y0D03*\nM02*\n";
    assert!(GerberFile::new().parse_memory(bad_poly).is_err());

    let sq_arc = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,0.5*%\nD10*\nG74*\nG03*\nX10000000Y0D02*\nX0Y10000000I10000000J0D01*\nM02*\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(sq_arc).is_ok());
    let mut drawer = CountingDrawer::default();
    assert!(f.draw(&mut drawer).is_ok());
    assert!(drawer.fill_calls >= 1);

    let attr_gbr = b"%TF.FileFunction,Soldermask,Top*%\n%TO.AperFunction,SMDPad*%\n%TD*%\n%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,1.0*%\nD10*\nX0Y0D03*\nM02*\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(attr_gbr).is_ok());
    assert!(f.attributes.is_empty());
    assert!(f.file_attributes.contains_key("FileFunction"));
    assert_eq!(f.layer_type, LayerType::SOLDERMASK_TOP);
}

#[test]
fn test_excellon_drill() {
    let drill = b"; Drill test file\n; Second comment\nM48\nMETRIC,TZ\nT1C1.0\n%\nT01X10.5Y-5.25\nG00X0.0Y0.0\nM15\nG01X5.0Y0.0\nX5.0Y5.0\nM16\nM30\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(drill).is_ok());
    assert_eq!(f.layer_type, LayerType::DRILL);
    let mut drawer = CountingDrawer::default();
    assert!(f.draw(&mut drawer).is_ok());
    assert!(drawer.fill_calls >= 3);
    assert!(drawer.drawn_bounds.max_pos.x >= 10.9);
    assert!(drawer.drawn_bounds.min_pos.y <= -5.7);

    let bad_drill = b"M48\n;FILE_FORMAT=99:99\nMETRIC\nT1C1.0\n%\nT1\nX100Y100\nM30\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(bad_drill).is_ok());
    let mut drawer = CountingDrawer::default();
    assert!(f.draw(&mut drawer).is_ok());
    assert_eq!(drawer.non_finite_elements, 0);
}

#[test]
fn test_analytic_hooks_holes_moire_thermal_sr_and_blocks() {
    // Analytic hooks
    struct AnalyticCounter {
        circles: usize,
        capsules: usize,
        arcs: usize,
        contours: usize,
    }
    impl GerberDraw for AnalyticCounter {
        fn fill_elements(&mut self, _: &[GerberDrawElement], _: GerberPolarity, _: &GerberNet) -> GerberResult {
            self.contours += 1;
            Ok(())
        }
        fn draw_analytic_circle(&mut self, _: Vec2d, _: f64, _: GerberPolarity, _: &GerberNet) -> Option<GerberResult> {
            self.circles += 1;
            Some(Ok(()))
        }
        fn draw_analytic_capsule(&mut self, _: Vec2d, _: Vec2d, _: f64, _: GerberPolarity, _: &GerberNet) -> Option<GerberResult> {
            self.capsules += 1;
            Some(Ok(()))
        }
        fn draw_analytic_arc(&mut self, _: Vec2d, _: f64, _: f64, _: f64, _: f64, _: GerberPolarity, _: &GerberNet) -> Option<GerberResult> {
            self.arcs += 1;
            Some(Ok(()))
        }
    }
    let gbr = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,1.0*%\n%ADD11O,3.0X1.0*%\n%ADD12R,2.0X1.0*%\nD10*\nX0Y0D03*\nX0Y0D02*\nX5000000Y0D01*\nG75*\nG03*\nX0Y5000000I-5000000J0D01*\nG01*\nD11*\nX10000000Y0D03*\nD12*\nX15000000Y0D03*\nM02*\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(gbr).is_ok());
    let mut ac = AnalyticCounter { circles: 0, capsules: 0, arcs: 0, contours: 0 };
    assert!(f.draw(&mut ac).is_ok());
    assert_eq!((ac.circles, ac.capsules, ac.arcs, ac.contours), (1, 2, 1, 1));

    // Step & Repeat
    let sr = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,1.0*%\n%SRX3Y2I5.0J4.0*%\nD10*\nX0Y0D03*\n%SR*%\nX20000000Y0D03*\nM02*\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(sr).is_ok());
    let mut d = CountingDrawer::default();
    assert!(f.draw(&mut d).is_ok());
    assert_eq!(d.fill_calls, 7);
    assert!(approx_eq(d.drawn_bounds.max_pos.x, 20.5, 0.05));
    assert!(approx_eq(d.drawn_bounds.max_pos.y, 4.5, 0.05));

    // Nested %AB blocks + %LM/%LR/%LS + %LPC
    struct PolarityRecorder {
        dark: usize,
        clear: usize,
        bounds: Rect,
        arc_sweeps: Vec<f64>,
    }
    impl GerberDraw for PolarityRecorder {
        fn fill_elements(&mut self, elements: &[GerberDrawElement], pol: GerberPolarity, _: &GerberNet) -> GerberResult {
            if pol == GerberPolarity::Clear { self.clear += 1; } else { self.dark += 1; }
            for el in elements {
                match *el {
                    GerberDrawElement::Line { start, end } => {
                        self.bounds.expand_to_contain(start);
                        self.bounds.expand_to_contain(end);
                    }
                    GerberDrawElement::Arc { center, start_degrees, end_degrees, radius } => {
                        self.arc_sweeps.push(end_degrees - start_degrees);
                        let r = get_arc_extents(center, radius, start_degrees, end_degrees);
                        self.bounds.expand_to_contain(r.min_pos);
                        self.bounds.expand_to_contain(r.max_pos);
                    }
                }
            }
            Ok(())
        }
    }
    let nested = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,1.0*%\n%ABD100*%\n%LPD*%\nD10*\nX2000000Y0D03*\n%LPC*%\nX0Y0D03*\n%AB*%\n%ABD101*%\n%LPD*%\nD100*\nX0Y0D03*\n%LR90*%\n%LS2.0*%\nX10000000Y0D03*\n%LR0*%\n%LS1.0*%\n%AB*%\n%LPD*%\nD101*\nX0Y0D03*\n%LPC*%\n%LMX*%\nD100*\nX0Y0D03*\nM02*\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(nested).is_ok());
    let mut rec = PolarityRecorder { dark: 0, clear: 0, bounds: Rect::INVERTED_SENTINEL, arc_sweeps: Vec::new() };
    assert!(f.draw(&mut rec).is_ok());
    assert_eq!((rec.dark, rec.clear), (3, 3));
    assert!(approx_eq(rec.bounds.max_pos.y, 5.0, 0.05));
    assert!(approx_eq(rec.bounds.min_pos.x, -2.5, 0.05));

    // Mirror arc sweep reversal
    let mirror_arc = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,0.2*%\n%ABD100*%\nG36*\nG75*\nX2000000Y0D02*\nG03*\nX0Y2000000I-2000000J0D01*\nG01*\nX0Y0D01*\nX2000000Y0D01*\nG37*\n%AB*%\n%LMX*%\nD100*\nX0Y0D03*\nM02*\n";
    let mut f = GerberFile::new();
    assert!(f.parse_memory(mirror_arc).is_ok());
    let mut rec = PolarityRecorder { dark: 0, clear: 0, bounds: Rect::INVERTED_SENTINEL, arc_sweeps: Vec::new() };
    assert!(f.draw(&mut rec).is_ok());
    assert_eq!(rec.dark, 1);
    assert!(approx_eq(rec.bounds.min_pos.x, -2.0, 0.05));
    assert!(approx_eq(rec.bounds.max_pos.x, 0.0, 0.05));
    assert!(rec.arc_sweeps[0] < 0.0);

    // Unclosed %AB
    let unclosed = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,1.0*%\n%ABD100*%\nD10*\nX0Y0D03*\nM02*\n";
    assert!(GerberFile::new().parse_memory(unclosed).is_err());
}

#[test]
fn test_corpus_all_43_files() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let corpus_dir = manifest
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("gerber_test_files");
    assert!(corpus_dir.is_dir(), "Corpus directory not found: {:?}", corpus_dir);

    let mut files: Vec<PathBuf> = std::fs::read_dir(&corpus_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    assert_eq!(files.len(), 43, "Expected 43 corpus test files");

    for path in &files {
        let mut f = GerberFile::new();
        let res = f.parse_file(path);
        assert!(res.is_ok(), "parse_file failed for {:?}: {:?}", path, res);
        let mut drawer = CountingDrawer::default();
        let dres = f.draw(&mut drawer);
        assert!(dres.is_ok(), "draw failed for {:?}: {:?}", path, dres);
        assert_eq!(
            drawer.non_finite_elements, 0,
            "non-finite elements in {:?}",
            path
        );
    }
}
