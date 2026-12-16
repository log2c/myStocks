//! Pure content-size constraints, in logical pixels (never outer-window pixels).
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SizeConstraints {
    min_width: f64,
    min_height: f64,
    ratio_width: f64,
    ratio_height: f64,
}

impl SizeConstraints {
    pub fn new(
        min_width: f32,
        min_height: f32,
        ratio_width: f32,
        ratio_height: f32,
    ) -> Result<Self> {
        for (field, value) in [
            ("min_width", min_width),
            ("min_height", min_height),
            ("ratio_width", ratio_width),
            ("ratio_height", ratio_height),
        ] {
            if !value.is_finite() || value <= 0.0 {
                return Err(Error::invalid(
                    field,
                    "must be finite and strictly positive",
                ));
            }
        }
        let min_width = f64::from(min_width)
            .max(f64::from(min_height) * f64::from(ratio_width) / f64::from(ratio_height));
        let min_height = min_width * f64::from(ratio_height) / f64::from(ratio_width);
        if min_width > f64::from(f32::MAX) || min_height > f64::from(f32::MAX) {
            return Err(Error::invalid(
                "size constraints",
                "effective minimum exceeds f32 range",
            ));
        }
        Ok(Self {
            min_width,
            min_height,
            ratio_width: f64::from(ratio_width),
            ratio_height: f64::from(ratio_height),
        })
    }

    pub fn minimum_size(self) -> (f64, f64) {
        (self.min_width, self.min_height)
    }

    pub fn aspect_size(self) -> (f64, f64) {
        (self.ratio_width, self.ratio_height)
    }

    pub fn ratio(self) -> f64 {
        self.ratio_width / self.ratio_height
    }

    /// Creation/restore policy: preserve a valid width, recompute height, enforce
    /// both minima. Invalid dimensions fall back to the effective minimum.
    pub fn normalize(self, width: f64, height: f64) -> (f64, f64) {
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return self.minimum_size();
        }
        self.from_width(width)
    }

    pub fn from_width(self, width: f64) -> (f64, f64) {
        let maximum = f64::from(f32::MAX).min(f64::from(f32::MAX) * self.ratio());
        let width = if width.is_finite() {
            width.clamp(self.min_width, maximum)
        } else {
            self.min_width
        };
        (width, width * self.ratio_height / self.ratio_width)
    }

    pub fn from_height(self, height: f64) -> (f64, f64) {
        self.from_width(height * self.ratio_width / self.ratio_height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_normalization_and_minimum_are_stable() {
        let chart = SizeConstraints::new(540., 391., 540., 391.).unwrap();
        let normalized = chart.normalize(810., 586.5);
        assert!((normalized.0 - 810.).abs() < 1e-6);
        assert!((normalized.1 - 586.5).abs() < 1e-4);
        let minimum = chart.normalize(100., 10.);
        assert!((minimum.0 - 540.).abs() < 1e-3);
        assert!((minimum.1 - 391.).abs() < 1e-6);
        let from_height = chart.from_height(586.5);
        assert!((from_height.0 - 810.).abs() < 1e-3);
        assert!((from_height.1 - 586.5).abs() < 1e-4);
        let normalized = chart.normalize(920., 640.);
        assert_eq!(normalized.0, 920.);
        assert!((normalized.1 - 920. * 391. / 540.).abs() < 1e-9);
        assert_eq!(chart.normalize(normalized.0, normalized.1), normalized);
        let invalid = chart.normalize(f64::NAN, 391.);
        assert!((invalid.0 - 540.).abs() < 1e-3);
        assert!((invalid.1 - 391.).abs() < 1e-6);
    }

    #[test]
    fn constraints_support_another_ratio_and_mismatched_minima() {
        let settings = SizeConstraints::new(816., 578., 24., 17.).unwrap();
        assert_eq!(settings.minimum_size(), (816., 578.));
        assert_eq!(settings.normalize(840., 595.), (840., 595.));
        let raised = SizeConstraints::new(400., 391., 540., 391.).unwrap();
        let minimum = raised.minimum_size();
        assert!((minimum.0 - 540.).abs() < 1e-3);
        assert!((minimum.1 - 391.).abs() < 1e-6);
    }

    #[test]
    fn invalid_minima_and_ratios_are_rejected() {
        for invalid in [0., -1., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for field in 0..4 {
                let mut values = [540., 391., 540., 391.];
                values[field] = invalid;
                assert!(SizeConstraints::new(values[0], values[1], values[2], values[3]).is_err());
            }
        }
        assert!(SizeConstraints::new(1., f32::MAX, f32::MAX, f32::MIN_POSITIVE).is_err());
    }
}
