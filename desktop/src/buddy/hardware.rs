//! Device diagrams and physical controls keyed by the advertised hardware model.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlLayout {
    StickS3,
    Waveshare,
    Passport,
    Unknown,
}

pub(crate) struct DeviceProfile {
    pub(crate) diagram: &'static str,
    pub(crate) controls: ControlLayout,
    svg: &'static [u8],
}

impl DeviceProfile {
    pub(crate) fn for_model(model: Option<&str>) -> &'static Self {
        DEVICES
            .iter()
            .find(|(name, _)| Some(*name) == model)
            .map_or(&GENERIC, |(_, profile)| profile)
    }
}

const DEVICES: [(&str, DeviceProfile); 3] = [
    (
        "M5Stack StickS3 (K150)",
        DeviceProfile {
            diagram: "buddy/sticks3.svg",
            controls: ControlLayout::StickS3,
            svg: include_bytes!("../../assets/buddy/sticks3.svg"),
        },
    ),
    (
        "Waveshare ESP32-S3-Touch-AMOLED-2.16",
        DeviceProfile {
            diagram: "buddy/waveshare-216.svg",
            controls: ControlLayout::Waveshare,
            svg: include_bytes!("../../assets/buddy/waveshare-216.svg"),
        },
    ),
    (
        "FoloToy AI Passport",
        DeviceProfile {
            diagram: "buddy/passport.svg",
            controls: ControlLayout::Passport,
            svg: include_bytes!("../../assets/buddy/passport.svg"),
        },
    ),
];

const GENERIC: DeviceProfile = DeviceProfile {
    diagram: "buddy/generic.svg",
    controls: ControlLayout::Unknown,
    svg: include_bytes!("../../assets/buddy/generic.svg"),
};

pub(crate) fn diagram_asset(path: &str) -> Option<&'static [u8]> {
    DEVICES
        .iter()
        .map(|(_, profile)| profile)
        .chain(std::iter::once(&GENERIC))
        .find(|profile| profile.diagram == path)
        .map(|profile| profile.svg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_official_models_to_their_diagrams() {
        for (model, expected) in [
            ("M5Stack StickS3 (K150)", ControlLayout::StickS3),
            (
                "Waveshare ESP32-S3-Touch-AMOLED-2.16",
                ControlLayout::Waveshare,
            ),
            ("FoloToy AI Passport", ControlLayout::Passport),
            ("Example Labs Buddy X1", ControlLayout::Unknown),
        ] {
            let profile = DeviceProfile::for_model(Some(model));
            assert_eq!(profile.controls, expected);
            assert!(diagram_asset(profile.diagram).unwrap().starts_with(b"<svg"));
        }
        assert_eq!(diagram_asset("unrelated.svg"), None);
    }
}
