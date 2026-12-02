use objc2_foundation::{ns_string, NSString, NSUserDefaults};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub color: [f64; 3],
    pub animated: bool,
    pub width: f64,
    pub opacity: f64,
    pub fade_ms: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            color: [1.0; 3],
            animated: false,
            width: 6.0,
            opacity: 0.95,
            fade_ms: 200,
        }
    }
}

impl Settings {
    pub fn set_solid_color(&mut self, color: [f64; 3]) {
        self.color = color;
        self.animated = false;
    }

    pub fn color_at(&self, dark: bool, elapsed_ms: u64) -> [f64; 3] {
        if !self.animated {
            return self.color;
        }
        aurora_color(dark, elapsed_ms)
    }

    pub fn load() -> Self {
        let defaults = NSUserDefaults::standardUserDefaults();
        Self::read_from(&defaults)
    }

    fn read_from(defaults: &NSUserDefaults) -> Self {
        let fallback = Self::default();
        // stringForKey also accepts stored numbers, while letting us distinguish
        // a missing or malformed value from a deliberately chosen zero.
        let number = |key: &NSString, min: f64, max: f64, default: f64| {
            defaults
                .stringForKey(key)
                .and_then(|s| s.to_string().parse::<f64>().ok())
                .filter(|value| (min..=max).contains(value))
                .unwrap_or(default)
        };
        Self {
            animated: defaults.boolForKey(ns_string!("trailAnimated")),
            color: [
                number(ns_string!("trailRed"), 0.0, 1.0, fallback.color[0]),
                number(ns_string!("trailGreen"), 0.0, 1.0, fallback.color[1]),
                number(ns_string!("trailBlue"), 0.0, 1.0, fallback.color[2]),
            ],
            width: number(ns_string!("trailWidth"), 1.0, 40.0, fallback.width),
            opacity: number(ns_string!("trailOpacity"), 0.0, 1.0, fallback.opacity),
            fade_ms: number(
                ns_string!("trailFadeMs"),
                50.0,
                2000.0,
                fallback.fade_ms as f64,
            )
            .round() as u64,
        }
    }

    pub fn save(&self) {
        let defaults = NSUserDefaults::standardUserDefaults();
        self.write_to(&defaults);
    }

    fn write_to(&self, defaults: &NSUserDefaults) {
        defaults.setBool_forKey(self.animated, ns_string!("trailAnimated"));
        for (key, value) in [
            (ns_string!("trailRed"), self.color[0]),
            (ns_string!("trailGreen"), self.color[1]),
            (ns_string!("trailBlue"), self.color[2]),
            (ns_string!("trailWidth"), self.width),
            (ns_string!("trailOpacity"), self.opacity),
            (ns_string!("trailFadeMs"), self.fade_ms as f64),
        ] {
            defaults.setDouble_forKey(value, key);
        }
    }
}

fn aurora_color(dark: bool, elapsed_ms: u64) -> [f64; 3] {
    // Each GNOME Aurora stop transitions to the next over 500 ms.
    let stops = if dark {
        [[0xFF, 0x6B, 0x6B], [0x4E, 0xCD, 0xC4], [0xFF, 0xE6, 0x6D]]
    } else {
        [[0xA6, 0x46, 0x46], [0x33, 0x85, 0x7F], [0xA6, 0x96, 0x47]]
    };
    let index = ((elapsed_ms / 500) % 3) as usize;
    let fraction = (elapsed_ms % 500) as f64 / 500.0;
    std::array::from_fn(|channel| {
        let from = f64::from(stops[index][channel]);
        let to = f64::from(stops[(index + 1) % 3][channel]);
        (from + (to - from) * fraction) / 255.0
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(isize)]
pub enum Preset {
    #[default]
    Custom = 0,
    Basic = 1,
    Spark = 2,
    Aurora = 3,
}

impl Preset {
    pub const ALL: [Self; 4] = [Self::Basic, Self::Spark, Self::Aurora, Self::Custom];

    pub fn name(self) -> &'static str {
        match self {
            Self::Custom => "Custom",
            Self::Basic => "Basic",
            Self::Spark => "Spark",
            Self::Aurora => "Aurora",
        }
    }

    pub fn from_tag(tag: isize) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| *preset as isize == tag)
    }

    pub fn load() -> Self {
        let tag = NSUserDefaults::standardUserDefaults().integerForKey(ns_string!("trailPreset"));
        Self::from_tag(tag).unwrap_or_default()
    }

    pub fn save(self) {
        NSUserDefaults::standardUserDefaults()
            .setInteger_forKey(self as isize, ns_string!("trailPreset"));
    }

    pub fn settings(self, custom: Settings, dark: bool) -> Settings {
        let (color, width) = match self {
            Self::Custom => return custom,
            Self::Basic => (if dark { [1.0; 3] } else { [0.0; 3] }, 8.0),
            Self::Spark => (
                if dark {
                    [1.0, 0.843, 0.0]
                } else {
                    [0.863, 0.078, 0.235]
                },
                2.0,
            ),
            Self::Aurora => (aurora_color(dark, 0), 8.0),
        };
        Settings {
            animated: self == Self::Aurora,
            color,
            width,
            opacity: 1.0,
            fade_ms: 200,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_match_gnome_in_both_appearances() {
        let custom = Settings::default();
        for (preset, dark, width, color) in [
            (Preset::Basic, false, 8.0, [0.0; 3]),
            (Preset::Basic, true, 8.0, [1.0; 3]),
            (Preset::Spark, false, 2.0, [0.863, 0.078, 0.235]),
            (Preset::Spark, true, 2.0, [1.0, 0.843, 0.0]),
            (
                Preset::Aurora,
                false,
                8.0,
                [166., 70., 70.].map(|n| n / 255.),
            ),
            (
                Preset::Aurora,
                true,
                8.0,
                [255., 107., 107.].map(|n| n / 255.),
            ),
        ] {
            assert_eq!(
                preset.settings(custom, dark),
                Settings {
                    animated: preset == Preset::Aurora,
                    color,
                    width,
                    fade_ms: 200,
                    opacity: 1.0
                }
            );
        }
        assert_eq!(Preset::Custom.settings(custom, true), custom);
        assert_eq!(Preset::from_tag(99).unwrap_or_default(), Preset::Custom);
    }

    #[test]
    fn edited_aurora_survives_reload_and_only_color_selection_stops_animation() {
        use objc2::AnyThread;
        let suite = NSString::from_str(&format!("MouseTail.Tests.Aurora.{}", std::process::id()));
        let open =
            || NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&suite)).unwrap();
        let defaults = open();
        defaults.removePersistentDomainForName(&suite);
        // Existing custom settings have no animation key and must stay solid.
        defaults.setDouble_forKey(12.0, ns_string!("trailWidth"));
        let legacy = Settings::read_from(&defaults);
        assert_eq!(legacy.width, 12.0);
        assert!(!legacy.animated);

        let mut edited = Preset::Aurora.settings(legacy, false);
        edited.width = 4.0;
        edited.opacity = 0.25;
        edited.fade_ms = 750;
        edited.write_to(&defaults);
        let mut restored = Preset::Custom.settings(Settings::read_from(&open()), true);
        assert_eq!(restored.width, edited.width);
        assert_eq!(restored.opacity, edited.opacity);
        assert_eq!(restored.fade_ms, edited.fade_ms);
        assert!(restored.animated);
        for dark in [false, true] {
            assert_ne!(restored.color_at(dark, 0), restored.color_at(dark, 500));
        }

        // Even explicitly picking the palette's initial color makes a solid trail.
        restored.set_solid_color(restored.color);
        restored.write_to(&defaults);
        let solid = Settings::read_from(&open());
        assert!(!solid.animated);
        assert_eq!(solid.color_at(false, 0), solid.color_at(false, 500));
        defaults.removePersistentDomainForName(&suite);
    }

    #[test]
    fn aurora_interpolates_and_wraps_back_to_first_stop() {
        let settings = Preset::Aurora.settings(Settings::default(), true);
        let color = |ms| settings.color_at(true, ms);
        assert_eq!(color(250), [166.5, 156., 151.5].map(|n| n / 255.));
        assert_eq!(color(500), [78., 205., 196.].map(|n| n / 255.));
        assert_eq!(color(1250), [255., 168.5, 108.].map(|n| n / 255.));
        assert_eq!(color(1500), color(0));
    }
}
