//! The filter's controls, config and classic responses.

use super::*;
use crate::control_request::apply_declared;
use crate::factory::ModuleFactory;

/// Controls set by value, for tests that take a [`FilterType`] or build a
/// filter in one expression.
impl Filter {
    pub(super) fn with_filter_type(mut self, filter_type: FilterType) -> Self {
        self.set_filter_type(filter_type);
        self
    }

    pub(super) fn with_cutoff(mut self, cutoff: f32) -> Self {
        self.set_control("cutoff", cutoff).unwrap();
        self
    }

    pub(super) fn with_resonance(mut self, resonance: f32) -> Self {
        self.set_control("resonance", resonance).unwrap();
        self
    }

    pub(super) fn set_filter_type(&mut self, filter_type: FilterType) {
        let position = (0..)
            .find(|&at| FilterType::from_position(at) == Some(filter_type))
            .unwrap();
        apply_declared(self, FILTER_TYPE, RtValue::U32(position)).unwrap();
    }
}

#[test]
fn test_filter_lowpass_attenuates_highs() {
    let mut filter = Filter::new(44100)
        .with_filter_type(FilterType::LowPass)
        .with_cutoff(100.0)
        .with_resonance(0.0);

    let mut output_sum = 0.0f32;
    for i in 0..1000 {
        filter
            .set_input("audio", if i % 2 == 0 { 1.0 } else { -1.0 })
            .unwrap();
        filter.process(1);
        output_sum += filter.get_output("audio").unwrap().abs();
    }

    let avg_output = output_sum / 1000.0;
    assert!(
        avg_output < 0.1,
        "Low-pass should attenuate high frequencies, got avg {}",
        avg_output
    );
}

#[test]
fn config_and_control_share_filter_type_and_modulation_names() {
    let factory = FilterFactory;
    // The control's spellings (`low_pass`) are config spellings too, so a
    // written control value rebuilds from the config.
    let config = serde_json::json!({
        "filter_type": "band_pass",
        "cutoff_mod_depth": 1234.0
    });
    let result = factory.build(44100, &config).unwrap();
    let surface = result.control_surface.unwrap();
    assert_eq!(
        surface.get_control("filter_type").unwrap(),
        "bandpass".into()
    );
    assert_eq!(
        surface.get_control("cutoff_mod_depth").unwrap(),
        1234.0.into()
    );
    assert!(surface.get_control("type").is_err());
    assert!(surface.get_control("cv_amount").is_err());

    let mut filter = Filter::new(44100);
    assert!(filter.set_input("cutoff_mod", 1.0).is_ok());
    assert!(filter.set_input("cutoff_cv", 1.0).is_err());
}

#[test]
fn every_filter_type_spelling_still_loads() {
    let registry = crate::ModuleRegistry::default();
    for (spelled, read) in [
        ("lowpass", "lowpass"),
        ("low_pass", "lowpass"),
        ("LPF", "lowpass"),
        ("low", "lowpass"),
        ("highpass", "highpass"),
        ("high_pass", "highpass"),
        ("hpf", "highpass"),
        ("High", "highpass"),
        ("bandpass", "bandpass"),
        ("band_pass", "bandpass"),
        ("bpf", "bandpass"),
        ("band", "bandpass"),
        ("bell", "bell"),
        ("peak", "bell"),
        ("lowshelf", "lowshelf"),
        ("low_shelf", "lowshelf"),
        ("high_shelf", "highshelf"),
        ("notch", "notch"),
        ("band_stop", "notch"),
    ] {
        let config = serde_json::json!({ "filter_type": spelled });
        let built = registry.build("filter", 48_000, &config).unwrap();
        let surface = built.control_surface.unwrap();
        assert_eq!(surface.get_control("filter_type").unwrap(), read.into());
        surface.set_control("filter_type", spelled.into()).unwrap();
        assert_eq!(surface.get_control("filter_type").unwrap(), read.into());
    }
    let config = serde_json::json!({ "filter_type": "allpass" });
    assert!(registry.build("filter", 48_000, &config).is_err());
    // Anything but text still leaves the default.
    for config in [
        serde_json::json!({ "filter_type": null }),
        serde_json::json!({ "filter_type": 2 }),
    ] {
        let built = registry.build("filter", 48_000, &config).unwrap();
        let surface = built.control_surface.unwrap();
        assert_eq!(
            surface.get_control("filter_type").unwrap(),
            "lowpass".into()
        );
    }
}

#[test]
fn there_is_no_type_alias_for_the_filter_type() {
    // Neither a document's config nor a control write has ever taken
    // `type` for `filter_type`; the declared table does not start to.
    let registry = crate::ModuleRegistry::default();
    let config = serde_json::json!({ "type": "highpass" });
    assert!(registry.build("filter", 48_000, &config).is_err());
    let built = registry
        .build("filter", 48_000, &serde_json::json!({}))
        .unwrap();
    let surface = built.control_surface.unwrap();
    assert!(surface.set_control("type", "highpass".into()).is_err());
}

#[test]
fn controls_clamp_to_their_ranges() {
    let mut filter = Filter::new(44100);
    filter.set_control("cutoff", 5.0).unwrap();
    assert_eq!(filter.get_control("cutoff").unwrap(), 20.0);
    filter.set_control("cutoff", 99999.0).unwrap();
    assert_eq!(filter.get_control("cutoff").unwrap(), 20000.0);
    filter.set_control("resonance", 3.0).unwrap();
    assert_eq!(filter.get_control("resonance").unwrap(), 1.0);
    filter.set_control("cutoff_mod_depth", -1.0).unwrap();
    assert_eq!(filter.get_control("cutoff_mod_depth").unwrap(), 0.0);
    assert!(filter.set_control("filter_type", 7.0).is_err());
    assert!(filter.set_control("cutoff", f32::NAN).is_err());
}

#[test]
fn classic_cutoffs_land_where_they_are_set() {
    for rate in [44_100.0f32, 48_000.0, 96_000.0] {
        let mut hz = 20.0f32;
        while hz <= 0.45 * rate {
            let g = f64::from(shape::classic_prewarp(hz, rate));
            let heard = g.atan() * f64::from(rate) / std::f64::consts::PI;
            let error = (heard / f64::from(hz) - 1.0).abs();
            assert!(error < 1.0e-4, "{hz} Hz at {rate} sounds at {heard}");
            hz *= 1.01;
        }
    }
}

#[test]
fn a_cutoff_past_the_top_stays_finite_and_open() {
    // At 22.05 kHz a 20 kHz cutoff is past Nyquist: it holds just below.
    let g = shape::classic_prewarp(20_000.0, 22_050.0);
    assert!(g.is_finite() && g > 10.0, "{g}");
}

/// A cutoff or resonance input past its range plays as the nearest limit,
/// and one just inside it does not.
#[test]
fn inputs_past_their_range_play_as_its_ends() {
    let render = |port: &str, value: f32, modulation: f32| {
        let mut filter = Filter::new(48_000).with_resonance(0.5);
        filter.set_input(port, value).unwrap();
        filter.set_input("cutoff_mod", modulation).unwrap();
        (0..200)
            .map(|i| {
                let audio = if i % 40 < 20 { 0.5 } else { -0.5 };
                filter.set_input("audio", audio).unwrap();
                filter.process(1);
                filter.get_output("audio").unwrap()
            })
            .collect::<Vec<_>>()
    };
    // The modulation moves the cutoff back into range, so the limit on the
    // sum can't stand in for the input's own.
    for (port, inside, limit, past, modulation) in [
        ("cutoff", 19_000.0, 20_000.0, 30_000.0, -0.5),
        ("cutoff", 25.0, 20.0, -500.0, 0.5),
        ("resonance", 0.01, 0.0, -3.0, 0.0),
        ("resonance", 0.98, 0.99, 5.0, 0.0),
    ] {
        let at_limit = render(port, limit, modulation);
        assert_eq!(render(port, past, modulation), at_limit, "{port} {past}");
        assert_ne!(
            render(port, inside, modulation),
            at_limit,
            "{port} {inside}"
        );
    }
}
