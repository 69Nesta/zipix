# zipix-core

The image engine of [zipix](https://github.com/69Nesta/zipix), without its UI: decode a photo,
rotate, flip, straighten and crop it, resize it, and encode it as JPEG, PNG, WebP, GIF or BMP,
optionally under a maximum file size. It also has the app's export presets.

```toml
[dependencies]
zipix-core = "0.1"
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

- `process` reads a file and writes the result; with no resize, no conversion and no edits it
  copies the file byte for byte, metadata included.
- `decode` and `render` work in memory, without writing anything.
- One photo at a time: for a batch, run `process` on several threads (e.g. with `rayon`).

## License

MIT
