use crate::error::{GerberErrorCode, GerberResult};
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct GerberReader {
    pub line_number: usize,
    pub file_pos: usize,
    pub filename: String,
    pub data: Vec<u8>,
}

impl GerberReader {
    pub fn open_memory(&mut self, bytes: &[u8]) -> GerberResult {
        if bytes.is_empty() {
            return Err(GerberErrorCode::EmptyFile);
        }
        self.data = bytes.to_vec();
        self.file_pos = 0;
        self.line_number = 1;
        self.filename = format!("mem:{}", bytes.len());
        Ok(())
    }

    pub fn open_file(&mut self, path: &Path) -> GerberResult {
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(GerberErrorCode::FileNotFound);
            }
            Err(_) => return Err(GerberErrorCode::FileNotFound),
        };
        if !meta.is_file() {
            return Err(GerberErrorCode::InvalidFileAttributes);
        }
        if meta.len() == 0 {
            return Err(GerberErrorCode::EmptyFile);
        }
        let bytes = std::fs::read(path).map_err(|_| GerberErrorCode::CantOpenFile)?;
        if bytes.is_empty() {
            return Err(GerberErrorCode::EmptyFile);
        }
        self.data = bytes;
        self.file_pos = 0;
        self.line_number = 1;
        self.filename = path.to_string_lossy().into_owned();
        Ok(())
    }

    pub fn close(&mut self) {
        self.data.clear();
        self.file_pos = 0;
    }

    #[inline]
    pub fn eof(&self) -> bool {
        self.file_pos >= self.data.len()
    }

    pub fn skip_whitespace(&mut self) {
        while self.file_pos < self.data.len() {
            match self.data[self.file_pos] {
                b'\n' => {
                    self.line_number += 1;
                    self.file_pos += 1;
                }
                b' ' | b'\r' | b'\x0C' | b'\t' | b'\x0B' => {
                    self.file_pos += 1;
                }
                _ => break,
            }
        }
    }

    pub fn skip_whitespace_reverse(&mut self) {
        while self.file_pos != 0 {
            match self.data[self.file_pos] {
                b'\n' => {
                    self.line_number = self.line_number.saturating_sub(1);
                    self.file_pos -= 1;
                }
                b' ' | b'\r' | b'\x0C' | b'\t' | b'\x0B' => {
                    self.file_pos -= 1;
                }
                _ => break,
            }
        }
    }

    pub fn skip(&mut self, mut num_chars: usize) {
        while num_chars != 0 && !self.eof() {
            self.skip_whitespace();
            if self.eof() {
                break;
            }
            self.file_pos += 1;
            num_chars -= 1;
        }
    }

    pub fn rewind(&mut self, mut num_chars: usize) {
        if self.file_pos > self.data.len() {
            self.file_pos = self.data.len();
        }
        while num_chars != 0 && self.file_pos != 0 {
            self.file_pos -= 1;
            self.skip_whitespace_reverse();
            num_chars -= 1;
        }
    }

    pub fn peek(&mut self) -> GerberResult<u8> {
        self.skip_whitespace();
        if self.eof() {
            return Err(GerberErrorCode::EndOfFile);
        }
        Ok(self.data[self.file_pos])
    }

    pub fn read_char(&mut self) -> GerberResult<u8> {
        self.skip_whitespace();
        if self.eof() {
            return Err(GerberErrorCode::EndOfFile);
        }
        let c = self.data[self.file_pos];
        self.file_pos += 1;
        Ok(c)
    }

    pub fn read_short(&mut self, count: usize) -> GerberResult<u32> {
        if count > 4 {
            return Err(GerberErrorCode::InternalBadArgument);
        }
        let mut r: u32 = 0;
        for _ in 0..count {
            let a = self.read_char()?;
            r = (r << 8) | (a as u32);
        }
        Ok(r)
    }

    /// Reads bytes up to (but not consuming) `delim`. Does not skip whitespace.
    pub fn read_until(&mut self, delim: u8) -> GerberResult<String> {
        let start = self.file_pos;
        while self.file_pos < self.data.len() {
            if self.data[self.file_pos] == delim {
                return Ok(String::from_utf8_lossy(&self.data[start..self.file_pos]).into_owned());
            }
            self.file_pos += 1;
        }
        Err(GerberErrorCode::MissingTerminator)
    }

    pub fn skip_until(&mut self, delim: u8) -> GerberResult {
        while self.file_pos < self.data.len() {
            if self.data[self.file_pos] == delim {
                return Ok(());
            }
            self.file_pos += 1;
        }
        Err(GerberErrorCode::MissingTerminator)
    }

    pub fn get_int64(&mut self) -> GerberResult<(i64, usize)> {
        let mut len: usize = 0;
        let mut mag: u64 = 0;

        let c = self.peek()?;
        let negate = c == b'-';
        if negate || c == b'+' {
            self.file_pos += 1;
        }

        let max_mag: u64 = if negate {
            (i64::MAX as u64) + 1
        } else {
            i64::MAX as u64
        };

        while self.file_pos < self.data.len() {
            let ch = self.data[self.file_pos];
            if !ch.is_ascii_digit() {
                break;
            }
            let digit = (ch - b'0') as u64;
            if mag > (max_mag - digit) / 10 {
                return Err(GerberErrorCode::OutOfRange);
            }
            mag = mag * 10 + digit;
            self.file_pos += 1;
            len += 1;
        }

        if len == 0 {
            return Err(GerberErrorCode::MissingIntegerValue);
        }

        let val = if negate {
            if mag == (i64::MAX as u64) + 1 {
                i64::MIN
            } else {
                -(mag as i64)
            }
        } else {
            mag as i64
        };
        Ok((val, len))
    }

    pub fn get_int(&mut self) -> GerberResult<(i32, usize)> {
        let (v, len) = self.get_int64()?;
        if v < i32::MIN as i64 || v > i32::MAX as i64 {
            return Err(GerberErrorCode::OutOfRange);
        }
        Ok((v as i32, len))
    }

    pub fn get_double(&mut self) -> GerberResult<(f64, usize)> {
        let mut len: usize = 0;
        let mut number: f64 = 0.0;
        let mut divide: f64 = 1.0;
        let mut found_decimal_point = false;
        let mut num_digits: usize = 0;

        let c = self.peek()?;
        let negate = c == b'-';
        if negate || c == b'+' {
            self.file_pos += 1;
        }

        while self.file_pos < self.data.len() {
            let ch = self.data[self.file_pos];
            if ch == b'.' {
                if found_decimal_point {
                    break;
                }
                found_decimal_point = true;
                self.file_pos += 1;
                len += 1;
                continue;
            }
            if !ch.is_ascii_digit() {
                break;
            }
            num_digits += 1;
            let digit = (ch - b'0') as f64;
            if found_decimal_point {
                divide /= 10.0;
                number += digit * divide;
            } else {
                number = number * 10.0 + digit;
            }
            self.file_pos += 1;
            len += 1;
        }

        if num_digits == 0 {
            return Err(GerberErrorCode::MissingRealNumberValue);
        }
        if negate {
            number = -number;
        }
        if !number.is_finite() {
            return Err(GerberErrorCode::OutOfRange);
        }
        Ok((number, len))
    }

    pub fn read_line(&mut self) -> &[u8] {
        let start = self.file_pos;
        while self.file_pos < self.data.len() {
            if self.data[self.file_pos] == b'\n' {
                let mut end = self.file_pos;
                self.file_pos += 1;
                self.line_number += 1;
                if end > start && self.data[end - 1] == b'\r' {
                    end -= 1;
                }
                return &self.data[start..end];
            }
            self.file_pos += 1;
        }
        &self.data[start..self.file_pos]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenizeOption {
    RemoveEmpty,
    KeepEmpty,
}

pub fn tokenize<'a>(s: &'a str, delimiters: &str, option: TokenizeOption) -> Vec<&'a str> {
    let is_delim = |c: char| delimiters.contains(c);
    match option {
        TokenizeOption::KeepEmpty => {
            if s.is_empty() {
                return Vec::new();
            }
            s.split(is_delim).collect()
        }
        TokenizeOption::RemoveEmpty => s.split(is_delim).filter(|t| !t.is_empty()).collect(),
    }
}

pub fn double_from_str(s: &str) -> Result<f64, GerberErrorCode> {
    if s.is_empty() {
        return Err(GerberErrorCode::InvalidNumber);
    }
    let val: f64 = s.parse().map_err(|_| GerberErrorCode::InvalidNumber)?;
    if !val.is_finite() {
        return Err(GerberErrorCode::InvalidNumber);
    }
    Ok(val)
}
