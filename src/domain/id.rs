use crate::domain::error::{DomainError, Result};

/// Remote works on asmr.one use ids below this bound; VJ/BJ works are shifted
/// above it so local and remote ids never collide.
pub const REMOTE_ID_LIMIT: i64 = 300_000_000;
const BLOCK: i64 = 100_000_000;

/// Parse an `RJ`/`VJ`/`BJ` code (or a bare integer) into a canonical id.
///
/// Mirrors the Python `source2id`: `VJ` adds 3e8 and `BJ` adds 4e8 so all
/// three families map into one integer space.
pub fn source_to_id(source: &str) -> Option<i64> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() < 2 {
        return trimmed.parse::<i64>().ok();
    }
    let (prefix, rest) = trimmed.split_at(2);
    let number = rest.parse::<i64>().ok();
    match prefix.to_ascii_uppercase().as_str() {
        "RJ" => number,
        "VJ" => number.map(|n| n + 3 * BLOCK),
        "BJ" => number.map(|n| n + 4 * BLOCK),
        _ => trimmed.parse::<i64>().ok(),
    }
}

/// Convert a canonical id back into its display name (`RJ123456`).
///
/// Reproduces the Python padding quirk: six digits by default, eight digits
/// when the suffix is seven digits long.
pub fn id_to_source_name(id: i64) -> Result<String> {
    let prefix = match id / BLOCK {
        0 => "RJ",
        3 => "VJ",
        4 => "BJ",
        _ => return Err(DomainError::InvalidWorkId(id.to_string())),
    };
    let suffix = id % BLOCK;
    let mut digits = format!("{suffix:0>6}");
    if digits.len() == 7 {
        digits = format!("{suffix:0>8}");
    }
    Ok(format!("{prefix}{digits}"))
}

/// A local id belongs to the user's own catalog space.
pub fn is_local_source_id(id: i64) -> bool {
    !(BLOCK..REMOTE_ID_LIMIT).contains(&id)
}

/// A remote id is one that asmr.one itself hands out.
pub fn is_remote_source_id(id: i64) -> bool {
    id < REMOTE_ID_LIMIT
}

/// Parse a work id as typed on the command line.
///
/// Accepts the forms users copy from the asmr.one website — `RJ01685011`,
/// `VJ123456`, `BJ123456` — as well as bare integers and leading zeros.
/// Intended as a clap `value_parser`, so the error is a plain message.
pub fn parse_work_id(raw: &str) -> std::result::Result<i64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("work id cannot be empty".into());
    }
    source_to_id(trimmed)
        .ok_or_else(|| format!("invalid work id `{raw}`; expected an RJ/VJ/BJ code or a number"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rj_and_vj_bj() {
        assert_eq!(source_to_id("RJ123456"), Some(123_456));
        assert_eq!(source_to_id("VJ123456"), Some(300_123_456));
        assert_eq!(source_to_id("BJ123456"), Some(400_123_456));
        assert_eq!(source_to_id("rj123456"), Some(123_456));
        assert_eq!(source_to_id("123456"), Some(123_456));
        assert_eq!(source_to_id(""), None);
        assert_eq!(source_to_id("RJabc"), None);
    }

    #[test]
    fn round_trips_families() {
        assert_eq!(id_to_source_name(123_456).unwrap(), "RJ123456");
        assert_eq!(id_to_source_name(300_123_456).unwrap(), "VJ123456");
        assert_eq!(id_to_source_name(400_123_456).unwrap(), "BJ123456");
    }

    #[test]
    fn rejects_unknown_block() {
        assert!(id_to_source_name(100_000_000).is_err());
    }

    #[test]
    fn local_and_remote_bounds() {
        assert!(is_remote_source_id(123_456));
        assert!(is_local_source_id(400_123_456));
        assert!(is_local_source_id(300_000_000));
        assert!(!is_remote_source_id(300_000_000));
    }
}
