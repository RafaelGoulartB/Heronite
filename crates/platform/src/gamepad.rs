//! XInput 1.4 queries: the documented ones, and two undocumented exports:
//! [`product`] and the Guide button in [`state`].

use std::io;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{ERROR_DEVICE_NOT_CONNECTED, ERROR_SUCCESS};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows_sys::Win32::UI::Input::XboxController::{
    XInputGetBatteryInformation, XInputGetState, BATTERY_DEVTYPE_GAMEPAD, BATTERY_LEVEL_EMPTY, BATTERY_LEVEL_FULL, BATTERY_LEVEL_LOW,
    BATTERY_LEVEL_MEDIUM, BATTERY_TYPE_ALKALINE, BATTERY_TYPE_DISCONNECTED, BATTERY_TYPE_NIMH, BATTERY_TYPE_UNKNOWN, BATTERY_TYPE_WIRED,
    XINPUT_BATTERY_INFORMATION, XINPUT_CAPABILITIES, XINPUT_STATE, XUSER_MAX_COUNT,
};

pub const CONTROLLER_COUNT: u32 = XUSER_MAX_COUNT;

/// `State::buttons` bit of the Guide button: only set where `XInputGetStateEx`
/// exists (every XInput 1.4).
pub const GUIDE: u16 = 0x0400;

/// A snapshot of the controls (with [`GUIDE`]); stick axes are signed and
/// positive Y points up. Trigger values span 0..=255.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
}

/// `None` means the slot is disconnected, not that a native call failed.
pub fn state(index: u32) -> io::Result<Option<State>> {
    validate_index(index)?;
    let mut state = StateEx::default();
    let status = match state_ex() {
        // SAFETY: the slot is valid and `state` is the larger structure the
        // export fills (XINPUT_STATE, then a reserved DWORD).
        Some(get) => unsafe { get(index, &mut state) },
        // SAFETY: the slot is valid and `state.state` is writable for the duration of the call.
        None => unsafe { XInputGetState(index, &mut state.state) },
    };
    match status {
        ERROR_SUCCESS => Ok(Some(from_native(&state.state))),
        ERROR_DEVICE_NOT_CONNECTED => Ok(None),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// Coarse wireless charge (0, 33, 67, 100 percent).
pub fn battery(index: u32) -> io::Result<Option<u8>> {
    validate_index(index)?;
    let mut battery = XINPUT_BATTERY_INFORMATION::default();
    // SAFETY: the slot is valid and `battery` is a writable native structure.
    let status = unsafe { XInputGetBatteryInformation(index, BATTERY_DEVTYPE_GAMEPAD, &mut battery) };
    match status {
        ERROR_SUCCESS => battery_percent(battery.BatteryType, battery.BatteryLevel),
        ERROR_DEVICE_NOT_CONNECTED => Ok(None),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// The USB vendor and product id of the controller in slot `index`, to tell
/// which one it is (many report their battery their own way.
pub fn product(index: u32) -> io::Result<Option<(u16, u16)>> {
    validate_index(index)?;
    let Some(caps_ex) = caps_ex() else { return Ok(None) };
    let mut caps = CapabilitiesEx::default();
    // SAFETY: the slot is valid and `caps` is the structure the export fills
    // (the documented XINPUT_CAPABILITIES, then the ids).
    let status = unsafe { caps_ex(1, index, 0, &mut caps) };
    match status {
        ERROR_SUCCESS => Ok((caps.vendor != 0).then_some((caps.vendor, caps.product))),
        ERROR_DEVICE_NOT_CONNECTED => Ok(None),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

#[repr(C)]
#[derive(Default)]
struct CapabilitiesEx {
    caps: XINPUT_CAPABILITIES,
    vendor: u16,
    product: u16,
    version: u16,
    unknown1: u16,
    unknown2: u32,
}

type CapsExFn = unsafe extern "system" fn(u32, u32, u32, *mut CapabilitiesEx) -> u32;

/// `XInputGetStateEx`'s structure: `XINPUT_STATE` with [`GUIDE`] in its
/// buttons, then a reserved DWORD.
#[repr(C)]
#[derive(Default)]
struct StateEx {
    state: XINPUT_STATE,
    reserved: u32,
}

type StateExFn = unsafe extern "system" fn(u32, *mut StateEx) -> u32;

/// Export `ordinal` of xinput1_4, looked up once.
fn export(found: &'static OnceLock<Option<usize>>, ordinal: usize) -> Option<usize> {
    *found.get_or_init(|| {
        let name: Vec<u16> = "xinput1_4.dll".encode_utf16().chain([0]).collect();
        // SAFETY: the name is NUL-terminated; the DLL stays loaded for the
        // process (XInputGetState links it already).
        let module = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return None;
        }
        // SAFETY: an ordinal lookup (the "name" is the ordinal, as MAKEINTRESOURCEA does).
        let proc = unsafe { GetProcAddress(module, ordinal as *const u8) };
        proc.map(|p| p as usize)
    })
}

fn caps_ex() -> Option<CapsExFn> {
    static FOUND: OnceLock<Option<usize>> = OnceLock::new();
    // SAFETY: the address is export 108 of xinput1_4, whose signature
    // `CapsExFn` is (DWORD, DWORD, DWORD, struct*) -> DWORD.
    export(&FOUND, 108).map(|a| unsafe { std::mem::transmute::<usize, CapsExFn>(a) })
}

/// `XInputGetStateEx`: `XInputGetState` with the Guide button.
fn state_ex() -> Option<StateExFn> {
    static FOUND: OnceLock<Option<usize>> = OnceLock::new();
    // SAFETY: the address is export 100 of xinput1_4, whose signature
    // `StateExFn` is (DWORD, struct*) -> DWORD.
    export(&FOUND, 100).map(|a| unsafe { std::mem::transmute::<usize, StateExFn>(a) })
}

fn validate_index(index: u32) -> io::Result<()> {
    if index < CONTROLLER_COUNT {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidInput, "XInput controller index must be between 0 and 3"))
    }
}

fn from_native(state: &XINPUT_STATE) -> State {
    let pad = &state.Gamepad;
    State {
        buttons: pad.wButtons,
        left_trigger: pad.bLeftTrigger,
        right_trigger: pad.bRightTrigger,
        left_x: pad.sThumbLX,
        left_y: pad.sThumbLY,
        right_x: pad.sThumbRX,
    }
}

fn battery_percent(kind: u8, level: u8) -> io::Result<Option<u8>> {
    match kind {
        BATTERY_TYPE_DISCONNECTED | BATTERY_TYPE_WIRED | BATTERY_TYPE_UNKNOWN => Ok(None),
        BATTERY_TYPE_ALKALINE | BATTERY_TYPE_NIMH => match level {
            BATTERY_LEVEL_EMPTY => Ok(Some(0)),
            BATTERY_LEVEL_LOW => Ok(Some(33)),
            BATTERY_LEVEL_MEDIUM => Ok(Some(67)),
            BATTERY_LEVEL_FULL => Ok(Some(100)),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, format!("unknown XInput battery level {level}"))),
        },
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, format!("unknown XInput battery type {kind}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_is_coarse_and_unknown_is_not_a_charge() {
        for kind in [BATTERY_TYPE_ALKALINE, BATTERY_TYPE_NIMH] {
            for (level, percent) in
                [(BATTERY_LEVEL_EMPTY, 0), (BATTERY_LEVEL_LOW, 33), (BATTERY_LEVEL_MEDIUM, 67), (BATTERY_LEVEL_FULL, 100)]
            {
                assert_eq!(battery_percent(kind, level).unwrap(), Some(percent));
            }
        }
        for kind in [BATTERY_TYPE_DISCONNECTED, BATTERY_TYPE_WIRED, BATTERY_TYPE_UNKNOWN] {
            assert_eq!(battery_percent(kind, BATTERY_LEVEL_FULL).unwrap(), None);
        }
        assert_eq!(battery_percent(42, 0).unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(battery_percent(BATTERY_TYPE_NIMH, 42).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn the_guide_export_is_found_and_reads_slots() {
        assert!(state_ex().is_some(), "XInput 1.4 has XInputGetStateEx");
        assert_eq!(std::mem::size_of::<StateEx>(), 20);
        for index in 0..CONTROLLER_COUNT {
            state(index).unwrap();
        }
    }

    #[test]
    fn invalid_slots_fail_before_native_calls() {
        assert_eq!(state(CONTROLLER_COUNT).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(battery(u32::MAX).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(product(CONTROLLER_COUNT).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
}
