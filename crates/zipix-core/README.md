# zipix-core

The image engine of [zipix](https://github.com/69Nesta/zipix), without its UI: decode a photo,
rotate, flip, straighten and crop it, resize it, and encode it as JPEG, PNG, WebP, GIF or BMP,
optionally under a maximum file size. It also has the app's export presets, background removal,
and operations on masks (connected regions, hole filling, closing).

```sh
cargo add zipix-core
```

or in `Cargo.toml`:

```toml
[dependencies]
zipix-core = "0.4"
```

```rust
use zipix_core::{Edits, OutputFormat, Settings, SizeMode, process};

let settings = Settings {
    size: SizeMode::LongEdge(2048),
    format: OutputFormat::Jpeg,
    quality: 82,
    max_bytes: Some(500 * 1024), // lowers quality, then size, until it fits
    out_dir: Some("out".into()),
    suffix: "_web".into(),
    ..Settings::default()
};
let mut edits = Edits::default();
edits.rotate_cw();
let done = process("photo.jpg".as_ref(), &settings, &edits)?;
println!("{} ({}×{})", done.output.display(), done.width, done.height);
```

Or start from one of the app's presets (Original, Web, Email, Instagram 4:5, 4K, Thumbnail,
plus any the user saved in the app):

```rust
let settings = zipix_core::preset::find("Instagram 4:5").unwrap().settings();
```

### Background removal

```rust
use zipix_core::background::AiModel;
use zipix_core::{Background, Edits, Settings, process};

let edits = Edits { background: Some(Background::Ai(AiModel::Best)), ..Edits::default() };
process("product.jpg".as_ref(), &Settings::default(), &edits)?; // saved as a transparent PNG
```

| Method | Feature | What it does |
| --- | --- | --- |
| `Background::Color { color, tolerance }` | none | Clears a plain backdrop from the edges inward |
| `Background::Ai(AiModel::Best)` | `ai` | Runs ISNet locally with [ONNX Runtime](https://onnxruntime.ai), linked in statically: Core ML on Apple silicon (about 0.5 s an 8 MP photo), DirectML on Windows, CPU on Linux; [tract](https://github.com/sonos/tract) (pure Rust, CPU, about 1 s) on Intel Macs. 170 MB model, downloaded on first use (`background::download_model` reports progress) |
| `Background::Ai(AiModel::Fast)` | `ai` | U²-Net small: about 3 times faster, softer edges, 4.5 MB model |
| `Background::Api` | `api` | Uploads to [remove.bg](https://www.remove.bg); key from `Settings::background.api_key` or `REMOVE_BG_API_KEY` |

```toml
zipix-core = { version = "0.4", features = ["ai", "api"] }
```

`background::mask` and `background::remove` work in memory. Models are kept in
`background::models_dir()`: `model_ready`, `download_model` and `remove_model` manage them.
`store_api_key` saves a remove.bg key (an empty key deletes it) and `api_key_source` tells
whether one is set.

With `ai`, the build downloads a ready-made ONNX Runtime and links it in. On Windows, ship the
`DirectML.dll` it leaves in `target/<profile>/` next to your `.exe`.

- `process` reads a file and writes the result; with no resize, no conversion and no edits it
  copies the file byte for byte, metadata included.
- `decode` and `render` work in memory, without writing anything.
- One photo at a time: for a batch, run `process` on several threads (e.g. with `rayon`).

## Masks

`mask` works on black-and-white masks (`GrayImage`, nonzero is foreground): connected regions
with their bounding boxes, hole filling, and dilation, erosion and closing with a square. For
example, to find the shapes on a plain backdrop:

```rust
use zipix_core::mask::{self, Connectivity};

let img = image::open("sheet.png")?.to_luma8();
let shapes = image::GrayImage::from_fn(img.width(), img.height(), |x, y| {
    image::Luma([if img.get_pixel(x, y).0[0] < 200 { 255 } else { 0 }]) // darker than the backdrop
});
let solid = mask::fill_holes(&mask::close(&shapes, 3), Connectivity::Four);
let (_labels, regions) = mask::connected_components(&solid, Connectivity::Eight);
for r in regions {
    println!("#{}: {}×{} at ({}, {}), {} px", r.label, r.width, r.height, r.x, r.y, r.area);
}
```

## License

MIT
