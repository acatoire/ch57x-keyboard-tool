# Changelog

## Unreleased

- Support the one-key TEZUO button (`1209:55b3`, `model: tezuo`), with a `read` command that
  prints the mapping it holds, and actions of its own: `taphold(a; b)`, `double(a; b)`,
  `repeat(a)` and `once(a)`
- Add `tui` command: terminal interface to run every command, and to edit, save and
  upload the mapping of each detected keyboard
- `list` also shows the USB hubs: power, devices per port and, on macOS, per-port
  connect / enumeration-failure / over-current counters
- `list` is short by default (one line per keyboard and hub port); `--advanced` gives
  every detail
- `tui`: LED page with the modes of each model explained; the editor compares the open
  mapping with the last upload to that keyboard, and turns `+` / `-` into the keypad keys `numpadplus` / `numpadminus`
- `tui`: keyboard layout selector (QWERTY / AZERTY, PC / Mac): typed characters are
  stored as the keys that type them, and cells show what they type
- `tui`: system page: one file for several keyboards (name, port or serial, mapping),
  every plugged one uploaded at once, unclaimed pads assigned from the page
- `tui`: system page: `o` programs the keyboards one by one (plug one in, it is uploaded,
  unplug it, next), whatever their port or serial number; each keyboard's line shows what
  its mapping sends
- `tui`: system page: `led: off` / `led: press [colour]` in a system file, for all keyboards
  or one, sent after each mapping and translated for each model
- `tui`: system page: a keyboard that restarts after an upload or an LED command (ch57x-1
  `514c:8851`) is found again by its port; the one-by-one mode lists each step as it is done

- Add `list` command: connected keyboards with their model, `--address`, port path,
  serial number and HID interfaces (`--json`, `--all`)

- Add screen brightness and web page media keys (`screenbrightnessup`,
  `screenbrightnessdown`, `webpagehome`, `webpageback`, `webpageforward`)

## 1.7.0

## 1.6.2

- Fix 'led' command for 844x

## 1.6.1

- Try to fix lost of settings after disconnection for 8850
- Fix handling fourth knob on 8850

## 1.6.0

- Described udev configuration to avoid using sudo
- Added aarch64 build target for devices like Raspberry Pi (#151)
- Added aliases to keys changing screen brightness on Mac
- Mouse move action
- Mouse drag action
- Alternative syntax for click action
- New 'wheel' action
- Added support for fourth knob on 8850 model
- LED control for 884x

## 1.5.4

- Reverted key index check fix for k884x due to issues

## 1.5.3

- `--version` option to display version information (#130)
- Key index check for k884x keyboards (#97)

## 1.5.2

- Support for product ID 0x8850 (#122)
- Send command to persist binding for 884x keyboards (#121)

## 1.5.1

- Support for 4x1 device without knobs (#118)
- Send command to persist binding for 884x keyboards (#121)

## 1.5.0

- Removed mentions of key scan codes
- Simplified usage and enhanced documentation

## 1.4.4

- Fixed 8890 keyboard support

## 1.4.2

- Support for modifier-only keys on k884x
- Accept path to config file instead of reading from stdin
- Increased macro length limit to 18 for 884x keyboards (#80)

## 1.4.1

- Support for product ID 0x8840 (#78)
- Fixed 8890 endpoint autodetection

## 1.4.0

- Support for product IDs 8840 and 8842 (#62)
- Added MIT license

## 1.2.4

- Ability to specify endpoint address

## 1.2.3

- PowerShell usage instructions
- USB info dumping on errors for better diagnostics

## 1.2.2

- Note about 'sudo' usage in README (#37)
- Note about using tool for automation
- Validation checks for restrictions of 3x1+1 keyboard

## 1.2.1

- Mac universal binary build fix

## 1.2.0

- 'stop' media key (#14)
- Favorites and Calculator keys (#22)
- Universal binary support for Mac

## 1.1.0

- USBDK support for Windows
- Command to validate config file
- Command to show supported keys
- Support for arbitrary key scan codes
- Documentation for 3x1 keyboard (#6)
- Added 3x2 + 1 keyboard to tested keyboards list (#9)

## 1.0.0

- Initial release of keyboard mapper
- Configuration loading from stdin
- Support for macros and key combinations
- Mouse event support (clicks with modifiers and multiple buttons)
- Knob support
- Media event support
- LED mode switching command
- Device selection when multiple devices are connected
- Support for F13-F24 keys
- Alternative Mac-specific modifier names