use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

fn main() {
    let file = "USBip-0.9.8.1-x64.exe";
    let cache = Path::new("target").join(file);
    println!("cargo:rerun-if-changed={}", cache.display());
    let bytes = match fs::read(&cache) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let url = format!(
                "https://github.com/vadimgrn/usbip-win2/releases/download/v.0.9.8.1/{file}"
            );
            let download = Command::new("curl.exe")
                .args(["-q", "-fsSL", "--proto", "=https", "--retry", "2", &url])
                .output()
                .expect("curl.exe required to fetch usbip-win2");
            assert!(
                download.status.success(),
                "USB/IP download failed: {}",
                String::from_utf8_lossy(&download.stderr)
            );
            download.stdout
        }
        Err(e) => panic!("Cannot read USB/IP installer: {e}"),
    };
    assert_eq!(
        Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        "38cad6d4432b52d5bb9409d9ad03b72fdffc4ada4cd3a48fbeca1a2752a8518a",
        "Unexpected USB/IP installer digest"
    );
    if !cache.exists() {
        fs::create_dir_all("target").unwrap();
        fs::write(&cache, &bytes).unwrap();
    }
    let out = std::env::var_os("OUT_DIR").unwrap();
    fs::write(Path::new(&out).join("usbip.bin"), bytes).unwrap();
    tauri_build::build();
}
