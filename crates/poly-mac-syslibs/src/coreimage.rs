//! Clean-room `CoreImage.framework` (`<CoreImage/CIDetector.h>`, `<CoreImage/CIImage.h>`).

use alloc::string::String;

pub const CI_DETECTOR_ACCURACY: &str = "CIDetectorAccuracy";
pub const CI_DETECTOR_ACCURACY_HIGH: &str = "CIDetectorAccuracyHigh";
pub const CI_DETECTOR_ACCURACY_LOW: &str = "CIDetectorAccuracyLow";
pub const CI_DETECTOR_TYPE_FACE: &str = "CIDetectorTypeFace";
pub const CI_DETECTOR_TYPE_TEXT: &str = "CIDetectorTypeText";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectorConfig {
    pub detector_type: String,
    pub high_accuracy: bool,
}

impl DetectorConfig {
    pub fn new(detector_type: &str, accuracy: Option<&str>) -> Self {
        let high = matches!(accuracy, Some(CI_DETECTOR_ACCURACY_HIGH));
        Self { detector_type: String::from(detector_type), high_accuracy: high }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageExtent {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl ImageExtent {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detector_config_defaults_and_accuracy() {
        let d = DetectorConfig::new(CI_DETECTOR_TYPE_FACE, Some(CI_DETECTOR_ACCURACY_HIGH));
        assert_eq!(d.detector_type, "CIDetectorTypeFace");
        assert!(d.high_accuracy);
        let d2 = DetectorConfig::new(CI_DETECTOR_TYPE_TEXT, Some(CI_DETECTOR_ACCURACY_LOW));
        assert!(!d2.high_accuracy);
    }
}
