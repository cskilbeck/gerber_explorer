//! Pure-Rust Gerber RS-274X, Gerber X2, and Excellon drill parser.

pub mod aperture;
pub mod drill;
pub mod enums;
pub mod error;
pub mod math;
pub mod parser;
pub mod reader;
pub mod types;

pub use aperture::{GerberAperture, GerberApertureMacro, GerberInstruction, GerberMacroParameters};
pub use enums::*;
pub use error::{GerberError, GerberErrorCode, GerberResult};
pub use math::{
    Matrix, Rect, Vec2d, Vec2f, deg_to_rad, get_arc_extents, line_intersects_rect, point_in_poly,
    rad_to_deg, transform_point,
};
pub use parser::GerberFile;
pub use reader::{GerberReader, TokenizeOption, double_from_str, tokenize};
pub use types::*;
