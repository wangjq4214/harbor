use std::{env, fs::File, path::PathBuf};

const ICON_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=../../assets/harbor.png");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }

    let stack_arg = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        "/STACK:8388608"
    } else {
        "-Wl,--stack,8388608"
    };
    println!("cargo:rustc-link-arg-bin=harbor-server={stack_arg}");

    let output_dir = PathBuf::from(env::var("OUT_DIR")?);
    let source = image::open("../../assets/harbor.png")?.into_rgba8();
    let mut icon_dir = ico::IconDir::new(ico::ResourceType::Icon);
    for size in ICON_SIZES {
        let resized =
            image::imageops::resize(&source, size, size, image::imageops::FilterType::Lanczos3);
        let image = ico::IconImage::from_rgba_data(size, size, resized.into_raw());
        let entry = if size < 256 {
            ico::IconDirEntry::encode_as_bmp(&image)?
        } else {
            ico::IconDirEntry::encode_as_png(&image)?
        };
        icon_dir.add_entry(entry);
    }

    let icon_path = output_dir.join("harbor-server.ico");
    icon_dir.write(File::create(&icon_path)?)?;
    winresource::WindowsResource::new()
        .set_icon(icon_path.to_str().ok_or("non-Unicode icon output path")?)
        .compile()?;
    Ok(())
}
