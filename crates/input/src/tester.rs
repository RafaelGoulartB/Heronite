//! Read-only snapshots. Never grab a pad or subscribe to a keyboard.
use evdev::{raw_stream::RawDevice, KeyCode};
use std::{io, path::Path};

#[derive(Clone, Default, PartialEq)]
pub struct Reading {
    pub pressed: Vec<&'static str>,
    // LX, LY, RX, RY, LT, RT, normalized to percent.
    pub axes: [i32; 6],
}
pub struct Tester(RawDevice);
impl Tester {
    pub fn open(path: &Path) -> io::Result<Self> {
        let dev = RawDevice::open(path)?;
        if !dev.supported_keys().is_some_and(|k| k.contains(KeyCode::BTN_SOUTH)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self(dev))
    }
    pub fn read(&self) -> io::Result<Reading> {
        let mut r = Reading::default();
        let keys = self.0.get_key_state()?;
        for (code, label) in [
            (304, "South"),
            (305, "East"),
            (307, "North"),
            (308, "West"),
            (310, "LeftBumper"),
            (311, "RightBumper"),
            (312, "LeftTrigger"),
            (313, "RightTrigger"),
            (314, "Select"),
            (315, "Start"),
            (316, "Guide"),
            (317, "LeftStick"),
            (318, "RightStick"),
            (544, "DPadUp"),
            (545, "DPadDown"),
            (546, "DPadLeft"),
            (547, "DPadRight"),
            // InputPlumber's Xbox Elite output uses BTN_TRIGGER_HAPPY5..8.
            (0x2c4, "RightPaddle1"),
            (0x2c5, "RightPaddle2"),
            (0x2c6, "LeftPaddle1"),
            (0x2c7, "LeftPaddle2"),
        ] {
            if keys.contains(KeyCode::new(code)) {
                r.pressed.push(label);
            }
        }
        for (axis, info) in self.0.get_absinfo()? {
            let val = info.value();
            if matches!(axis.0, 16 | 17) && val != 0 {
                let key = match (axis.0, val < 0) {
                    (16, true) => "DPadLeft",
                    (16, false) => "DPadRight",
                    (_, true) => "DPadUp",
                    _ => "DPadDown",
                };
                if !r.pressed.contains(&key) {
                    r.pressed.push(key);
                }
            }
            let i = match axis.0 {
                0 => 0,
                1 => 1,
                3 => 2,
                4 => 3,
                2 => 4,
                5 => 5,
                _ => continue,
            };
            r.axes[i] = percent(val, info.minimum(), info.maximum(), i >= 4);
        }
        Ok(r)
    }
}
fn percent(value: i32, min: i32, max: i32, trigger: bool) -> i32 {
    if max <= min {
        return 0;
    }
    let part = (value.clamp(min, max) as f64 - min as f64) / (max as f64 - min as f64);
    if trigger {
        (part * 100.).round() as i32
    } else {
        (part * 200. - 100.).round() as i32
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn axis_ranges() {
        assert_eq!(percent(0, -32768, 32767, false), 0);
        assert_eq!(percent(255, 0, 255, true), 100);
        assert_eq!(percent(0, 0, 255, false), -100);
        assert_eq!(percent(42, 1, 1, false), 0);
    }
}
