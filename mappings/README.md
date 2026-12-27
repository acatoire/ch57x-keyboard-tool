# My mappings

The mapping files of my own macropads, edited with the interface:

```bash
cargo run -- tui --dir mappings
```

The tool is not installed on my machine: run it from this repository, for example to read the
TEZUO button, then to program it.

```bash
cargo run -- read
cargo run -- upload mappings/tezuo-USBKEY02.yaml
```

- `ch57x-2-port<port path>.yaml`: one 3-key + knob pad, named by the hub port it is plugged
  into (these pads have no serial number).
- `ch57x-3-<serial>.yaml`: the one-key pad.
- `tezuo-<serial>.yaml`: the TEZUO button (Enter, or one Backspace on a long press).

The Mythic Keys system file (all pads at once) is `samples/mythic-keys.yaml`.

`.system` and `.uploaded/` are the interface's state on this machine and are not tracked.
