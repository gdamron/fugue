//! What the browser bindings (`crate::wasm`) work out themselves, apart from
//! JavaScript's types so that it is tested natively.

use serde::Serialize;

use crate::rpc::{RpcError, RpcErrorCode};
use crate::{ForcedSlow, ReloadError, ViewReading};

/// Slots in the buffer `takeViewsInto` fills.
pub(crate) const VIEWS_LEN: usize = 9;

/// `reading` in the order `takeViewsInto` documents, NaN for what is absent.
/// Allocates nothing: an audio thread reads it.
pub(crate) fn view_slots(reading: &ViewReading) -> [f64; VIEWS_LEN] {
    let levels = &reading.levels;
    let absent = |value: Option<f32>| value.map_or(f64::NAN, f64::from);
    [
        f64::from(levels.left_peak),
        f64::from(levels.right_peak),
        absent(levels.left_rms),
        absent(levels.right_rms),
        levels.frames as f64,
        levels.left_overs as f64,
        levels.right_overs as f64,
        levels.non_finite_samples as f64,
        reading.beats.unwrap_or(f64::NAN),
    ]
}

/// The hook `setForcedSlow(share, stallMs)` asks for.
pub(crate) fn forced_slow(share: f32, stall_ms: f32) -> ForcedSlow {
    if share > 0.0 && share.is_finite() {
        ForcedSlow::Share(share)
    } else if stall_ms > 0.0 && stall_ms.is_finite() {
        ForcedSlow::StallEverySecond { ms: stall_ms }
    } else {
        ForcedSlow::Off
    }
}

/// `ms`, a ttl, as the daemon reads one: a whole number of milliseconds,
/// 0 or more, or its `invalid_request`.
pub(crate) fn whole_ms(ms: f64) -> Result<u64, RpcError> {
    if ms.is_finite() && ms >= 0.0 && ms.fract() == 0.0 && ms <= u64::MAX as f64 {
        return Ok(ms as u64);
    }
    Err(invalid(format!(
        "invalid ttl_ms {ms}: expected a whole number of milliseconds, 0 or more; nothing was applied"
    )))
}

/// The daemon's `invalid_request` error.
pub(crate) fn invalid(message: String) -> RpcError {
    RpcError::new(RpcErrorCode::InvalidRequest, message)
}

/// `error` as JSON text a host can parse, or its message should it not
/// serialize.
pub(crate) fn error_text(error: &RpcError) -> String {
    serde_json::to_string(error).unwrap_or_else(|_| error.message.clone())
}

/// A reload's refusal as the JSON text a binding throws.
pub(crate) fn reload_refusal(error: ReloadError) -> String {
    let body = match error {
        ReloadError::Invalid(reason) => serde_json::json!({ "invalid": reason }),
        ReloadError::Apply(error) => serde_json::json!({ "apply": RpcError::from(error) }),
    };
    body.to_string()
}

/// `value` as JSON text made through a `Value`, so an f32 reads back as the
/// f64 it holds, as the daemon gives it.
pub(crate) fn exact_json(value: &impl Serialize) -> serde_json::Result<String> {
    serde_json::to_value(value).map(|value| value.to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::{GraphCommandError, OfflineLevels};

    #[test]
    fn view_slots_follow_the_documented_order() {
        let mut reading = ViewReading {
            levels: OfflineLevels {
                left_peak: 0.5,
                right_peak: 0.25,
                left_rms: Some(0.125),
                right_rms: Some(0.0625),
                frames: 128,
                left_overs: 1,
                right_overs: 2,
                non_finite_samples: 3,
            },
            beats: Some(4.5),
        };
        let slots = [0.5, 0.25, 0.125, 0.0625, 128.0, 1.0, 2.0, 3.0, 4.5];
        assert_eq!(view_slots(&reading), slots);
        reading.levels.left_rms = None;
        reading.beats = None;
        let absent = view_slots(&reading);
        assert!(absent[2].is_nan() && absent[8].is_nan());
        assert_eq!(absent[3], 0.0625);
    }

    #[test]
    fn a_share_wins_over_a_stall_and_neither_is_off() {
        assert_eq!(forced_slow(0.9, 20.0), ForcedSlow::Share(0.9));
        let stall = ForcedSlow::StallEverySecond { ms: 20.0 };
        for share in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(forced_slow(share, 20.0), stall);
            assert_eq!(forced_slow(share, f32::NAN), ForcedSlow::Off);
            assert_eq!(forced_slow(share, 0.0), ForcedSlow::Off);
        }
    }

    #[test]
    fn a_ttl_is_a_whole_number_of_milliseconds() {
        assert_eq!(whole_ms(0.0).unwrap(), 0);
        assert_eq!(whole_ms(1500.0).unwrap(), 1500);
        for refused in [-1.0, 0.5, f64::NAN, f64::INFINITY, 1e300] {
            let error = whole_ms(refused).unwrap_err();
            assert_eq!(error.code, RpcErrorCode::InvalidRequest);
            assert!(error.message.contains("ttl_ms"), "{}", error.message);
        }
    }

    #[test]
    fn refusals_are_json_a_host_can_parse() {
        let read = |text: String| serde_json::from_str::<Value>(&text).unwrap();
        let error = read(error_text(&invalid("no".to_string())));
        assert_eq!(error["code"], "invalid_request");
        assert_eq!(error["message"], "no");
        let document = ReloadError::Invalid("no \"dac\"".to_string());
        assert_eq!(
            read(reload_refusal(document)),
            json!({ "invalid": "no \"dac\"" })
        );
        let apply = ReloadError::Apply(GraphCommandError::AudioThreadStopped);
        let refused = read(reload_refusal(apply));
        assert!(refused["apply"]["code"].is_string(), "{refused}");
        assert!(refused["apply"]["message"].is_string(), "{refused}");
    }

    #[test]
    fn a_number_reads_back_as_the_f64_it_holds() {
        assert_eq!(
            exact_json(&0.1_f32).unwrap(),
            f64::from(0.1_f32).to_string()
        );
    }
}
