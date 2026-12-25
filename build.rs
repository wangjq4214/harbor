use std::{env, fs::File, path::PathBuf};

const WINDOW_ICON_SIZE: u32 = 256;
const ICON_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, WINDOW_ICON_SIZE];

fn read_optional_env(name: &str) -> Option<String> {
    println!("cargo:rerun-if-env-changed={name}");
    let raw = env::var(name).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn emit_build_metadata() -> Result<(), Box<dyn std::error::Error>> {
    let channel = match read_optional_env("HARBOR_BUILD_CHANNEL") {
        Some(value) => {
            let normalized = value.to_ascii_lowercase();
            if !normalized
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                return Err(format!(
                    "HARBOR_BUILD_CHANNEL must contain only ASCII [a-z0-9-], got '{value}'"
                )
                .into());
            }
            normalized
        }
        None => String::new(),
    };

    let commit = match read_optional_env("HARBOR_BUILD_COMMIT") {
        Some(value) => {
            let normalized = value.to_ascii_lowercase();
            if !(7..=40).contains(&normalized.len())
                || !normalized.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(format!(
                    "HARBOR_BUILD_COMMIT must be 7..=40 hexadecimal characters, got '{value}'"
                )
                .into());
            }
            normalized
        }
        None => String::new(),
    };

    let build_number = match read_optional_env("HARBOR_BUILD_NUMBER") {
        Some(value) => {
            let parsed = value.parse::<u64>().map_err(|_| {
                format!("HARBOR_BUILD_NUMBER must be a positive integer, got '{value}'")
            })?;
            if parsed == 0 {
                return Err(format!(
                    "HARBOR_BUILD_NUMBER must be greater than zero, got '{value}'"
                )
                .into());
            }
            parsed.to_string()
        }
        None => String::new(),
    };

    println!("cargo:rustc-env=HARBOR_BUILD_CHANNEL={channel}");
    println!("cargo:rustc-env=HARBOR_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=HARBOR_BUILD_NUMBER={build_number}");
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=assets/harbor.png");
    emit_build_metadata()?;

    let output_dir = PathBuf::from(env::var("OUT_DIR")?);
    let source = image::open("assets/harbor.png")?.into_rgba8();
    let window_icon = image::imageops::resize(
        &source,
        WINDOW_ICON_SIZE,
        WINDOW_ICON_SIZE,
        image::imageops::FilterType::Lanczos3,
    );
    window_icon.save_with_format(
        output_dir.join("harbor-window.png"),
        image::ImageFormat::Png,
    )?;

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }

    // Unoptimized native font/GPU bootstrap and resource transactions retain
    // large by-value futures on the UI thread. The Windows linker default (1 MiB)
    // overflows during debug startup; reserve 8 MiB, committing pages on demand.
    // Keep this binary-scoped so library consumers retain their own stack policy.
    let stack_arg = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        "/STACK:8388608"
    } else {
        "-Wl,--stack,8388608"
    };
    println!("cargo:rustc-link-arg-bin=harbor={stack_arg}");

    let mut icon_dir = ico::IconDir::new(ico::ResourceType::Icon);
    for size in ICON_SIZES {
        let resized =
            image::imageops::resize(&source, size, size, image::imageops::FilterType::Lanczos3);
        let image = ico::IconImage::from_rgba_data(size, size, resized.into_raw());
        let entry = if size < WINDOW_ICON_SIZE {
            ico::IconDirEntry::encode_as_bmp(&image)?
        } else {
            ico::IconDirEntry::encode_as_png(&image)?
        };
        icon_dir.add_entry(entry);
    }

    let icon_path = output_dir.join("harbor.ico");
    icon_dir.write(File::create(&icon_path)?)?;
    winresource::WindowsResource::new()
        .set_icon(icon_path.to_str().ok_or("non-Unicode icon output path")?)
        .compile()?;
    Ok(())
}
