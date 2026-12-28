//! The values of any database as text, without losing a digit, and what the
//! type of a column says of them.

use super::model::Engine;
use crate::table_query::Kind;

/// The bytes that are written of a binary value.
pub const BYTES: usize = 64;

/// A binary value: its first bytes, and how many there are when some are cut.
pub fn bytes(value: &[u8]) -> String {
    let mut text = String::from("0x");
    for byte in value.iter().take(BYTES) {
        text.push_str(&format!("{byte:02x}"));
    }
    if value.len() > BYTES {
        text.push_str(&format!("… ({} bytes)", value.len()));
    }
    text
}

/// The shortest way of writing it that is read back the same.
pub fn float(value: f64) -> String {
    let text = format!("{value:?}");
    match text.strip_suffix(".0") {
        Some(whole) => whole.into(),
        None => text,
    }
}

/// As [`float`], with the digits of a smaller one.
pub fn small_float(value: f32) -> String {
    let text = format!("{value:?}");
    match text.strip_suffix(".0") {
        Some(whole) => whole.into(),
        None => text,
    }
}

/// What a column holds, by its type as the database writes it. An enumerated
/// one of PostgreSQL has a name of its own: that is asked apart.
pub fn kind(engine: Engine, written: &str) -> Kind {
    let written = written.trim().to_lowercase();
    if written.ends_with(']') {
        return Kind::Text;
    }
    let base = written.split('(').next().unwrap_or_default();
    let mut words = base.split_whitespace();
    let first = words.next().unwrap_or_default();
    match first {
        "enum" | "bool" | "boolean" => Kind::List,
        "date" | "datetime" | "timestamp" | "timestamptz" => Kind::Date,
        "int" | "integer" | "tinyint" | "smallint" | "mediumint" | "bigint" | "int2" | "int4"
        | "int8" | "serial" | "bigserial" | "smallserial" | "numeric" | "decimal" | "dec"
        | "fixed" | "real" | "float" | "float4" | "float8" | "double" | "number" | "oid"
        | "year" => Kind::Number,
        // SQLite takes any word: these are its own rules.
        _ if engine == Engine::Sqlite => {
            if base.contains("int") || ["real", "floa", "doub"].iter().any(|is| base.contains(is)) {
                Kind::Number
            } else {
                Kind::Text
            }
        }
        _ => Kind::Text,
    }
}

/// Whether it is a day as it is written in the standard, with its time or not.
pub fn is_day(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 10
        && bytes[..10].iter().enumerate().all(|(at, byte)| match at {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        })
        && matches!(bytes.get(10), None | Some(b' ' | b'T'))
}

/// Whether it is a number, with a point and without groups.
pub fn is_number(text: &str) -> bool {
    text.bytes().any(|byte| byte.is_ascii_digit())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'-' | b'+' | b'.' | b'e' | b'E'))
        && text.parse::<f64>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_cut_and_say_how_many_they_were() {
        assert_eq!(bytes(&[]), "0x");
        assert_eq!(bytes(&[0, 0xff, 0x1a]), "0x00ff1a");
        assert_eq!(bytes(&[7; BYTES]).len(), 2 + 2 * BYTES);
        let long = bytes(&vec![7; 5000]);
        assert!(long.ends_with("07… (5000 bytes)"), "{long}");
    }

    #[test]
    fn a_float_is_read_back_the_same() {
        for value in [0.1, 1e300, 5e-324, 1.0 / 3.0, -0.0, 123456789.123456] {
            assert_eq!(
                float(value).parse::<f64>().unwrap().to_bits(),
                value.to_bits()
            );
        }
        assert_eq!(float(20.0), "20");
        assert_eq!(small_float(0.1), "0.1");
        assert_eq!(float(f64::NAN), "NaN");
    }

    #[test]
    fn a_type_says_what_its_column_holds() {
        use Engine::*;
        for (engine, written, is) in [
            (Postgres, "numeric(38,10)", Kind::Number),
            (Postgres, "integer", Kind::Number),
            (Postgres, "integer[]", Kind::Text),
            (Postgres, "double precision", Kind::Number),
            (Postgres, "timestamp with time zone", Kind::Date),
            (Postgres, "timestamp(3) without time zone", Kind::Date),
            (Postgres, "time without time zone", Kind::Text),
            (Postgres, "boolean", Kind::List),
            (Postgres, "interval", Kind::Text),
            (Postgres, "point", Kind::Text),
            (MySql, "bigint(20) unsigned", Kind::Number),
            (MySql, "enum('a','b')", Kind::List),
            (MySql, "datetime(6)", Kind::Date),
            (MySql, "year", Kind::Number),
            (MySql, "varchar(20)", Kind::Text),
            (Sqlite, "UNSIGNED BIG INT", Kind::Number),
            (Sqlite, "DOUBLE PRECISION", Kind::Number),
            (Sqlite, "VARYING CHARACTER(255)", Kind::Text),
            (Sqlite, "", Kind::Text),
        ] {
            assert_eq!(kind(engine, written), is, "{written}");
        }
    }

    #[test]
    fn days_and_numbers_are_told_from_texts() {
        for day in ["2026-03-02", "2026-03-02 10:11:12+00", "2026-03-02T10:11Z"] {
            assert!(is_day(day), "{day}");
        }
        for other in ["2026-3-2", "20260302", "2026-03-02x", "", "ñandú-ñandú"] {
            assert!(!is_day(other), "{other}");
        }
        for number in ["1", "-2.5", "1e-7", "123456789012345678901234567890"] {
            assert!(is_number(number), "{number}");
        }
        for other in ["", "-", "1,5", "NaN", "1.2.3", "0x1f", "e"] {
            assert!(!is_number(other), "{other}");
        }
    }
}
