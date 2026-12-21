use crate::enums::*;
use crate::error::{GerberErrorCode, GerberResult};
use crate::math::Rect;
use crate::reader::GerberReader;
use crate::types::GerberNet;

pub const MAX_NUM_APERTURE_PARAMETERS: usize = 102;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Associativity {
    Left,
    Right,
}

#[derive(Clone, Copy)]
struct OpcodeDescriptor {
    associativity: Associativity,
    precedence: i32,
    precedes_unary: bool,
}

fn opcode_details(op: GerberOpcode) -> OpcodeDescriptor {
    match op {
        GerberOpcode::Nop => OpcodeDescriptor {
            associativity: Associativity::Left,
            precedence: 0,
            precedes_unary: true,
        },
        GerberOpcode::PushValue | GerberOpcode::PushParameter | GerberOpcode::PopParameter => {
            OpcodeDescriptor {
                associativity: Associativity::Left,
                precedence: 0,
                precedes_unary: false,
            }
        }
        GerberOpcode::Add | GerberOpcode::Subtract => OpcodeDescriptor {
            associativity: Associativity::Left,
            precedence: 1,
            precedes_unary: true,
        },
        GerberOpcode::Multiply | GerberOpcode::Divide => OpcodeDescriptor {
            associativity: Associativity::Left,
            precedence: 2,
            precedes_unary: true,
        },
        GerberOpcode::OpenBracket => OpcodeDescriptor {
            associativity: Associativity::Right,
            precedence: 0,
            precedes_unary: true,
        },
        GerberOpcode::CloseBracket => OpcodeDescriptor {
            associativity: Associativity::Left,
            precedence: 0,
            precedes_unary: true,
        },
        GerberOpcode::UnaryMinus | GerberOpcode::UnaryPlus => OpcodeDescriptor {
            associativity: Associativity::Right,
            precedence: 3,
            precedes_unary: true,
        },
        GerberOpcode::Primitive => OpcodeDescriptor {
            associativity: Associativity::Left,
            precedence: 0,
            precedes_unary: false,
        },
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GerberInstruction {
    pub opcode: GerberOpcode,
    pub double_value: f64,
    pub int_value: i32,
}

impl GerberInstruction {
    pub const fn op(opcode: GerberOpcode) -> Self {
        Self {
            opcode,
            double_value: 0.0,
            int_value: 0,
        }
    }

    pub const fn with_double(opcode: GerberOpcode, double_value: f64) -> Self {
        Self {
            opcode,
            double_value,
            int_value: 0,
        }
    }

    pub const fn with_int(opcode: GerberOpcode, int_value: i32) -> Self {
        Self {
            opcode,
            double_value: 0.0,
            int_value,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GerberApertureMacro {
    pub instructions: Vec<GerberInstruction>,
    pub name: String,
}

impl GerberApertureMacro {
    /// Parses an aperture macro body up to and consuming the trailing `%`.
    pub fn parse(&mut self, reader: &mut GerberReader) -> GerberResult {
        self.name = reader.read_until(b'*')?;
        let c = reader.read_char()?;
        if c != b'*' || self.name.is_empty() {
            return Err(GerberErrorCode::BadMacroName);
        }

        const MAX_OP_STACK: usize = 64;
        let mut done = false;
        let mut got_line_header = false;
        let mut primitive: i32 = 0;
        let mut assign_parameter: i32 = 0;
        let mut unary_available = true;
        let mut ops: Vec<GerberOpcode> = Vec::new();

        let flush_stack = |ops: &mut Vec<GerberOpcode>,
                           instructions: &mut Vec<GerberInstruction>,
                           opcode: GerberOpcode|
         -> GerberResult {
            let mut found_open_bracket = false;
            while let Some(&next_opcode) = ops.last() {
                if next_opcode == GerberOpcode::OpenBracket {
                    if opcode == GerberOpcode::CloseBracket {
                        ops.pop();
                        found_open_bracket = true;
                    } else if opcode == GerberOpcode::Nop {
                        return Err(GerberErrorCode::SyntaxError);
                    }
                    break;
                }

                let details = opcode_details(opcode);
                let next_details = opcode_details(next_opcode);
                let less = match details.associativity {
                    Associativity::Left => next_details.precedence < details.precedence,
                    Associativity::Right => next_details.precedence <= details.precedence,
                };
                if less {
                    break;
                }
                instructions.push(GerberInstruction::op(next_opcode));
                ops.pop();
            }
            if opcode == GerberOpcode::CloseBracket && !found_open_bracket {
                return Err(GerberErrorCode::SyntaxError);
            }
            Ok(())
        };

        let push_opcode = |ops: &mut Vec<GerberOpcode>,
                           unary_available: &mut bool,
                           opcode: GerberOpcode|
         -> GerberResult {
            if ops.len() >= MAX_OP_STACK {
                return Err(GerberErrorCode::FormulaTooComplex);
            }
            ops.push(opcode);
            *unary_available = opcode_details(opcode).precedes_unary;
            Ok(())
        };

        while !done {
            let character = reader.read_char()?;
            match character {
                b'$' => {
                    if got_line_header {
                        let (param, _) = reader.get_int()?;
                        self.instructions.push(GerberInstruction::with_int(
                            GerberOpcode::PushParameter,
                            param,
                        ));
                        unary_available = false;
                    } else {
                        let (param, _) = reader.get_int()?;
                        assign_parameter = param;
                    }
                }
                b'=' => {
                    if assign_parameter == 0 {
                        return Err(GerberErrorCode::InvalidApertureMacro);
                    }
                    unary_available = true;
                    got_line_header = true;
                }
                b',' => {
                    if assign_parameter != 0 || primitive == 0 {
                        return Err(GerberErrorCode::InvalidApertureMacro);
                    }
                    unary_available = true;
                    if !got_line_header {
                        got_line_header = true;
                    } else {
                        flush_stack(&mut ops, &mut self.instructions, GerberOpcode::Nop)?;
                        assign_parameter = 0;
                    }
                }
                b'*' => {
                    if !got_line_header {
                        return Err(GerberErrorCode::InvalidApertureMacro);
                    }
                    flush_stack(&mut ops, &mut self.instructions, GerberOpcode::Nop)?;
                    if assign_parameter != 0 {
                        self.instructions.push(GerberInstruction::with_int(
                            GerberOpcode::PopParameter,
                            assign_parameter,
                        ));
                    } else {
                        self.instructions.push(GerberInstruction::with_int(
                            GerberOpcode::Primitive,
                            primitive,
                        ));
                    }
                    assign_parameter = 0;
                    primitive = 0;
                    got_line_header = false;
                    unary_available = true;
                }
                b'(' => {
                    if !unary_available {
                        return Err(GerberErrorCode::SyntaxError);
                    }
                    push_opcode(&mut ops, &mut unary_available, GerberOpcode::OpenBracket)?;
                }
                b')' => {
                    if unary_available {
                        return Err(GerberErrorCode::SyntaxError);
                    }
                    flush_stack(&mut ops, &mut self.instructions, GerberOpcode::CloseBracket)?;
                    unary_available = false;
                }
                b'+' => {
                    if unary_available {
                        push_opcode(&mut ops, &mut unary_available, GerberOpcode::UnaryPlus)?;
                    } else {
                        flush_stack(&mut ops, &mut self.instructions, GerberOpcode::Add)?;
                        push_opcode(&mut ops, &mut unary_available, GerberOpcode::Add)?;
                    }
                }
                b'-' => {
                    if unary_available {
                        push_opcode(&mut ops, &mut unary_available, GerberOpcode::UnaryMinus)?;
                    } else {
                        flush_stack(&mut ops, &mut self.instructions, GerberOpcode::Subtract)?;
                        push_opcode(&mut ops, &mut unary_available, GerberOpcode::Subtract)?;
                    }
                }
                b'/' => {
                    flush_stack(&mut ops, &mut self.instructions, GerberOpcode::Divide)?;
                    push_opcode(&mut ops, &mut unary_available, GerberOpcode::Divide)?;
                }
                b'x' | b'X' => {
                    flush_stack(&mut ops, &mut self.instructions, GerberOpcode::Multiply)?;
                    push_opcode(&mut ops, &mut unary_available, GerberOpcode::Multiply)?;
                }
                b'0'..=b'9' | b'.' => {
                    if character == b'0' && !got_line_header && primitive == 0 {
                        let _comment = reader.read_until(b'*')?;
                        let star = reader.read_char()?;
                        if star != b'*' {
                            return Err(GerberErrorCode::UnterminatedCommand);
                        }
                        continue;
                    }
                    if !got_line_header {
                        if character == b'.' || primitive > 1_000_000 {
                            return Err(GerberErrorCode::InvalidApertureMacro);
                        }
                        primitive = primitive * 10 + (character - b'0') as i32;
                        continue;
                    }
                    reader.rewind(1);
                    let (d, _) = reader.get_double()?;
                    self.instructions
                        .push(GerberInstruction::with_double(GerberOpcode::PushValue, d));
                    unary_available = false;
                }
                b'%' => {
                    done = true;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct GerberMacroParameters {
    pub aperture_type: GerberApertureType,
    pub parameters: Vec<f64>,
}

#[derive(Clone, Debug)]
pub struct GerberAperture {
    pub parameters: Vec<f64>,
    pub aperture_type: GerberApertureType,
    pub aperture_macro_idx: Option<usize>,
    pub macro_name: Option<String>,
    pub unit: GerberUnit,
    pub aperture_number: i32,
    pub macro_parameters_list: Vec<GerberMacroParameters>,
    pub block_nets: Vec<GerberNet>,
    pub block_bounds: Rect,
}

impl Default for GerberAperture {
    fn default() -> Self {
        Self {
            parameters: Vec::new(),
            aperture_type: GerberApertureType::None,
            aperture_macro_idx: None,
            macro_name: None,
            unit: GerberUnit::Unspecified,
            aperture_number: 0,
            macro_parameters_list: Vec::new(),
            block_nets: Vec::new(),
            block_bounds: Rect::INVERTED_SENTINEL,
        }
    }
}

impl GerberAperture {
    pub fn execute_aperture_macro(
        &mut self,
        aperture_macro: &GerberApertureMacro,
        scale: f64,
    ) -> GerberResult {
        let mut macro_stack: Vec<f64> = Vec::new();

        let pop = |stack: &mut Vec<f64>| -> GerberResult<f64> {
            stack
                .pop()
                .ok_or(GerberErrorCode::ExpressionStackUnderflow)
        };

        for instruction in &aperture_macro.instructions {
            match instruction.opcode {
                GerberOpcode::Nop => {}
                GerberOpcode::PushValue => {
                    macro_stack.push(instruction.double_value);
                }
                GerberOpcode::PushParameter => {
                    if instruction.int_value <= 0
                        || instruction.int_value as usize > MAX_NUM_APERTURE_PARAMETERS
                    {
                        return Err(GerberErrorCode::BadParameterIndex);
                    }
                    let idx = (instruction.int_value - 1) as usize;
                    let v = self.parameters.get(idx).copied().unwrap_or(0.0);
                    macro_stack.push(v);
                }
                GerberOpcode::PopParameter => {
                    let d = pop(&mut macro_stack)?;
                    if instruction.int_value <= 0
                        || instruction.int_value as usize > MAX_NUM_APERTURE_PARAMETERS
                    {
                        return Err(GerberErrorCode::BadParameterIndex);
                    }
                    let id = (instruction.int_value - 1) as usize;
                    if self.parameters.len() <= id {
                        self.parameters.resize(id + 1, 0.0);
                    }
                    self.parameters[id] = d;
                }
                GerberOpcode::UnaryPlus => {
                    let a = pop(&mut macro_stack)?;
                    macro_stack.push(a);
                }
                GerberOpcode::UnaryMinus => {
                    let a = pop(&mut macro_stack)?;
                    macro_stack.push(-a);
                }
                GerberOpcode::Add => {
                    let a = pop(&mut macro_stack)?;
                    let b = pop(&mut macro_stack)?;
                    macro_stack.push(a + b);
                }
                GerberOpcode::Subtract => {
                    let b = pop(&mut macro_stack)?;
                    let a = pop(&mut macro_stack)?;
                    macro_stack.push(a - b);
                }
                GerberOpcode::Multiply => {
                    let a = pop(&mut macro_stack)?;
                    let b = pop(&mut macro_stack)?;
                    macro_stack.push(a * b);
                }
                GerberOpcode::Divide => {
                    let b = pop(&mut macro_stack)?;
                    let a = pop(&mut macro_stack)?;
                    if b == 0.0 || !(a / b).is_finite() {
                        return Err(GerberErrorCode::OutOfRange);
                    }
                    macro_stack.push(a / b);
                }
                GerberOpcode::Primitive => {
                    let (prim_type, num_of_parameters) = match instruction.int_value {
                        1 => {
                            let n = if macro_stack.len() == CIRCLE_NUM_PARAMETERS - 1 {
                                CIRCLE_NUM_PARAMETERS - 1
                            } else {
                                CIRCLE_NUM_PARAMETERS
                            };
                            (GerberApertureType::MacroCircle, n)
                        }
                        4 => {
                            if macro_stack.len() < 2
                                || !macro_stack[1].is_finite()
                                || macro_stack[1] < 1.0
                                || macro_stack[1] > 65536.0
                            {
                                return Err(GerberErrorCode::BadParameterCount);
                            }
                            let num_verts = macro_stack[1] as usize;
                            let with_closing = (num_verts + 1) * 2 + 3;
                            let without_closing = num_verts * 2 + 3;
                            let n = if with_closing == macro_stack.len() {
                                with_closing
                            } else if without_closing == macro_stack.len() {
                                without_closing
                            } else {
                                return Err(GerberErrorCode::BadParameterCount);
                            };
                            (GerberApertureType::MacroOutline, n)
                        }
                        5 => (GerberApertureType::MacroPolygon, POLYGON_NUM_PARAMETERS),
                        6 => (GerberApertureType::MacroMoire, MOIRE_NUM_PARAMETERS),
                        7 => (GerberApertureType::MacroThermal, THERMAL_NUM_PARAMETERS),
                        2 | 20 => (GerberApertureType::MacroLine20, LINE_20_NUM_PARAMETERS),
                        21 => (GerberApertureType::MacroLine21, LINE_21_NUM_PARAMETERS),
                        22 => (GerberApertureType::MacroLine22, LINE_22_NUM_PARAMETERS),
                        _ => (GerberApertureType::None, 0),
                    };

                    if prim_type != GerberApertureType::None {
                        let mut params = vec![0.0; num_of_parameters];
                        for i in (0..num_of_parameters).rev() {
                            params[i] = pop(&mut macro_stack)?;
                        }

                        match prim_type {
                            GerberApertureType::MacroCircle => {
                                params[CIRCLE_DIAMETER] *= scale;
                                params[CIRCLE_CENTRE_X] *= scale;
                                params[CIRCLE_CENTRE_Y] *= scale;
                            }
                            GerberApertureType::MacroOutline => {
                                let mut num_points = params[OUTLINE_NUMBER_OF_POINTS] as i64;
                                let num_params = params.len() as i64;
                                let required_with = num_points * 2 + OUTLINE_NUM_PARAMETERS as i64;
                                let required_without = required_with - 2;
                                if num_points < 1
                                    || (num_params != required_with
                                        && num_params != required_without)
                                {
                                    return Err(GerberErrorCode::BadOutlinePointsData);
                                }
                                if num_params == required_with {
                                    num_points += 1;
                                } else {
                                    let rotation = *params.last().unwrap_or(&0.0);
                                    let first_x = params[OUTLINE_FIRST_X];
                                    let first_y = params[OUTLINE_FIRST_Y];
                                    if let Some(last) = params.last_mut() {
                                        *last = first_x;
                                    }
                                    params.push(first_y);
                                    params.push(rotation);
                                    num_points += 1;
                                }
                                for i in 0..(num_points as usize) {
                                    params[i * 2 + OUTLINE_FIRST_X] *= scale;
                                    params[i * 2 + OUTLINE_FIRST_Y] *= scale;
                                }
                            }
                            GerberApertureType::MacroPolygon => {
                                let sides = params[POLYGON_NUMBER_OF_SIDES];
                                if !sides.is_finite() || !(3.0..=12.0).contains(&sides) {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                params[POLYGON_CENTRE_X] *= scale;
                                params[POLYGON_CENTRE_Y] *= scale;
                                params[POLYGON_DIAMETER] *= scale;
                            }
                            GerberApertureType::MacroMoire => {
                                params[MOIRE_CENTRE_X] *= scale;
                                params[MOIRE_CENTRE_Y] *= scale;
                                params[MOIRE_OUTSIDE_DIAMETER] *= scale;
                                params[MOIRE_CIRCLE_LINE_WIDTH] *= scale;
                                params[MOIRE_GAP_WIDTH] *= scale;
                                params[MOIRE_CROSSHAIR_LINE_WIDTH] *= scale;
                                params[MOIRE_CROSSHAIR_LENGTH] *= scale;
                            }
                            GerberApertureType::MacroThermal => {
                                params[THERMAL_CENTRE_X] *= scale;
                                params[THERMAL_CENTRE_Y] *= scale;
                                params[THERMAL_OUTSIDE_DIAMETER] *= scale;
                                params[THERMAL_INSIDE_DIAMETER] *= scale;
                                params[THERMAL_CROSSHAIR_LINE_WIDTH] *= scale;
                            }
                            GerberApertureType::MacroLine20 => {
                                params[LINE_20_LINE_WIDTH] *= scale;
                                params[LINE_20_START_X] *= scale;
                                params[LINE_20_START_Y] *= scale;
                                params[LINE_20_END_X] *= scale;
                                params[LINE_20_END_Y] *= scale;
                            }
                            GerberApertureType::MacroLine21 => {
                                params[LINE_21_LINE_WIDTH] *= scale;
                                params[LINE_21_LINE_HEIGHT] *= scale;
                                params[LINE_21_CENTRE_X] *= scale;
                                params[LINE_21_CENTRE_Y] *= scale;
                            }
                            GerberApertureType::MacroLine22 => {
                                params[LINE_22_LINE_WIDTH] *= scale;
                                params[LINE_22_LINE_HEIGHT] *= scale;
                                params[LINE_22_LOWER_LEFT_X] *= scale;
                                params[LINE_22_LOWER_LEFT_Y] *= scale;
                            }
                            _ => {}
                        }

                        self.macro_parameters_list.push(GerberMacroParameters {
                            aperture_type: prim_type,
                            parameters: params,
                        });
                    }
                    macro_stack.clear();
                }
                _ => {}
            }
        }
        Ok(())
    }
}
