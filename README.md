# ZKey

ESP32-C3-based BLE HID keyboard/mouse for sharing a PC keyboard/mouse with another device.

## Structure
- `firmware/hid_keyboard/` - ESP-IDF v6.1 firmware (BLE HID advertising name: ZKey)
- `pc-app/` - Rust PC app (8 crates)
- `docs/` - design docs, protocol notes and license
- `src/` - tray and control icons

## Build
- Firmware: install ESP-IDF v6.1, then run `idf-env-hid.bat` in `firmware/`
- PC app: `cd pc-app` then `cargo build --release`

## Protocol
Frame format: `0xAA | CMD | LEN | PAYLOAD | CHK`. See `docs/phase3.md` appendix 1.

## License
Apache-2.0, see `LICENSE`.
