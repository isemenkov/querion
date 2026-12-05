//! Inputs of the picker preview benches: valid files of three grammars at
//! the sizes a preview may parse.

use std::ops::Range;

use querion_core::Rope;
use querion_syntax::Grammar;

const SQL: &str = "CREATE TABLE IF NOT EXISTS orders (
    id bigint PRIMARY KEY,
    customer varchar(80) NOT NULL,
    total numeric(10, 2) DEFAULT 0
);
INSERT INTO orders (id, customer, total) VALUES (42, 'O''Brien', 19.95);
SELECT o.customer, sum(o.total) AS spent
  FROM orders AS o
 WHERE o.total > 10
 GROUP BY o.customer
 ORDER BY spent DESC;
";
const TOML: &str = include_str!("../../../../Cargo.lock");
const KIB: usize = 1024;
/// Lines the preview's first frame highlights around the row's line.
const FRAME_LINES: usize = 30;

pub(crate) const INPUTS: [&str; 15] = [
    "sql_16k",
    "sql_64k",
    "sql_256k",
    "sql_512k",
    "sql_1m",
    "json_16k",
    "json_64k",
    "json_256k",
    "json_512k",
    "json_1m",
    "toml_16k",
    "toml_64k",
    "toml_256k",
    "toml_512k",
    "toml_1m",
];

/// The grammar and the file's bytes, at most the named size and ending
/// on a whole line.
pub(crate) fn input(name: &str) -> (Grammar, Vec<u8>) {
    let (grammar, size) = name.split_once('_').unwrap_or_else(|| panic!("{name}"));
    let bytes = match size {
        "16k" => 16 * KIB,
        "64k" => 64 * KIB,
        "256k" => 256 * KIB,
        "512k" => 512 * KIB,
        "1m" => 1024 * KIB,
        _ => panic!("unknown size {size}"),
    };
    match grammar {
        "sql" => (Grammar::Sql, repeated(SQL, bytes)),
        "json" => (Grammar::Json, json(bytes)),
        "toml" => (Grammar::Toml, repeated(TOML, bytes)),
        _ => panic!("unknown grammar {grammar}"),
    }
}

fn repeated(source: &str, size: usize) -> Vec<u8> {
    let mut text = String::new();
    while text.len() < size {
        text.push_str(source);
    }
    let cut = text[..size].rfind('\n').map_or(0, |end| end + 1);
    text.truncate(cut);
    text.into_bytes()
}

/// An array of nested objects, closed so the file is valid JSON.
fn json(size: usize) -> Vec<u8> {
    let mut text = String::from("[\n");
    for n in 0.. {
        let item = format!(
            "  {{\n    \"id\": {n},\n    \"name\": \"item {n}\",\n    \"tags\": [\"a\", \"b\", \"c\"],\n    \"score\": {n}.5,\n    \"active\": {},\n    \"owner\": {{ \"name\": \"user {n}\", \"email\": null }}\n  }}",
            n % 2 == 0
        );
        if text.len() + item.len() + 4 > size {
            break;
        }
        if n > 0 {
            text.push_str(",\n");
        }
        text.push_str(&item);
    }
    text.push_str("\n]\n");
    text.into_bytes()
}

/// The bytes of the lines a preview's first frame highlights: those
/// around the middle line, where the selected row points.
pub(crate) fn frame(text: &Rope) -> Range<usize> {
    let middle = text.len_lines() / 2;
    let top = middle.saturating_sub(FRAME_LINES / 2);
    let bottom = (top + FRAME_LINES).min(text.len_lines());
    text.line_to_byte(top)..text.line_to_byte(bottom)
}
