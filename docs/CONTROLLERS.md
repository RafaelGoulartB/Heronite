# Controller profiles on Linux

Open **Settings → Controller → Controller profiles → Manage**. Console mode has a **Controller** section under **While playing**. Existing controller shortcuts work independently of these optional profiles.

## Play with Xbox controls over Bluetooth

1. Pair the pad in Linux. Some controllers, including the GameSir Cyclone 2 in its PlayStation-compatible Bluetooth mode, appear as **Wireless Controller**.
2. Open **Manage**. If prompted, install or enable [InputPlumber](https://github.com/ShadowBlip/InputPlumber). Check the system and package shown before authorizing.
3. A controller that Linux handles directly shows **Manage this controller**. Choose what games should see (**Xbox 360** suits most) and authorize it once. Other controllers stay as they are.
4. The pencil beside the name gives a familiar one to a generic device. The label after the arrow is what games see now.
5. **Test buttons** lights up the drawing with what reaches the virtual pad, with the values of the sticks and triggers.

InputPlumber reads the physical device and publishes virtual devices. The Bluetooth pairing stays the same. The drawing uses Xbox positions. The tester reads the gamepad output only, not keys or mouse. If a game gets double presses, check Steam Input and any other active mappers. Switching the emulated model can briefly reconnect the controller. Some games only discover controllers at startup.

## Always manage this controller

This switch writes a rule for one controller model to `/etc/inputplumber/devices.d/55-heronite-<vendor>-<product>.yaml`, starting from the configuration InputPlumber ships for that model (its button layout and which nodes to hide). InputPlumber then takes the controller over whenever it connects, even with Heronite closed. The rule sets the emulated controller only: button changes are applied by Heronite while it runs. Turning the switch off removes the rule and gives the controller back to Linux. Files that Heronite did not write are never replaced, and a controller managed by a rule of your own shows that it is already taken care of.

## Editing a layout

Click a button on the drawing, or its label, and choose what it sends: a button of the emulated controller, a key or a mouse button. With the keyboard's keys shown, pressing one chooses it. Buttons that changed are highlighted, the others show the emulated controller's name for them when it differs.

**Swap X and Y** exchanges the two current assignments. **Keyboard and mouse** adds keyboard and mouse bindings and enables both stick shortcuts. **L → WASD** controls movement with the left stick. **R → Mouse** moves the pointer with the right stick. You can switch these on and off separately. Turning a preset off restores the assignments it replaced, even after saving. A newer manual binding takes priority.

**Undo** returns to the saved layout. **Reset mappings** clears button and stick assignments in the draft while keeping your emulated controller. Select **Save** to apply edits. **Remove profile** removes the selected game's profile.

## Profile lifetime

- **All games** applies immediately, including outside Heronite. Heronite reapplies the preference on startup and when it detects a reconnect. The system service can start at boot independently.
- A new game profile starts with a copy of the saved global layout. The most recently launched game with a saved profile for that controller takes precedence. On exit Heronite restores the next matching layout, the global layout or the original InputPlumber profile. The overlay can pause and resume a game's layout.
- Settings, device aliases and the previous InputPlumber profile are stored locally in `controllers.json` in Heronite's configuration directory. Profiles are keyed by a hash of the device identifier. Pads without a stable hardware ID may need another profile when changing ports or connection modes.
- Battery, Bluetooth disconnect and rumble depend on the hardware and drivers. A unique virtual controller is required for live testing and for matching a physical pad to the overlay. The **Player 1** command requests a new order from InputPlumber. Games can assign their own order.

## Host setup

Setup runs on the host, including from Flatpak. It requires systemd and a desktop polkit agent. The installer requests authorization via `pkexec`. Heronite leaves existing InputPlumber installations in place.

InputPlumber lets members of the `wheel` group change profiles without a password. Debian and Ubuntu do not use that group, so each change would ask for one. Heronite does not switch profiles by itself in that case, and offers **Allow without asking**: a polkit rule (`/etc/polkit-1/rules.d/49-heronite-inputplumber-<uid>.rules`) for your user, at this computer, limited to the calls Heronite makes.

| Host | Installation |
| --- | --- |
| Arch and derivatives, including Omarchy | The distribution's `inputplumber` package via pacman |
| Debian and Ubuntu derivatives | APT with the upstream DEB |
| Fedora and openSUSE | DNF or Zypper with the upstream RPM |
| rpm-ostree systems | Layer the RPM, reboot, then return to **Enable InputPlumber** |
| NixOS | Set `services.inputplumber.enable = true;` in the host configuration and rebuild |
| SteamOS or unsupported hosts | Use the system's supported installation route and refresh the page |

The [upstream 0.86.1 packages](https://github.com/ShadowBlip/InputPlumber/releases/tag/v0.86.1) require x86-64 or ARM64 and glibc 2.39 or newer. Setup uses curl or wget and verifies a pinned SHA-256 before calling the host package manager. On supported systems it enables and starts `inputplumber.service`. If startup fails, check `systemctl status inputplumber.service` and `journalctl -u inputplumber.service -b`.

## Particular controllers

- **Joy-Con 2 (L + R)**: when a half is connected, **Advanced** offers to join both as one Xbox 360 controller (experimental). It matches the Linux joystick inputs `057e:2067` and `057e:2066`, which must already exist: Heronite provides no Bluetooth driver and does not pair them. Reconnect both after changing it.
- **8BitDo Pro 3**: **Manage this controller** uses InputPlumber's generic D-input layout for `2dc8:6009`. Its rear buttons are assignable only if the firmware and driver deliver independent events. A button that duplicates another input in firmware cannot be distinguished in software.
- **Manage all compatible controllers**, also under **Advanced**, hands every supported controller to InputPlumber while Heronite asks for it. Prefer managing each controller. InputPlumber also takes motion sensors and some keyboards for controllers this way: Heronite does not list them and, while it runs, takes away their emulated controller a few seconds later, so games do not see them.

## Verification

Run `cargo test -p heronite-input` with `dbus-run-session` installed to exercise a private D-Bus service. Run `cargo test -p heronite-launch input_setup` for installer plans and rule handling in a temporary directory. The ignored `connected_device` test reads an already managed physical controller without modifying it.
