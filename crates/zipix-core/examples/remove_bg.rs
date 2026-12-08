//! Remove a photo's background and save it as a transparent PNG.
//!
//!   cargo run -p zipix-core --features ai,api --example remove_bg -- photo.jpg [color|ai|fast|api]

use zipix_core::background::{self, AiModel, Background, Options};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let input = args
        .next()
        .ok_or("usage: remove_bg <photo> [color|ai|fast|api]")?;
    let method = match args.next().as_deref() {
        None | Some("ai") => Background::Ai(AiModel::Best),
        Some("fast") => Background::Ai(AiModel::Fast),
        Some("api") => Background::Api,
        Some("color") => Background::AUTO_COLOR,
        Some(m) => return Err(format!("unknown method {m}").into()),
    };
    if let Background::Ai(model) = method
        && !background::model_ready(model)
    {
        eprintln!("Downloading the background model…");
        background::download_model(model, &mut |done, total| {
            eprint!("\r{} / {} MB", done >> 20, total >> 20);
        })?;
        eprintln!();
    }
    let (img, _) = zipix_core::decode(input.as_ref())?;
    let started = std::time::Instant::now();
    let cutout = background::remove(&img, method, &Options::default())?;
    let output = std::path::Path::new(&input).with_extension("cutout.png");
    cutout.save(&output)?;
    eprintln!("{} in {:.1?}", output.display(), started.elapsed());
    Ok(())
}
