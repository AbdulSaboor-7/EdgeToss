# Toss

Send files between two Windows laptops by dropping them on the edge of the screen. It runs over [Tailscale](https://tailscale.com), so nothing is uploaded to a cloud.

![A folder dropped on one laptop appears on the other](docs/hero.png)

- **Any file or folder.** No zipping, no device names.
- **You know it arrived.** The tick appears once it is saved on the other laptop.
- **Nothing gets lost.** If the other laptop is off or the Wi-Fi drops, Toss carries on by itself later.
- **Light.** One small program, about 16 MB of memory.

## Install

1. Install Tailscale on both laptops and join them to the same Tailscale network.
2. Download `toss.exe` from [Releases](../../releases/latest) and run it on both. If Windows warns about an unknown app, choose **More info**, then **Run anyway**.

They find each other by themselves. To update, download and run the newer `toss.exe`.

## Use

- **Send:** drag files onto the circle, or select them and press **Ctrl + Alt + S**.
- **Receive:** click the file that pops up, or drag it out. It is kept in `Downloads\From <name>`.
- **Recent files:** click the circle. Right-click it for settings.

## Build

With [Rust](https://rustup.rs) installed, run `.\build.ps1`. Run the tests with `cargo test`.

## License

[MIT](LICENSE)
