//! JSON helpers that accept what wallpaper authors actually ship.
//!
//! Lively reads its files with Newtonsoft.Json, which tolerates a byte order mark, comments,
//! trailing commas and any capitalisation of keys. serde_json does not.

use crate::i18n::tr;
use anyhow::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{fs, path::Path};

fn describe(path: &Path, problem: &str) -> String {
    format!("{}: {problem}", path.display())
}

/// Removes BOM, comments and trailing commas. Strings stay untouched.
fn sanitize(text: &str) -> String {
    let text = text.trim_start_matches('\u{feff}');
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => {
                chars.by_ref().find(|c| *c == '\n');
                out.push('\n');
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
            }
            '}' | ']' => {
                let len = out.trim_end().len();
                if out[..len].ends_with(',') {
                    out.truncate(len - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

pub fn parse_lenient(text: &str) -> serde_json::Result<Value> {
    // Well-formed files take the fast path.
    serde_json::from_str(text).or_else(|_| serde_json::from_str(&sanitize(text)))
}

/// Lower-cases the keys of the top level object.
pub fn lowercase_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k.to_lowercase(), v))
                .collect(),
        ),
        other => other,
    }
}

pub fn read_value(path: &Path) -> Result<Value> {
    let bytes =
        fs::read(path).with_context(|| describe(path, tr("nicht lesbar", "cannot be read")))?;
    parse_lenient(&String::from_utf8_lossy(&bytes))
        .with_context(|| describe(path, tr("kein gültiges JSON", "not valid JSON")))
}

pub fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_value(read_value(path)?)
        .with_context(|| describe(path, tr("unerwartetes Format", "unexpected format")))
}

/// Writes to a temporary file first, so a crash never leaves a half-written file behind.
pub fn write<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&tmp, path)
        .with_context(|| describe(path, tr("nicht schreibbar", "cannot be written")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_sloppy_files() {
        let text =
            "\u{feff}{ // comment\n \"a\": [1, 2, ], /* block */ \"b\": \"x // y, }\\\"\", }";
        assert_eq!(
            parse_lenient(text).unwrap(),
            json!({"a": [1, 2], "b": "x // y, }\""})
        );
    }

    #[test]
    fn still_rejects_garbage() {
        assert!(parse_lenient("{\"a\": }").is_err());
        assert!(parse_lenient("\"open").is_err());
    }

    #[test]
    fn write_then_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/x.json");
        write(&path, &json!({"k": 1})).unwrap();
        write(&path, &json!({"k": 2})).unwrap();
        assert_eq!(read_value(&path).unwrap(), json!({"k": 2}));
    }
}
