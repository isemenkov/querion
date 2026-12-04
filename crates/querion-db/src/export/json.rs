//! JSON: an array of objects, or one object per line. Numbers stay
//! numbers when a reader of JSON gets back the same value, JSON columns
//! are nested, binary is base64.

use std::io::{self, Write};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::value::RawValue;

use super::{Value, is_number};

#[derive(Debug)]
pub(super) struct Json {
    /// Each name as a JSON string with its colon.
    keys: Vec<Vec<u8>>,
    lines: bool,
    rows: u64,
}

impl Json {
    pub(super) fn new(names: &[&str], lines: bool) -> Self {
        let keys = names
            .iter()
            .map(|name| {
                let mut key = Vec::with_capacity(name.len() + 3);
                string(&mut key, name).ok();
                key.push(b':');
                key
            })
            .collect();
        Self {
            keys,
            lines,
            rows: 0,
        }
    }

    pub(super) fn head(&self, out: &mut impl Write) -> io::Result<()> {
        if self.lines {
            Ok(())
        } else {
            out.write_all(b"[")
        }
    }

    pub(super) fn row(&mut self, out: &mut impl Write, values: &[&Value<'_>]) -> io::Result<()> {
        if !self.lines {
            out.write_all(if self.rows == 0 { b"\n" } else { b",\n" })?;
        }
        out.write_all(b"{")?;
        for (n, (key, value)) in self.keys.iter().zip(values).enumerate() {
            if n > 0 {
                out.write_all(b",")?;
            }
            out.write_all(key)?;
            write_value(out, value)?;
        }
        out.write_all(b"}")?;
        if self.lines {
            out.write_all(b"\n")?;
        }
        self.rows += 1;
        Ok(())
    }

    pub(super) fn tail(&self, out: &mut impl Write) -> io::Result<()> {
        match (self.lines, self.rows) {
            (true, _) => Ok(()),
            (false, 0) => out.write_all(b"]\n"),
            (false, _) => out.write_all(b"\n]\n"),
        }
    }
}

fn write_value(out: &mut impl Write, value: &Value<'_>) -> io::Result<()> {
    match value {
        Value::Null => out.write_all(b"null"),
        Value::Number(text) if is_exact(text) => out.write_all(text.as_bytes()),
        Value::Json(text) if serde_json::from_str::<&RawValue>(text).is_ok() => compact(out, text),
        Value::Text(text) | Value::Number(text) | Value::Json(text) => string(out, text),
        Value::Bool(true) => out.write_all(b"true"),
        Value::Bool(false) => out.write_all(b"false"),
        Value::Bytes(bytes) => {
            out.write_all(b"\"")?;
            out.write_all(STANDARD.encode(bytes).as_bytes())?;
            out.write_all(b"\"")
        }
    }
}

fn string(out: &mut impl Write, text: &str) -> io::Result<()> {
    serde_json::to_writer(out, text).map_err(io::Error::from)
}

/// Valid JSON without the space between its tokens, so that it keeps to
/// one line.
fn compact(out: &mut impl Write, text: &str) -> io::Result<()> {
    let bytes = text.as_bytes();
    let (mut inside, mut escaped, mut start) = (false, false, 0);
    for (at, &byte) in bytes.iter().enumerate() {
        if inside {
            match (escaped, byte) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => inside = false,
                _ => {}
            }
        } else if byte == b'"' {
            inside = true;
        } else if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
            out.write_all(&bytes[start..at])?;
            start = at + 1;
        }
    }
    out.write_all(&bytes[start..])
}

/// Whether a reader of JSON, which reads numbers as doubles, gets this
/// number's value back exactly. An integer past 2^53 is not, even one a
/// double holds, so that a column's integers are all of one kind.
pub(super) fn is_exact(text: &str) -> bool {
    if !is_number(text) {
        return false;
    }
    let Ok(read) = text.parse::<f64>() else {
        return false;
    };
    let integer = !text.contains(['.', 'e', 'E']);
    if integer && read.abs() > 2_f64.powi(53) {
        return false;
    }
    read.is_finite() && decimal(text) == decimal(&format!("{read:e}"))
}

/// A number's sign, digits without the zeros at their ends, and the power
/// of ten of the last digit; zero has no digits and no sign.
fn decimal(text: &str) -> (bool, String, i64) {
    let (negative, text) = text
        .strip_prefix('-')
        .map_or((false, text), |rest| (true, rest));
    let (mantissa, power) = match text.split_once(['e', 'E']) {
        Some((mantissa, power)) => (mantissa, power.parse::<i64>().unwrap_or(0)),
        None => (text, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    let fraction_len = i64::try_from(fraction.len()).unwrap_or(i64::MAX);
    let trimmed = digits.trim_start_matches('0');
    let kept = trimmed.trim_end_matches('0');
    if kept.is_empty() {
        return (false, String::new(), 0);
    }
    let zeros = i64::try_from(trimmed.len() - kept.len()).unwrap_or(0);
    (negative, kept.to_owned(), power - fraction_len + zeros)
}
