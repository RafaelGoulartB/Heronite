//! Read from `/sys` and `/proc`, which need no service of the desktop and are
//! there inside the Flatpak too.

use std::path::{Path, PathBuf};

use super::{Battery, Bluetooth, Network, SystemStatus};

/// `root`: `/`, or a folder standing for it in tests.
pub(super) fn read(root: &Path) -> SystemStatus {
    SystemStatus {
        battery: battery(&root.join("sys/class/power_supply")),
        network: network(root),
        bluetooth: bluetooth(&root.join("sys/class/bluetooth")),
    }
}

fn text(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map(|dir| dir.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The computer's own batteries together (some laptops have two); a
/// controller's or a mouse's says `Device` in `scope`.
fn battery(supplies: &Path) -> Option<Battery> {
    let own = |dir: &PathBuf| {
        text(dir.join("type")).as_deref() == Some("Battery")
            && text(dir.join("scope")).as_deref() != Some("Device")
            && text(dir.join("present")).as_deref() != Some("0")
    };
    let read: Vec<(u32, bool)> = entries(supplies)
        .iter()
        .filter(|dir| own(dir))
        .filter_map(|dir| {
            let percent: u32 = text(dir.join("capacity"))?.parse().ok()?;
            let discharging = text(dir.join("status")).as_deref() == Some("Discharging");
            Some((percent.min(100), discharging))
        })
        .collect();
    let count = u32::try_from(read.len()).ok().filter(|n| *n > 0)?;
    let percent = read.iter().map(|(p, _)| p).sum::<u32>() / count;
    // Plugged in, one battery may wait ("Not charging") while the other charges.
    Some(Battery { percent: percent as u8, charging: !read.iter().any(|(_, discharging)| *discharging) })
}

fn network(root: &Path) -> Option<Network> {
    let net = root.join("sys/class/net");
    if !net.is_dir() {
        return None;
    }
    let Some(route) = default_route(root) else { return Some(Network::Offline) };
    let is_wifi = |interface: &str| net.join(interface).join("wireless").is_dir() || net.join(interface).join("phy80211").exists();
    let physical = |interface: &str| net.join(interface).join("device").exists();
    // A VPN's interface says nothing of the adapter under it: the Wi-Fi that is up is the one it goes through.
    let wifi = match physical(&route) {
        true => Some(route).filter(|i| is_wifi(i)),
        false => entries(&net)
            .iter()
            .map(|dir| name(dir))
            .find(|i| physical(i) && is_wifi(i) && text(net.join(i).join("operstate")).as_deref() == Some("up")),
    };
    Some(match wifi {
        Some(interface) => Network::Wifi(signal(&text(root.join("proc/net/wireless")).unwrap_or_default(), &interface)),
        None => Network::Wired,
    })
}

/// The interface of the default route: IPv4's with the lowest metric, else IPv6's.
fn default_route(root: &Path) -> Option<String> {
    const UP: u32 = 1;
    let v4 = text(root.join("proc/net/route")).unwrap_or_default();
    let v4 = v4.lines().skip(1).filter_map(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let [interface, destination, _, flags, _, _, metric, mask, ..] = cols[..] else { return None };
        let up = u32::from_str_radix(flags, 16).is_ok_and(|f| f & UP != 0);
        (destination == "00000000" && mask == "00000000" && up).then(|| (metric.parse::<u32>().unwrap_or(u32::MAX), interface.to_string()))
    });
    if let Some((_, interface)) = v4.min() {
        return Some(interface);
    }
    let v6 = text(root.join("proc/net/ipv6_route")).unwrap_or_default();
    let v6 = v6.lines().filter_map(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let [destination, "00", _, _, _, metric, _, _, _, interface] = cols[..] else { return None };
        let everything = destination.bytes().all(|b| b == b'0');
        // `lo` has a default route that rejects, there with no network at all.
        (everything && interface != "lo").then(|| (u32::from_str_radix(metric, 16).unwrap_or(u32::MAX), interface.to_string()))
    });
    v6.min().map(|(_, interface)| interface)
}

/// The link quality of `interface` in `/proc/net/wireless`, out of 70, as a
/// percentage. Kernels without the old wireless extensions have no such file.
fn signal(wireless: &str, interface: &str) -> Option<u8> {
    const BEST: f32 = 70.;
    let line = wireless.lines().find_map(|l| l.trim().strip_prefix(interface)?.strip_prefix(':'))?;
    let link: f32 = line.split_whitespace().nth(1)?.trim_end_matches('.').parse().ok()?;
    Some((link * 100. / BEST).clamp(0., 100.) as u8)
}

/// The kernel lists adapters (`hci0`) and what is connected to them
/// (`hci0:256`) side by side.
fn bluetooth(class: &Path) -> Option<Bluetooth> {
    let all = entries(class);
    let blocked = |adapter: &PathBuf| {
        let switches = entries(adapter);
        let mut switches = switches.iter().filter(|p| name(p).starts_with("rfkill"));
        switches.any(|s| ["soft", "hard"].iter().any(|f| text(s.join(f)).as_deref() == Some("1")))
    };
    let on = all.iter().any(|p| !name(p).contains(':') && !blocked(p));
    let connected = all.iter().any(|p| name(p).contains(':'));
    on.then_some(if connected { Bluetooth::Connected } else { Bluetooth::On })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTES: &str = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n";

    fn write(root: &Path, file: &str, body: &str) {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn route(interface: &str, metric: u32) -> String {
        format!("{interface}\t00000000\t0101A8C0\t0003\t0\t0\t{metric}\t00000000\t0\t0\t0\n")
    }

    #[test]
    fn the_computers_batteries_are_read_and_a_controllers_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert_eq!(read(root).battery, None);
        write(root, "sys/class/power_supply/AC/type", "Mains\n");
        write(root, "sys/class/power_supply/ps-controller-battery-aa/type", "Battery\n");
        write(root, "sys/class/power_supply/ps-controller-battery-aa/scope", "Device\n");
        write(root, "sys/class/power_supply/ps-controller-battery-aa/capacity", "10\n");
        assert_eq!(read(root).battery, None);
        write(root, "sys/class/power_supply/BAT0/type", "Battery\n");
        write(root, "sys/class/power_supply/BAT0/capacity", "80\n");
        write(root, "sys/class/power_supply/BAT0/status", "Discharging\n");
        assert_eq!(read(root).battery, Some(Battery { percent: 80, charging: false }));
        write(root, "sys/class/power_supply/BAT0/status", "Charging\n");
        write(root, "sys/class/power_supply/BAT1/type", "Battery\n");
        write(root, "sys/class/power_supply/BAT1/capacity", "60\n");
        write(root, "sys/class/power_supply/BAT1/status", "Not charging\n");
        assert_eq!(read(root).battery, Some(Battery { percent: 70, charging: true }));
    }

    #[test]
    fn the_network_is_the_default_routes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert_eq!(read(root).network, None, "nothing to read");
        write(root, "sys/class/net/enp5s0/device/vendor", "0x10ec");
        write(root, "sys/class/net/wlan0/device/vendor", "0x14c3");
        write(root, "sys/class/net/wlan0/wireless/link", "0");
        write(root, "sys/class/net/wlan0/operstate", "up\n");
        write(root, "proc/net/route", ROUTES);
        write(root, "proc/net/ipv6_route", &format!("{0} 00 {0} 00 {0} ffffffff 00000001 00000000 00200200       lo\n", "0".repeat(32)));
        assert_eq!(read(root).network, Some(Network::Offline));

        write(root, "proc/net/route", &format!("{ROUTES}{}{}", route("wlan0", 600), route("enp5s0", 100)));
        assert_eq!(read(root).network, Some(Network::Wired), "the lowest metric");

        write(root, "proc/net/route", &format!("{ROUTES}{}", route("wlan0", 600)));
        assert_eq!(read(root).network, Some(Network::Wifi(None)), "no signal told");
        let header = "Inter-| sta-|   Quality        |   Discarded packets\n face | tus | link level noise |  nwid  crypt\n";
        write(root, "proc/net/wireless", &format!("{header} wlan0: 0000   35.  -75.  -256        0      0\n"));
        assert_eq!(read(root).network, Some(Network::Wifi(Some(50))));

        write(root, "sys/class/net/tun0/operstate", "unknown\n");
        write(root, "proc/net/route", &format!("{ROUTES}{}", route("tun0", 50)));
        assert_eq!(read(root).network, Some(Network::Wifi(Some(50))), "a VPN over Wi-Fi");
        write(root, "sys/class/net/wlan0/operstate", "down\n");
        assert_eq!(read(root).network, Some(Network::Wired), "a VPN over a cable");
    }

    #[test]
    fn a_network_of_ipv6_alone_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(root, "sys/class/net/enp5s0/device/vendor", "0x10ec");
        let zero = "0".repeat(32);
        write(
            root,
            "proc/net/ipv6_route",
            &format!("{zero} 00 {zero} 00 fe800000000000000000000000000001 00000064 00000001 00000000 00000003   enp5s0\n"),
        );
        assert_eq!(read(root).network, Some(Network::Wired));
    }

    #[test]
    fn bluetooth_blocked_is_off() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert_eq!(read(root).bluetooth, None);
        write(root, "sys/class/bluetooth/hci0/rfkill1/soft", "1\n");
        write(root, "sys/class/bluetooth/hci0/rfkill1/hard", "0\n");
        assert_eq!(read(root).bluetooth, None);
        write(root, "sys/class/bluetooth/hci0/rfkill1/soft", "0\n");
        assert_eq!(read(root).bluetooth, Some(Bluetooth::On));
        // Windows takes no `:` in a file name.
        if cfg!(unix) {
            write(root, "sys/class/bluetooth/hci0:256/uevent", "");
            assert_eq!(read(root).bluetooth, Some(Bluetooth::Connected));
        }
    }
}
