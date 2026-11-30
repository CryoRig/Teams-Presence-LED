# Development Environment Setup

This guide covers the one-time setup required to build and debug both the firmware and bridge components.

## Prerequisites

| Tool | Version | Purpose |
|------|---------|---------|
| [PlatformIO](https://platformio.org/) | Core 6.2.0 | Firmware build, flash, and debug |
| [Rust](https://www.rust-lang.org/) | 1.99.1 (pinned stable toolchain) | Bridge application and diagnostics |

## Board

This project uses the **Seeed XIAO ESP32-S3**. Its built-in USB-C connector exposes a custom USB HID interface (VID `0x1209`, PID `0x0005`, Usage Page `0xFF00`) for communication with the bridge — no external FTDI or CH340 chip is needed. In normal operation the device is HID-only; a serial port (Espressif VID `0x303A`) only appears while it is in ROM bootloader mode.

- Product page: [Seeed XIAO ESP32-S3](https://wiki.seeedstudio.com/xiao_esp32s3_getting_started/)
- Upload protocol: `esptool` (via the built-in USB)
- Framework: Arduino (via PlatformIO `espressif32@8.0.0`)
- FastLED: `3.10.8` (exact pin, validated for the ESP32-S3 build)

## Windows USB Driver (One-Time)

Before PlatformIO can flash or debug the ESP32-S3, the Espressif USB JTAG driver must be installed. Without it, PlatformIO reports `LIBUSB_ERROR_NOT_FOUND`.

Install via **one** of these methods:

1. **Espressif Installation Manager** (recommended):
   - Download from [Espressif's GitHub releases](https://github.com/espressif/idf-installer/releases)
   - Run the installer and select the JTAG driver option

2. **Command line**:
   ```powershell
   idf-env.exe --driver install --espressif
   ```

After installation, reconnect the XIAO board and verify it appears in Device Manager under **Ports (COM & LPT)**.

## Firmware

### Build and Flash

Because the running firmware exposes no serial port, the device must first be put into ROM bootloader mode. Either hold **BOOT** while plugging in the cable, or — if firmware is already running — send the HID `BOOTLOADER` command:

```bash
cd bridge/teams-presence-bridge-rs
cargo run --example hid_cmd -- bootloader
```

The device re-enumerates as a serial port (`pio device list` shows `VID:PID=303A:xxxx`). Then flash:

```bash
cd firmware
pio run --target upload --upload-port COMx
```

> **Note:** If PlatformIO's automatic reset disrupts a device already in ROM bootloader mode, flash the app without resetting before the connection:
> `esptool --chip esp32s3 --port COMx --before no_reset --after no_reset write_flash 0x10000 .pio/build/seeed_xiao_esp32s3/firmware.bin`
>
> **Note:** On the XIAO ESP32-S3 via native USB, the board may not reset automatically after flashing even if the output says "Hard resetting via RTS pin...". If the new firmware does not start, unplug and re-plug the USB cable.

### Debug Output

The firmware does not use a CDC serial console (`ARDUINO_USB_CDC_ON_BOOT=0` — required so that the custom VID/PID take effect, see `platformio.ini`). Use the JTAG debugger below, or the bridge's console output (`cargo run`) for host-side diagnostics.

### Debugging

The PlatformIO debugger uses `esp-builtin` (on-chip JTAG via OpenOCD). To start a debug session:

1. Open the `firmware/` folder in VS Code
2. Set a breakpoint in `setup()` or `loop()`
3. Press F5 or use the PlatformIO Debug sidebar

## Diagnostic Tool

The bridge includes a standalone diagnostic tool to verify device enumeration via HID:

```bash
cd bridge/teams-presence-bridge-rs
cargo run --bin hid_diag
```

This scans for connected HID devices and verifies that a device matching Usage Page `0xFF00` is detected.

## Bridge Application

### Run in Development Mode

```bash
cd bridge/teams-presence-bridge-rs
cargo run
```

### Build Release Binary

```bash
cd bridge/teams-presence-bridge-rs
cargo build --release
```

The binary will be generated at `bridge/teams-presence-bridge-rs/target/release/TeamsPresenceBridge.exe`.

The bridge automatically detects and connects to the ESP32-S3 via USB HID (VID: `0x1209`, PID: `0x0005`). It reads settings and presence-to-command mappings from `config.json` (such as colors, animations, brightness, poll interval, and transition durations) and displays a Windows system tray icon with an `egui` settings window.

### Settings Location and Portable Mode

By default the bridge keeps its settings in `%LOCALAPPDATA%\TeamsPresenceBridge\config.json` and its single-instance lock in `%LOCALAPPDATA%\TeamsPresenceBridge\.bridge.lock`, so the executable can live in a read-only folder. Only one bridge runs per user, regardless of where the executable is.

- **Migration:** if no AppData config exists yet but a `config.json` sits next to the executable (older versions), it is copied to AppData, verified byte-for-byte, parsed, and only then deleted. An existing AppData config is never overwritten. If the copy or parse fails, the old file is left in place, used for that run, and migration is retried on the next launch. A file that cannot be parsed is handled like any invalid config: it is renamed to `config.json.bak` and defaults are written. If the old file cannot be deleted after a successful copy, AppData stays authoritative and the deletion is retried on later launches, only while both files are still identical.
- **Portable mode:** create `config.portable.json` next to the executable (an empty file is filled with defaults). The bridge then uses that file and also locks `.bridge.lock` in the executable folder, which must be writable. Portable and AppData configs are never merged or synced; delete `config.portable.json` to switch back to the AppData config, which is kept.
- **Fallback:** if `%LOCALAPPDATA%` is unavailable, the bridge logs this and uses `config.json` and `.bridge.lock` next to the executable. In this case it cannot detect another instance that only holds the AppData lock.

### Updating the Bridge

When a newer release exists, **Check for Updates** in the tray menu shows **Update & Restart**. The bridge downloads `TeamsPresenceBridge.exe` from the release, checks it against the release's `SHA256SUMS.txt`, and replaces itself in place: the running file is renamed to `TeamsPresenceBridge.exe.old`, the new build takes its name, and the bridge restarts. The path does not change, so autostart and portable mode keep working, and the next start deletes the `.old` file. The executable folder must be writable; otherwise the update fails with a message and **Open GitHub Release Page** remains available for a manual download. Unsaved settings changes are lost on restart.

If more than one account is signed in to Teams (for example a work tenant plus a personal account), Teams logs a presence line for each of them and a background refresh of the other account can override your real status. Open the settings window and set **Teams Account** to the account the lamp should follow (`presenceCloudContext` in `config.json`, e.g. `https://teams.microsoft.com`). The default `Any` keeps the previous behaviour where the most recent line from any account wins.

## Verification Checklist

Before full system use, confirm:

- [ ] The XIAO ESP32-S3 appears as a COM port in Device Manager (for flashing) and enumerates as a USB HID device
- [ ] `pio run --target upload` flashes successfully (re-plug USB if manual reset is needed)
- [ ] The LEDs run their rainbow boot animation upon startup
- [ ] `cargo run --bin hid_diag` discovers the HID device with Usage Page `0xFF00`
- [ ] `cargo run` launches the bridge, shows the tray icon, and synchronizes your Microsoft Teams presence state to the LEDs
