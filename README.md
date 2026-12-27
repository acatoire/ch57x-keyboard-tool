# ch57x-keyboard-tool Macro Keyboard Configuration Utility

![Last Commit Shields.io](https://img.shields.io/github/last-commit/kriomant/ch57x-keyboard-tool?style=for-the-badge) ![Release Workflow Badge](https://github.com/kriomant/ch57x-keyboard-tool/actions/workflows/release.yml/badge.svg)

## Table of Contents <!-- omit in toc -->

* [What is this?](#what-is-this)
    * [Supported keyboards](#supported-keyboards)
* [Installation](#installation)
    * [Prebuilt release](#prebuilt-release)
    * [Build it yourself](#build-it-yourself)
* [Usage](#usage)
    * [Commands and options](#commands-and-options)
    * [Find the connected keyboard](#find-the-connected-keyboard)
    * [Interactive interface](#interactive-interface)
    * [Validate the config file](#validate-the-config-file)
    * [Upload the config to the keyboard](#upload-the-config-to-the-keyboard)
    * [Change LED configuration](#change-led-configuration)
    * [Windows / PowerShell](#windows--powershell)
* [FAQ](#faq)
    * [How to do … on key press?](#how-to-do--on-key-press)
    * [Can you implement … feature?](#can-you-implement--feature)
* [Notes](#notes)
    * [Number of layers](#number-of-layers)
    * [Custom keyboard layouts](#custom-keyboard-layouts)
    * [3x1 keys + 1 knob keyboard limitations](#3x1-keys--1-knob-keyboard-limitations)
    * [macOS vs Windows keyboard keys](#macos-vs-windows-keyboard-keys)
* [Diagnostics](#diagnostics)
    * [How to find and list connected USB devices](#how-to-find-and-list-connected-usb-devices)
        * [macOS](#macos)
        * [Linux](#linux)
        * [Windows](#windows)
    * [Monitoring generated keyboard and mouse events](#monitoring-generated-keyboard-and-mouse-events)
* [Supported macro keyboards](#supported-macro-keyboards)
    * [Photos of supported keyboards](#photos-of-supported-keyboards)

## What is this?

This keyboard configuration utility is for programming small keyboards, such as the one shown below:

![Picture of keyboard-12-2](doc/keyboard-12-2.png)

Such macro keyboards are popular on AliExpress, and sellers often include software for programming, but:
* It requires Windows
* It is very ugly and inconvenient
* It can only program one key at a time
* It does not expose all keyboard features

There are several modifications of such keyboards with different numbers of buttons and knobs (see the [photos of supported keyboards](#photos-of-supported-keyboards)) and with/without Bluetooth.

Both wired and wireless keyboards are supported.
⚠️ However, the keyboard must be connected to the computer with a USB cable when programming.

### Supported keyboards

This utility has been reported to work with:
* 3×4 with 2 knobs (Bluetooth version)
* 3×3 with 2 knobs
* 3x2 with 1 knob
* 3x1 with 1 knob with [limitations](#3x1-keys--1-knob-keyboard-limitations)
* 4x1 without knobs

Keyboard with following vendor/product IDs are supported: `1189:8890`, `1189:8840`, `1189:8842` (hexadecimal).

For more details, refer to the [Supported Macro Keyboards](#supported-macro-keyboards) section.

The one-key TEZUO button (`1209:55b3`, "USB Key Control") is also supported, although it is
not a ch57x: see [TEZUO button](#tezuo-button).

## Installation

There are two ways to download the keyboard utility: getting a prebuilt release or building it yourself.

### Prebuilt release

Simply download the [latest release from GitHub](https://github.com/kriomant/ch57x-keyboard-tool/releases).

### Or build it yourself

1. Install the *cargo* utility using [rustup](https://rustup.rs/):
    * Brew: `brew install rustup-init && rustup-init`
    * Linux: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
    * Windows: Download and run [rustup-init.exe](https://win.rustup.rs/)
2. Execute `cargo install ch57x-keyboard-tool`.

### If you are on Windows

Install [USBDK](https://github.com/daynix/UsbDk/releases).

## Usage

1. Connect the keyboard to the computer with a USB cable, and check it is seen with `./ch57x-keyboard-tool list`.
2. Study [available actions](doc/actions.md).
2. Create a configuration file based on the provided [example-mapping.yaml](example-mapping.yaml).
3. Validate the configuration file.
4. Upload the configuration to the keyboard.
5. Done! 🎉

### Find the connected keyboard

```sh
./ch57x-keyboard-tool list
```

Shows one line per connected keyboard (model, port path, `--address`, serial number),
then the USB hubs and what is plugged into them. `--advanced` (`-a`) gives every detail
of each keyboard the tool knows: VID:PID, possible `model`, the
`--address` to pass when several identical keyboards are plugged in, the physical port
path (which, unlike the address, survives a replug), serial number, HID interfaces and
the interface used for programming. A second section lists the USB hubs: how each is
powered, what is plugged into each port and, on macOS, the per-port counters (connects,
enumeration failures, over-currents) that tell a power or cable problem from a keyboard
problem. `--json` prints the same as JSON (`{"keyboards": [...], "hubs": [...]}`);
`--all` lists every USB device, handy for a keyboard with an unknown product ID.

```
1189:8890  Bus 001 Address 004  model: ch57x-2
  --address:     1:4
  port path:     1-1.3
  manufacturer:  -
  product:       -
  serial number: none
  interface #0:  HID keyboard (boot)  [0x81 in 64B]
  interface #1:  HID  [0x02 out 64B]
  interface #2:  HID  [0x83 in 4B]
  interface #3:  HID mouse (boot)  [0x82 in 4B]
  ch57x-2: programs through interface #1, endpoint 0x02
```

### Interactive interface

```sh
./ch57x-keyboard-tool tui --dir path/to/mappings
```

A terminal interface over the other commands, for macOS, Linux and Windows:

* **Home** lists every command (list keyboards, show keys, validate, upload, LED mode)
  and runs it in place, with its output on the right. "List keyboards" shows the
  keyboards with the hubs below them; `a` switches to the advanced view, where
  Keyboards and Hubs get a tab each (`←` `→`).
* **Edit keyboard configs** lists the detected keyboards and opens the mapping file of
  the selected one: buttons and knob actions in a grid, one layer at a time. Each
  action is checked as you type; `s` saves (and validates), `u` saves and uploads to
  that keyboard only, `n` creates a new mapping, `o` opens another file (e.g. one
  shared by identical pads), `+` / `-` add or remove a layer. A symbol typed as is
  (`+`, `-`) becomes the keypad key (`numpadplus`, `numpadminus`), also in files opened:
  keypad keys type the same character on every layout, AZERTY included.
* The pad sends key positions, named after a US QWERTY keyboard; your computer's layout
  decides what each one types (the `q` position types `a` on AZERTY). Pick your keyboard
  with `L`: QWERTY or AZERTY, PC or Mac (saved in `--dir/.layout`; on macOS the first
  guess comes from the current input source). Then type the character you want in a
  cell (`a`, `cmd-a`, `1`): it is stored as the key that types it, and the grid shows
  each cell as what it types. The test area reads what arrives with the same layout.
* A pad cannot be read back, so each upload is recorded in `--dir/.uploaded/`, per
  keyboard. Opening a keyboard compares its mapping with that record: same, or which
  cells differ (in yellow, with what the keyboard holds under the selected cell).
* `t` opens a test area: press the pad's keys and turn its knob, and the interface shows
  what arrived and lights up the cell that sent it. Media keys (volume, play) never
  reach a terminal, and letters arrive as the OS layout types them (AZERTY swaps `q`/`a`).
* With unsaved changes, `Esc` asks first: `s` saves, `Esc` again leaves without saving.
* **LED mode** lists the keyboards and the LED modes of the selected one, each with
  what it turns on, its colour and layer where the model has them, and the `led`
  command it sends. `Enter` applies it to that keyboard only.
* **Program a system** opens one file that describes several keyboards (see
  [`example-system.yaml`](example-system.yaml), and [`samples/mythic-keys.yaml`](samples/mythic-keys.yaml) for a full controller): a `name` per keyboard, where it is
  plugged (`port`, or `serial` for pads that report one) and its `mapping`, in the same
  format as a mapping file. The page lists each keyboard, plugged in or not and whether
  it matches its last upload; `u` uploads every plugged keyboard of the file in turn
  (one failure does not stop the others), and plugged keyboards the file does not
  describe are listed apart and never uploaded. `a` gives the selected keyboard the
  port of a plugged, unclaimed pad and saves the file (its leading comments are kept).
  To tell two identical pads apart, unplug one and press `l`. Each keyboard's line shows
  what its mapping sends (`sends  keys d · e · numpad1   knob ↺ c · press enter · ↻ b`).
  `o` programs the keyboards **one by one**, from the selected one down: the page asks for
  a keyboard, uploads to it as soon as it is the only one plugged in, waits until it is
  unplugged, then asks for the next (`s` skips a keyboard, `Esc` stops, `S` retries with
  sudo an upload refused for permissions). This mode reads
  neither `port` nor `serial` and writes nothing to the file, so it works from any
  computer or hub, and for pads that report the same serial number.
  A system file can also set the LEDs, sent to each keyboard right after its mapping:
  `led: off` or `led: press` at the top of the file for every keyboard, and `led:` under a
  keyboard for that one (`led: press red`). The setting is translated for each model:
  on a ch57x-1, off or the pressed key lit in the colour (red, orange, yellow, green, cyan,
  blue, purple; green when none is given), on its three layers; on a ch57x-2, firmware mode 3
  (off) or 1 (a random colour on each press, the colour is not used); nothing on a ch57x-3
  or the tezuo button. Without `led`, the LEDs are left as they are. Two samples:
  [`samples/mythic-keys.yaml`](samples/mythic-keys.yaml) (LEDs off) and
  [`samples/mythic-keys-led-press.yaml`](samples/mythic-keys-led-press.yaml) (lit on
  press, one colour per player).
  While a keyboard is programmed one by one, its line lists each step as it is done:
  keyboard seen, keys sent, USB list refreshed, each `led` command. A ch57x-1 (`514c:8851`)
  restarts after the upload and after each `led` command, and comes back at another USB
  address: the page finds it again by its port before each command, so leave it plugged in
  until its line says it is uploaded (about ten seconds with LEDs). On macOS this model needs
  sudo, like the ch57x-3: the page offers `S`, and the same steps are printed in the terminal
  while sudo runs. The last file opened is
  remembered in `--dir/.system`.
* `r` on the home page restarts the interface, picking up a freshly built binary.

Each keyboard gets its own file in `--dir` (default: the current folder), named after
its model and serial number, or its USB port path when it has none
(`ch57x-2-port1-1.3.yaml`): keep identical pads plugged into the same ports. Files
written by the interface lose their comments.

### Create configuration file

Edit existing `example-mapping.yaml` or (better) save modified copy under different name.

Example config file has extensive documentation inside.

You may also get list of supported key names using:

```sh
./ch57x-keyboard-tool show-keys
```

### Validate the config file

```sh
./ch57x-keyboard-tool validate your-config.yaml
```

### Upload the config to the keyboard

```sh
./ch57x-keyboard-tool upload your-config.yaml
```

### TEZUO button

Use `model: tezuo` with one row, one column, no knob and one layer:

```yaml
model: tezuo
orientation: normal
rows: 1
columns: 1
knobs: 0
layers:
  - buttons:
      - ["cmd-shift-m"]
    knobs: []
```

* Unlike the other keyboards it can be read back: `./ch57x-keyboard-tool read` prints its
  mapping as a config file.
* `upload` first saves the current configuration to a temporary file (its path is printed),
  then writes, and reads the button again to check the result. It needs no `sudo` on macOS.
* Supported: a key with modifiers, a sequence (32 bytes: about 32 plain keys, fewer with
  modifiers or a delay), media keys, mouse click, wheel and move. Not supported: drag, mouse
  actions with a modifier. A modifier alone (`cmd`) depends on the button's firmware.
* Long press, double press and repeat: see
  [Button behaviors](doc/actions.md#button-behaviors-tezuo-button-only).
* Toggle, press/release and chords can only be set on the
  [vendor's page](https://tezuo.com.cn/key/) (Chrome or a Chromium browser). An upload replaces
  them.
* The LED cannot be configured: it is soldered to the switch, so it is lit while the button is
  pressed. The configuration has a field for it, but the vendor's page disables it for this
  board, and the button refused the one mode tried (always on).
* Close the vendor's page before an upload: it polls the button, and the upload may refuse to start.
* Plug in one button at a time. The ten-key board with the same USB ID is not supported.

### Permissions on macOS

The 3 keys + knob keyboard (`1189:8890`) uploads without `sudo`. The 1-key keyboard
`514c:8850` (`ch57x-3`) is programmed through a HID interface that macOS holds: without
`sudo` its upload fails with `claim interface: Access denied (insufficient permissions)`.
On the System page of the `tui`, `S` then retries the refused uploads with `sudo` without
leaving the tool: the screen gives way to the terminal, sudo asks for your password, and the
page comes back with the result.

### Permissions on Linux

Use 'sudo' if you get 'Access denied (insufficient permissions)':

```sh
sudo ./ch57x-keyboard-tool upload your-config.yaml
```

Alternatively, you may configure *udev* to give all users permission to program keyboard:

Create file */etc/udev/rules.d/50-usb-macrokeyboard.rules* with content:
```
SUBSYSTEM=="usb", ATTR{idVendor}=="1189", ATTR{idProduct}=="8890", TAG+="uaccess"
```

Reload udev configuration
```sh
sudo udevadm control --reload
sudo udevadm trigger
```

### Change LED configuration

If your keyboard supports it, you can change the LED configuration.

**Note:** LED command arguments are model-specific. Different keyboard models have different LED capabilities.

#### 0x8840 and 0x8842

Syntax: `./ch57x-keyboard-tool led <layer> <mode>...`

Modes:
- *off* - LEDs off
- *backlight <color>* - backlight always on with color
- *shock <color>* - no backlight, shock effect with color when key pressed
- *shock2 <color>* - no backlight, shock2 effect with color when key pressed
- *press <color>* - no backlight, light up key with color when pressed

Supported key colors: *red*, *orange*, *yellow*, *green*, *cyan*, *blue*, *purple*.
Backlight additionally supports *white*.

#### 0x8890

The LED effects are fixed in the firmware: the command only sends the mode number (one byte).
Seen on our pads: `1` lights a random colour on each key press then fades, `2` is an always-on
rainbow chaser, `3` to `5` turn the LED off. The LED page of the `tui` can send any value from
0 to 255 ("Search modes": each Enter sends the number, then moves to the next), to look for
effects behind untried numbers.

```sh
./ch57x-keyboard-tool led 1
```

## FAQ

### How to do ... on key press?

A common question/request is about automation, such as "How to run a script?", "emulate several keys", or "how to trigger an action with a key press?"

This tool does just one job: **writes your key bindings into the keyboard** and then exits.
It does not listen for key presses.
Automation based on key presses is not within the scope of this utility tool.

If you seek any automation, use third-party automation tools like [BetterTouchTool](https://folivora.ai/).

1. Choose a chord you do not usually use (like `alt-ctrl-shift-1`).
2. Assign the chord to a key.
3. Use a third-party automation tool to listen for this chord and have it perform the desired action.
4. Done! 🎉

### Can you implement ... feature?

I don't have detailed datasheet for these keyboards. So I can say whether something can implemented until you show me any software that can do it. Then it is teoretically possible to replicate behavior.

However, doing it requires either exact keyboard model in my hands or you to performa reverse engeneering.

## Notes

### Number of layers

All keyboards I have seen have three layers (three key configurations which may be switched).
However, if your keyboard does not support layer switching, just keep a single layer in the configuration file.

### Custom keyboard layouts

Note that you specify key to emulate press for, not character which is produced by pressing it.
So if you use a custom keyboard layout, like [Dvorak](https://en.wikipedia.org/wiki/Dvorak_keyboard_layout), you have to see how required key is labelled in QWERTY layout.

### 3x1 keys + 1 knob keyboard limitations

This modification does support key modifiers (like `ctrl-`, `alt-`, and `cmd-`) for the first key in sequence only.

So, you can use: `ctrl-alt-del,1,2`, but not `ctrl-alt-del,alt-1,2`.

### macOS vs Windows keyboard keys

A friendly reminder that some keys have different names on macOS and Windows.
These keys have aliases for both platforms, you may use them interchangeably.

| Key Name          | macOS Key | Windows Key |
| ----------------- | --------- | ----------- |
| Command / Windows | `cmd`     | `win`       |
| Option / Alt      | `opt`     | `alt`       |

### Commands and options

```sh
ch57x-keyboard-tool [OPTIONS] <COMMAND>
```

Commands and their descriptions:

| Command                | Description                                               |
| ---------------------- | --------------------------------------------------------- |
| `list`                 | List connected keyboards (`--json`, `--all`)              |
| `tui`                  | Interactive interface: run commands, edit and upload maps |
| `show-keys`            | Display a list of all supported keys and modifiers        |
| `read`                 | Print the mapping held by the TEZUO button                |
| `validate`             | Validate key mappings config from stdin                   |
| `upload`               | Upload key mappings from stdin to the device              |
| `led`                  | Configure LED backlight (model-specific arguments)        |
| `help`, `-h`, `--help` | Print this message or the help of the given subcommand(s) |

Advanced options, you don't have to use this normally:

| Option                      | Description                 | Notes            |
| --------------------------- | --------------------------- | ---------------- |
| `--vendor-id <VENDOR_ID>`   | Vendor ID of the keyboard   | Default: `4489`  |
| `--product-id <PRODUCT_ID>` | Product ID of the keyboard  | Default: `34960` |
| `--address <ADDRESS>`       | Address of the keyboard     |                  |

**⚠️ The ability to override the vendor/product ID does not mean that you can use this utility to program arbitrary keyboards!**

## Diagnostics

When reporting an issue, please include diagnostics such as the list of attached USB devices and the output of the `keyboard` and `mouse` monitoring tools.

### How to find and list connected USB devices

On any system: `./ch57x-keyboard-tool list --all --json`.

#### macOS

```sh
system_profiler SPUSBDataType
```

On macOS 26 and later `SPUSBDataType` prints nothing: use `system_profiler SPUSBHostDataType`.

or

```sh
ioreg -w0 -l -p IOUSB
```

#### Linux

```sh
lsusb -v
```

#### Windows

```powershell
Get-PnpDevice | Where-Object { $_.Class -eq 'USB' } | Format-Table Name, DeviceID, Manufacturer, Status, Description -AutoSize
```

### Monitoring generated keyboard and mouse events

The simplest and cross-platform way to monitor keyboard and mouse events is using the `keyboard` and `mouse` Python modules.

Monitoring keyboard:

```sh
pip3 install keyboard
sudo python3 -m keyboard
```

Monitoring mouse:
* The latest published 'mouse' module doesn't support macOS, so use the latest version from GitHub

```sh
git clone https://github.com/boppreh/mouse
cd mouse
python3 -m mouse
```

## Supported macro keyboards

* Product ID: 0x8890, 0x8840
    * Vendor ID: 0x1189  (Trisat Industrial Co., Ltd.)
    * [amazon.co.jp/dp/B0CF5L8HP3](https://www.amazon.co.jp/dp/B0CF5L8HP3)

### Photos of supported keyboards

| Kind              | Photo
|-------------------|----------------------------------------
| 3x2 with 1 knob   | ![keyboard-6-1](doc/keyboard-6-1.png)
| 3x2 with 1 knob   | ![keyboard-6-1](doc/keyboard-6-1a.png)
| 3x1 with 1 knob   | ![keyboard-3-1](doc/keyboard-3-1.jpg)
| 3×3 with 2 knobs  | ![keyboard-12-2](doc/keyboard-12-2.png)
| 4x3 with 3 knobs  | ![keyboard-4-3](doc/keyboard-4-3.png)
| 4×1 without knobs | ![keyboard-4-1](doc/keyboard-4-1.png)
| 5×3 with 3 knobs  | ![keyboard-15-3](doc/keyboard-15-3.png)
