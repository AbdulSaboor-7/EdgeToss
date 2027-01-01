# EdgeToss

Send files between two Windows laptops by dropping them on the edge of the screen. It runs over [Tailscale](https://tailscale.com), so nothing is uploaded to a cloud.

![A folder dropped on one laptop appears on the other](docs/hero.png)

- **Any file or folder.** No zipping, no device names.
- **You know it arrived.** The tick appears once it is saved on the other laptop.
- **Nothing gets lost.** If the other laptop is off or the Wi-Fi drops, EdgeToss carries on by itself later.
- **Light.** One small program, about 16 MB of memory.

## Install

1. Install Tailscale on both laptops and join them to the same Tailscale network.
2. Download `edgetoss.exe` from [Releases](../../releases/latest) and run it on both. If Windows warns about an unknown app, choose **More info**, then **Run anyway**.
3. Press **Pair** on one laptop and **Accept** on the other.

It copies itself to `%LOCALAPPDATA%\EdgeToss` and starts with Windows. To stop that, right-click the circle and untick **Start with Windows**. To update, download and run the newer `edgetoss.exe`.

## Use

- **Send:** drag files onto the circle, or select them and press **Ctrl + Alt + S**.
- **Receive:** click the file that pops up, or drag it out. It is kept in `Downloads\From <name>`.
- **Recent files:** click the circle.
- **Settings, or another laptop:** right-click the circle.

## Security

- **Encryption** comes from Tailscale. EdgeToss adds none of its own, and only uses your Tailscale address.
- **Only the laptop you paired with can send you files.** Others in your Tailscale network can see your name and ask to pair, nothing more. Pairing needs a yes on both laptops, and each is recognised by its Tailscale ID, not by its name.
- **Programs, scripts and shortcuts never open with a click.** You get their folder instead, and they are marked so Windows can warn you. This is not a virus scan, so only pair with someone you trust.

## Uninstall

Right-click the circle and choose **Uninstall EdgeToss**. It removes the program, its settings and its startup entry. Received files stay.

## Build

With [Rust](https://rustup.rs) installed, run `.\build.ps1`. Run the tests with `cargo test`.

## License

[MIT](LICENSE)
