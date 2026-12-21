use std::fmt;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberOpcode {
    #[default]
    Nop = 0,
    PushValue,
    PushParameter,
    PopParameter,
    Add,
    Subtract,
    Multiply,
    Divide,
    OpenBracket,
    CloseBracket,
    UnaryMinus,
    UnaryPlus,
    Primitive,
}

impl fmt::Display for GerberOpcode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Nop => "nop",
            Self::PushValue => "push",
            Self::PushParameter => "push_parameter",
            Self::PopParameter => "pop_parameter",
            Self::Add => "add",
            Self::Subtract => "subtract",
            Self::Multiply => "multiply",
            Self::Divide => "divide",
            Self::OpenBracket => "open_bracket",
            Self::CloseBracket => "close_bracket",
            Self::UnaryMinus => "unary_minus",
            Self::UnaryPlus => "unary_plus",
            Self::Primitive => "primitive",
        };
        f.write_str(s)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GerberApertureType {
    #[default]
    None,
    Circle,
    Rectangle,
    Oval,
    Polygon,
    Macro,
    MacroCircle,
    MacroOutline,
    MacroPolygon,
    MacroMoire,
    MacroThermal,
    MacroLine20,
    MacroLine21,
    MacroLine22,
    Block,
}

impl fmt::Display for GerberApertureType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::None => "none",
            Self::Circle => "circle",
            Self::Rectangle => "rectangle",
            Self::Oval => "oval",
            Self::Polygon => "polygon",
            Self::Macro => "macro",
            Self::MacroCircle => "macro_circle",
            Self::MacroOutline => "macro_outline",
            Self::MacroPolygon => "macro_polygon",
            Self::MacroMoire => "macro_moire",
            Self::MacroThermal => "macro_thermal",
            Self::MacroLine20 => "macro_line20",
            Self::MacroLine21 => "macro_line21",
            Self::MacroLine22 => "macro_line22",
            Self::Block => "block",
        };
        f.write_str(s)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberApertureState {
    #[default]
    Off,
    On,
    Flash,
}

impl fmt::Display for GerberApertureState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Flash => "flash",
        };
        f.write_str(s)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberUnit {
    #[default]
    Unspecified,
    Inch,
    Millimeter,
}

impl fmt::Display for GerberUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Unspecified => "unspecified",
            Self::Inch => "inch",
            Self::Millimeter => "millimeter",
        };
        f.write_str(s)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberPolarity {
    #[default]
    Unspecified,
    Positive,
    Negative,
    Dark,
    Clear,
}

impl fmt::Display for GerberPolarity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Unspecified => "unspecified",
            Self::Positive => "positive",
            Self::Negative => "negative",
            Self::Dark => "dark",
            Self::Clear => "clear",
        };
        f.write_str(s)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberOmitZeros {
    #[default]
    Leading,
    Trailing,
    Explicit,
    Unspecified,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberCoordinate {
    #[default]
    Absolute,
    Incremental,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberInterpolation {
    #[default]
    Linear,
    ClockwiseCircular,
    CounterclockwiseCircular,
    RegionStart,
    RegionEnd,
}

impl fmt::Display for GerberInterpolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Linear => "linear",
            Self::ClockwiseCircular => "clockwise_circular",
            Self::CounterclockwiseCircular => "counterclockwise_circular",
            Self::RegionStart => "region_start",
            Self::RegionEnd => "region_end",
        };
        f.write_str(s)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberFileType {
    #[default]
    Rs274x,
    Drill,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberKnockoutType {
    #[default]
    NoKnockout,
    FixedKnockout,
    Border,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberMirrorState {
    #[default]
    None = 0,
    FlipA = 1,
    FlipB = 2,
    FlipAB = 3,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberAxisSelect {
    #[default]
    None,
    SwapAB,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GerberImageJustify {
    #[default]
    None,
    LowerLeft,
    Centre,
}

// Macro primitive parameter indices
pub const CIRCLE_EXPOSURE: usize = 0;
pub const CIRCLE_DIAMETER: usize = 1;
pub const CIRCLE_CENTRE_X: usize = 2;
pub const CIRCLE_CENTRE_Y: usize = 3;
pub const CIRCLE_ROTATION: usize = 4;
pub const CIRCLE_NUM_PARAMETERS: usize = 5;

pub const OUTLINE_EXPOSURE: usize = 0;
pub const OUTLINE_NUMBER_OF_POINTS: usize = 1;
pub const OUTLINE_FIRST_X: usize = 2;
pub const OUTLINE_FIRST_Y: usize = 3;
pub const OUTLINE_ROTATION: usize = 4;
pub const OUTLINE_NUM_PARAMETERS: usize = 5;

pub const POLYGON_EXPOSURE: usize = 0;
pub const POLYGON_NUMBER_OF_SIDES: usize = 1;
pub const POLYGON_CENTRE_X: usize = 2;
pub const POLYGON_CENTRE_Y: usize = 3;
pub const POLYGON_DIAMETER: usize = 4;
pub const POLYGON_ROTATION: usize = 5;
pub const POLYGON_NUM_PARAMETERS: usize = 6;

pub const MOIRE_CENTRE_X: usize = 0;
pub const MOIRE_CENTRE_Y: usize = 1;
pub const MOIRE_OUTSIDE_DIAMETER: usize = 2;
pub const MOIRE_CIRCLE_LINE_WIDTH: usize = 3;
pub const MOIRE_GAP_WIDTH: usize = 4;
pub const MOIRE_NUMBER_OF_CIRCLES: usize = 5;
pub const MOIRE_CROSSHAIR_LINE_WIDTH: usize = 6;
pub const MOIRE_CROSSHAIR_LENGTH: usize = 7;
pub const MOIRE_ROTATION: usize = 8;
pub const MOIRE_NUM_PARAMETERS: usize = 9;

pub const THERMAL_CENTRE_X: usize = 0;
pub const THERMAL_CENTRE_Y: usize = 1;
pub const THERMAL_OUTSIDE_DIAMETER: usize = 2;
pub const THERMAL_INSIDE_DIAMETER: usize = 3;
pub const THERMAL_CROSSHAIR_LINE_WIDTH: usize = 4;
pub const THERMAL_ROTATION: usize = 5;
pub const THERMAL_NUM_PARAMETERS: usize = 6;

pub const LINE_20_EXPOSURE: usize = 0;
pub const LINE_20_LINE_WIDTH: usize = 1;
pub const LINE_20_START_X: usize = 2;
pub const LINE_20_START_Y: usize = 3;
pub const LINE_20_END_X: usize = 4;
pub const LINE_20_END_Y: usize = 5;
pub const LINE_20_ROTATION: usize = 6;
pub const LINE_20_NUM_PARAMETERS: usize = 7;

pub const LINE_21_EXPOSURE: usize = 0;
pub const LINE_21_LINE_WIDTH: usize = 1;
pub const LINE_21_LINE_HEIGHT: usize = 2;
pub const LINE_21_CENTRE_X: usize = 3;
pub const LINE_21_CENTRE_Y: usize = 4;
pub const LINE_21_ROTATION: usize = 5;
pub const LINE_21_NUM_PARAMETERS: usize = 6;

pub const LINE_22_EXPOSURE: usize = 0;
pub const LINE_22_LINE_WIDTH: usize = 1;
pub const LINE_22_LINE_HEIGHT: usize = 2;
pub const LINE_22_LOWER_LEFT_X: usize = 3;
pub const LINE_22_LOWER_LEFT_Y: usize = 4;
pub const LINE_22_ROTATION: usize = 5;
pub const LINE_22_NUM_PARAMETERS: usize = 6;
