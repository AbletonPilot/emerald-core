//! Shared serde helper for `std::time::Duration`
//!
//! Serializes Duration as f64 seconds for JSON readability.
//! Used via `#[serde(with = "super::duration_serde")]` in sibling modules.

use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub fn serialize<S>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    duration.as_secs_f64().serialize(serializer)
}

pub fn deserialize<'de, D>(deserializer: D) -> Result<Duration, D::Error>
where
    D: Deserializer<'de>,
{
    let secs = f64::deserialize(deserializer)?;
    if secs < 0.0 {
        return Err(serde::de::Error::custom("Duration cannot be negative"));
    }
    Ok(Duration::from_secs_f64(secs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Wrapper {
        #[serde(with = "super")]
        dur: Duration,
    }

    #[test]
    fn test_duration_serde_roundtrip() {
        let w = Wrapper {
            dur: Duration::from_millis(1500),
        };
        let json = serde_json::to_string(&w).unwrap();
        assert!(json.contains("1.5"));
        let parsed: Wrapper = serde_json::from_str(&json).unwrap();
        assert_eq!(w, parsed);
    }

    #[test]
    fn test_duration_serde_zero() {
        let w = Wrapper {
            dur: Duration::ZERO,
        };
        let json = serde_json::to_string(&w).unwrap();
        let parsed: Wrapper = serde_json::from_str(&json).unwrap();
        assert_eq!(w, parsed);
    }

    #[test]
    fn test_duration_serde_negative_rejected() {
        let json = r#"{"dur":-1.0}"#;
        let result: Result<Wrapper, _> = serde_json::from_str(json);
        assert!(result.is_err());
    }
}
