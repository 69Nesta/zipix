<p align="center">
  <img src="assets/icon.png" width="128" alt="zipix icon">
</p>

<h1 align="center">zipix</h1>

<p align="center">
  A lightweight, Lightroom-style desktop app to resize, crop, straighten and convert photos in batch.<br>
  Written in Rust with <a href="https://gpui.rs">GPUI</a>, the GPU-accelerated UI framework behind the Zed editor.
</p>

![zipix main window](docs/screenshots/main.png)

## Features

- **Live export preview**: the large preview shows exactly what will be written, with the real
  crop, size and JPEG compression. Below it you get the output size, format, file size and the
  savings (e.g. *2048×1365 · JPEG · 148 KB · 89% smaller*). Toggle **Before / After** to compare.
- **Filmstrip**: drag photos or whole folders onto the window, or use **+ Photos / + Folder**.
  Thumbnails show your edits and a green or red dot once exported.
- **Per-photo edits**:
  - rotate 90° left or right, flip horizontally or vertically
  - **crop tool** with draggable edges and corners, a rule-of-thirds grid and aspect presets
    (Free, Original, 1:1, 4:3, 3:2, 16:9)
  - **straighten** by any angle (±45°); the image zooms just enough to never show empty corners
  - **remove the background**, three ways: **AI** (a model that runs on your computer,
    downloaded once, accelerated by the Neural Engine on Apple silicon and the GPU on Windows;
    **Best** quality is a 170 MB model taking about half a second per photo on an Apple silicon
    Mac, **Fast** a 4.5 MB one about 3 times quicker with softer edges), **Color** (clears a plain backdrop from the edges, with a
    tolerance slider) or **remove.bg** (their online service, with your API key: previews are
    free, each export uses a credit). JPEG photos are then saved as PNG to keep the transparency.
  - **Apply to all** copies one photo's edits to every photo
- **Presets**: by default zipix changes nothing (the **Original** preset: no resize, same
  format, and unedited photos are copied byte for byte, metadata included). One click picks
  **Web**, **Email**, **Instagram 4:5**, **4K** or **Thumbnail**. Change any setting to make it
  **Custom**, then **Save preset** to keep it (stored in your config folder, e.g.
  `~/Library/Application Support/zipix/presets.json`).
- **Export settings** (under **Customize…**):
  - sizing: width & height, long edge, percentage, exact size (crop or stretch), or no resize,
    with an option to never enlarge
  - format: JPEG, PNG, WebP (lossless), GIF, BMP, or keep the original format
  - JPEG quality, and an optional **maximum file size** (zipix lowers quality, then size, until it fits)
  - file name suffix
- **Fast batch export** on all CPU cores: zipix asks where to save, starting in the photo's own
  folder, then offers **Show in Finder**.
- **Finder "Open With"**: right-click images in Finder and choose zipix. It never becomes your default app.

| Crop & straighten | Batch export |
| --- | --- |
| ![Crop and straighten](docs/screenshots/crop.png) | ![Batch export done](docs/screenshots/export.png) |

## Install

### Download

Prebuilt versions for macOS (Apple silicon and Intel), Linux and Windows are on the
[Releases page](https://github.com/69Nesta/zipix/releases). They aren't signed: on macOS, after
unzipping, run `xattr -dr com.apple.quarantine zipix.app` once (or right-click → **Open**).

### From source

Requirements: [Rust](https://rustup.rs) 1.88 or newer. macOS is the main target; Windows and Linux
should build too, since GPUI supports them, but they're less tested.

```sh
git clone git@github.com:69Nesta/zipix.git
cd zipix
make install        # macOS: builds zipix.app and copies it to /Applications
```

To update later: `make update` pulls the latest version from GitHub and reinstalls.

Or just run it from the source folder:

```sh
make run                          # optimized build
make run ARGS="~/Pictures/trip"   # open photos or folders right away
```

## Usage

1. Add photos: drop them on the window, use **+ Photos / + Folder**, or Finder's **Open With → zipix**.
2. Pick a photo in the filmstrip, then rotate, flip, **Crop** and straighten it if needed.
3. Pick a preset on the right, or **Customize…** the settings; the preview and the size readout update live.
4. Click **Export selected** or **Export all**, then pick the folder to export to (it opens in the photo's folder).

Everything is also in the menu bar (File, Image, View…). **View → Export Settings** (⌥⌘S) hides
or shows the panel on the right. **zipix → Settings…** (⌘,) opens the settings window: download
or remove the background removal models, save or remove the remove.bg API key, and find the
folders zipix keeps its files in.

### Command line

`zipix export` does the same exports without opening a window, with the same presets:

```sh
zipix export -p Web ~/Pictures/trip                  # a whole folder, Web preset
zipix export --long-edge 1600 -f webp -o out *.jpg   # custom size and format
zipix export -p Email --max-kb 300 photo.png         # a preset, with one setting changed
zipix export --crop 1080x1350 --rotate 90 photo.jpg  # exact size, rotated first
zipix export --remove-bg ai -o cutouts *.jpg         # transparent PNGs, AI cutout
zipix export --remove-bg ai --bg-quality fast *.jpg  # quicker AI cutout
zipix export --bg-color ffffff product.jpg           # clear a white backdrop
REMOVE_BG_API_KEY=… zipix export --remove-bg api a.jpg  # with remove.bg
zipix presets                                        # list the presets, saved ones included
zipix models                                         # background models: size, downloaded or not
zipix models download fast                           # download one now (fast, best or all)
zipix models remove all                              # delete them to free the space
zipix api-key set <KEY>                              # save the remove.bg key (api-key remove deletes it)
zipix settings                                       # models, key, and where everything is kept
zipix --help                                         # every option
```

Photos are processed on all CPU cores. Without `-o`, files go to a `resized` folder next to each
photo. The exit code is 0 when everything was exported, 1 when some photos failed, 2 for a wrong
option. Running `zipix` without a command (or with photos) still opens the app.

On macOS the command lives inside the app; to type just `zipix`:

```sh
sudo ln -sf /Applications/zipix.app/Contents/MacOS/zipix /usr/local/bin/zipix
```

### As a Rust library

The image engine (edits, resizing, encoding, presets, background removal, mask operations) is
its own crate, [`zipix-core`](https://crates.io/crates/zipix-core), with no UI dependencies. See
[`crates/zipix-core`](crates/zipix-core/README.md).

```toml
[dependencies]
zipix-core = "0.4"
```

### Keyboard shortcuts

| Keys | Action |
| --- | --- |
| ← / → | Previous / next photo |
| ⌘[ / ⌘] | Rotate left / right |
| Enter or Esc | Leave the crop tool |
| ⌫ / Delete | Remove the selected photo from the list (files are never deleted) |
| ⌘O / ⇧⌘O | Add photos / a folder |
| ⌘E / ⇧⌘E | Export the selected photo / all photos |
| ⌘K | Crop tool |
| ⌘B | Background removal bar |
| ⇧⌘B | Show the original |
| ⌘= / ⌘− / ⌘0 / ⌘1 | Zoom in / out / to fit / actual size |
| ⌥⌘S | Show or hide the export settings |
| ⌘, | Settings |

## Development

```sh
make help      # list all tasks
make dev       # debug build and run
make test      # unit tests
make check     # fmt-check + clippy (warnings as errors) + tests
make bundle    # build target/release/zipix.app with its icon
make icon      # redraw the icon (assets/icon.png + assets/zipix.ico)
make screenshots  # retake the README screenshots (macOS, screen unlocked)
```

| Path | What it is |
| --- | --- |
| `crates/zipix-core/src/resize.rs` | Decoding, edits (rotate / flip / straighten / crop), resizing and encoding. No UI. |
| `crates/zipix-core/src/preset.rs` | Built-in presets, and saving the user's own. |
| `src/app.rs` | The window: preview, crop tool, filmstrip, export settings. |
| `src/picker.rs` | The export folder picker (opens in the photo's folder). |
| `src/cli.rs` | The command-line mode (`zipix export`, `presets`, `models`, `api-key`, `settings`). |
| `src/menu.rs` | The menu bar and app-wide actions (quit, hide, settings…). |
| `src/settings_window.rs` | The settings window: models, remove.bg key, files. |
| `crates/zipix-core/src/background.rs` | Background removal: plain color, AI model (ONNX Runtime), remove.bg. |
| `crates/zipix-core/src/mask.rs` | Mask operations: connected regions, hole filling, dilate / erode / close. |
| `src/main.rs` | App startup (or the command line) and Finder "Open With" handling. |
| `examples/icon.rs` | Draws the app icon in code. |
| `examples/demo_photos.rs` | Generates the demo landscapes used in the screenshots. |
| `scripts/screenshots.sh` | Opens zipix in each screenshot state and captures its window. |
| `scripts/bundle-macos.sh` | Packages `zipix.app` and registers it with Finder. |
| `.github/workflows/release.yml` | Builds and publishes a release when a `v*` tag is pushed. |
| `build.rs` | Embeds the icon in the Windows `.exe`. |

### Releasing

Bump `version` in `Cargo.toml`, commit, then push a matching tag:

```sh
git tag v0.3.0 && git push origin v0.3.0
```

The Release workflow checks the tag matches `Cargo.toml`, runs `make check`, builds macOS (arm64 and
x86_64 `.app`), Linux and Windows, and publishes them with checksums and generated notes. A tag with
a dash (`v0.3.0-beta.1`) is published as a pre-release.

### Notes and limitations

- The AI models are [ISNet](https://github.com/xuebinqin/DIS) (Best) and
  [U²-Net small](https://github.com/xuebinqin/U-2-Net) (Fast), both Apache-2.0, as published by
  [rembg](https://github.com/danielgatis/rembg). Each is downloaded on first use, checked against
  its SHA-256, and kept in `~/Library/Application Support/zipix/models` (or your system's local
  data folder).
- The models run with [ONNX Runtime](https://onnxruntime.ai): through Core ML (Neural Engine and
  GPU) on Apple silicon, DirectML (any DirectX 12 GPU) on Windows, the CPU on Linux. On a Mac the
  first use of a model also compiles it for the Neural Engine (about 10 s for Best, kept in
  `models/coreml`). Intel Macs, for which ONNX Runtime has no ready-made build, use
  [tract](https://github.com/sonos/tract) on the CPU instead (about a second a photo with Best). A remove.bg key saved in the app is kept in the zipix config folder.
- WebP is written lossless (the `image` crate has no lossy WebP encoder).
- Animated GIFs are exported as their first frame.
- Edits live in memory: they are not saved when you quit.
- The screenshots use generated demo landscapes, not real photos (`make screenshots` retakes them).

## License

[MIT](LICENSE)
