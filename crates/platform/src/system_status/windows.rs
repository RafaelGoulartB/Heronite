use windows::core::HSTRING;
use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Devices::Radios::{Radio, RadioKind, RadioState};
use windows::Networking::Connectivity::{ConnectionProfile, NetworkConnectivityLevel, NetworkInformation};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

use super::{Battery, Bluetooth, Network, SystemStatus};

pub(super) fn read() -> SystemStatus {
    crate::com::keep_mta();
    SystemStatus { battery: battery(), network: Some(network()), bluetooth: bluetooth() }
}

fn battery() -> Option<Battery> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is writable for the duration of the call. 0 is a failure.
    let ok = unsafe { GetSystemPowerStatus(&mut status) } != 0;
    ok.then(|| battery_of(status.BatteryFlag, status.BatteryLifePercent, status.ACLineStatus)).flatten()
}

fn battery_of(flag: u8, percent: u8, ac: u8) -> Option<Battery> {
    const NO_BATTERY: u8 = 0x80;
    const UNKNOWN: u8 = 0xff;
    const AC_ONLINE: u8 = 1;
    // `UNKNOWN` has every bit, `NO_BATTERY` too.
    if flag & NO_BATTERY != 0 || percent == UNKNOWN {
        return None;
    }
    Some(Battery { percent: percent.min(100), charging: ac == AC_ONLINE })
}

fn network() -> Network {
    // Windows answers with no profile (an error here) when nothing is connected.
    let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else { return Network::Offline };
    if let Some(wifi) = wifi(&profile) {
        return wifi;
    }
    // A VPN's profile says nothing of the adapter under it: look for the Wi-Fi it goes through.
    if is_virtual(&profile) {
        let all = NetworkInformation::GetConnectionProfiles().map(|list| list.into_iter().collect::<Vec<_>>()).unwrap_or_default();
        let connected = |p: &ConnectionProfile| p.GetNetworkConnectivityLevel().is_ok_and(|l| l != NetworkConnectivityLevel::None);
        if let Some(wifi) = all.iter().filter(|p| connected(p)).find_map(wifi) {
            return wifi;
        }
    }
    Network::Wired
}

fn wifi(profile: &ConnectionProfile) -> Option<Network> {
    if !profile.IsWlanConnectionProfile().unwrap_or(false) {
        return None;
    }
    // 0 to 5 bars.
    let bars = profile.GetSignalBars().and_then(|bars| bars.Value()).ok();
    Some(Network::Wifi(bars.map(|bars| bars.min(5) * 20)))
}

/// Not an Ethernet adapter: a tunnel or another adapter made by software.
fn is_virtual(profile: &ConnectionProfile) -> bool {
    const ETHERNET: u32 = 6;
    profile.NetworkAdapter().and_then(|a| a.IanaInterfaceType()).is_ok_and(|kind| kind != ETHERNET)
}

fn bluetooth() -> Option<Bluetooth> {
    let radios = Radio::GetRadiosAsync().and_then(|op| op.join()).ok()?;
    let on = |r: &Radio| r.Kind().is_ok_and(|k| k == RadioKind::Bluetooth) && r.State().is_ok_and(|s| s == RadioState::On);
    radios.into_iter().any(|r| on(&r)).then(|| if any_connected() { Bluetooth::Connected } else { Bluetooth::On })
}

fn any_connected() -> bool {
    let any = |selector: windows::core::Result<HSTRING>| {
        selector
            .and_then(|s| DeviceInformation::FindAllAsyncAqsFilter(&s))
            .and_then(|op| op.join())
            .and_then(|found| found.Size())
            .is_ok_and(|n| n > 0)
    };
    any(BluetoothDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected))
        || any(BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_battery_is_told_from_none_and_unknown() {
        assert_eq!(battery_of(0, 62, 0), Some(Battery { percent: 62, charging: false }));
        assert_eq!(battery_of(8, 62, 1), Some(Battery { percent: 62, charging: true }));
        assert_eq!(battery_of(1, 100, 1), Some(Battery { percent: 100, charging: true }), "full and plugged in");
        assert_eq!(battery_of(128, 255, 1), None, "a desktop computer");
        assert_eq!(battery_of(255, 255, 255), None, "unknown");
        assert_eq!(battery_of(0, 255, 0), None, "a battery that does not tell its charge");
    }

    #[test]
    fn this_computer_answers() {
        let status = read();
        assert!(status.network.is_some(), "{status:?}");
    }
}
