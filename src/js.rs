//! Petites équivalences JavaScript, pour garder des sorties identiques à la version Node.

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::Value;
use std::cmp::Ordering;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// `str.length` (unités UTF-16) : c'est aussi l'unité des limites Discord côté Node.
pub fn len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `str.slice(0, max)` en unités UTF-16, sans jamais couper un caractère en deux.
pub fn truncate(s: &str, max: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &s[..i];
        }
    }
    s
}

/// `str.padEnd(width)`.
pub fn pad_end(s: &str, width: usize) -> String {
    format!("{s}{}", " ".repeat(width.saturating_sub(len(s))))
}

/// `new Date().toISOString()`.
pub fn iso_now() -> String {
    iso(Utc::now())
}

pub fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Normalise un horodatage Discord (`...+00:00`, microsecondes) au format `toISOString()`.
pub fn iso_from(discord: &str) -> Option<String> {
    DateTime::parse_from_rfc3339(discord).ok().map(|t| iso(t.with_timezone(&Utc)))
}

/// Date de création contenue dans un identifiant Discord.
pub fn snowflake_time(id: &str) -> Option<DateTime<Utc>> {
    let ms = (id.parse::<u64>().ok()? >> 22) + 1_420_070_400_000;
    DateTime::from_timestamp_millis(ms as i64)
}

/// `String(number)` pour les valeurs courantes (`3.0` donne `3`).
pub fn num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 { format!("{}", n as i64) } else { n.to_string() }
}

/// Véracité JavaScript d'une valeur JSON.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// Argument texte présent et non vide (`if (args.x)`).
pub fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)?.as_str().filter(|s| !s.is_empty())
}

pub fn flag(args: &Value, key: &str) -> bool {
    args.get(key).is_some_and(truthy)
}

/// Nombre entier non négatif, tolérant les flottants entiers (`10.0`).
pub fn uint(args: &Value, key: &str) -> Option<u64> {
    let v = args.get(key)?;
    v.as_u64().or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
}

/// Approximation de `localeCompare` : sans accents ni casse, puis minuscules d'abord.
pub fn locale_cmp(a: &str, b: &str) -> Ordering {
    fn key(s: &str) -> String {
        s.nfd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).collect()
    }
    key(a).cmp(&key(b)).then_with(|| b.cmp(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16() {
        assert_eq!(len("a🎨"), 3);
        assert_eq!(truncate("a🎨b", 2), "a");
        assert_eq!(truncate("a🎨b", 3), "a🎨");
        assert_eq!(pad_end("é", 3), "é  ");
    }

    #[test]
    fn dates() {
        assert_eq!(iso_from("2026-01-02T03:04:05.678901+00:00").unwrap(), "2026-01-02T03:04:05.678Z");
        assert_eq!(iso(snowflake_time("175928847299117063").unwrap()), "2016-04-30T11:18:25.796Z");
    }

    #[test]
    fn tri_local() {
        let mut v = ["Zoo", "élan", "Eau", "abc"];
        v.sort_by(|a, b| locale_cmp(a, b));
        assert_eq!(v, ["abc", "Eau", "élan", "Zoo"]);
    }
}
