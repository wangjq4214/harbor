use std::{env, fs::File, path::PathBuf};

const ICON_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

const SERVER_MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0" xmlns:asmv3="urn:schemas-microsoft-com:asm.v3">
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <asmv3:application>
    <asmv3:windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </asmv3:windowsSettings>
  </asmv3:application>
</assembly>
"#;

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
    println!("cargo:rerun-if-changed=../../assets/harbor.png");
    emit_build_metadata()?;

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
        .set_manifest(SERVER_MANIFEST)
        .compile()?;
    Ok(())
}
