//! The size of a value as JSON, measured without holding its text in memory.

use serde::Serialize;

/// Counts the bytes written to it, failing past `limit`.
struct Counter {
    bytes: usize,
    limit: usize,
}

impl std::io::Write for Counter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit - self.bytes {
            return Err(std::io::Error::other("size limit exceeded"));
        }
        self.bytes += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The size of `value` as compact JSON, in bytes.
pub(crate) fn json_bytes(value: &impl Serialize) -> serde_json::Result<usize> {
    let mut counter = Counter {
        bytes: 0,
        limit: usize::MAX,
    };
    serde_json::to_writer(&mut counter, value)?;
    Ok(counter.bytes)
}

/// Whether `value` as compact JSON takes at most `limit` bytes. Serializes no
/// further than the limit.
pub(crate) fn fits(value: &impl Serialize, limit: usize) -> serde_json::Result<bool> {
    match serde_json::to_writer(Counter { bytes: 0, limit }, value) {
        Ok(()) => Ok(true),
        Err(error) if error.is_io() => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::ser::Error;

    #[test]
    fn a_value_fits_up_to_its_own_size() {
        let value = serde_json::json!({"text": "é\n", "list": [1, 2.5, null]});
        let size = serde_json::to_vec(&value).unwrap().len();
        assert_eq!(json_bytes(&value).unwrap(), size);
        assert!(fits(&value, size).unwrap());
        assert!(!fits(&value, size - 1).unwrap());
    }

    #[test]
    fn a_value_that_cannot_be_serialized_is_an_error_not_a_size() {
        struct Broken;
        impl Serialize for Broken {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(S::Error::custom("broken"))
            }
        }
        assert!(json_bytes(&Broken).is_err());
        assert!(fits(&Broken, 10).is_err());
    }
}
