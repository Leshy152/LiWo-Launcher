use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets/auth-certificate.pem");
    let pem=fs::read("assets/auth-certificate.pem").expect("Run python prepare.py");
    assert_eq!(format!("{:x}",Sha256::digest(pem)), "20b997bd2290a23aa5b3bd9663c8d2dbb20aff1ee04c81661ac905c3e2c84d2f","Invalid public certificate");
    println!("cargo:rerun-if-env-changed=LIWO_FRAMEWORKS");
    if env::var("CARGO_CFG_TARGET_OS").as_deref()==Ok("macos") {
        if let Ok(dir) = env::var("LIWO_FRAMEWORKS") {
            println!("cargo:rustc-link-search=native={dir}");
            println!("cargo:rustc-link-search=framework={dir}");
            
        }
    }
    println!("cargo:rerun-if-changed=assets/liwo.rc");
    println!("cargo:rerun-if-changed=assets/launcher.ico");
    println!("cargo:rerun-if-changed=assets/launcher-winter.ico");
    println!("cargo:rerun-if-env-changed=LIWO_UPDATER_BUNDLE_FILE");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let bundle = match env::var_os("LIWO_UPDATER_BUNDLE_FILE") {
        Some(path) => {
            let path = PathBuf::from(path);
            assert!(
                path.is_absolute(),
                "LIWO_UPDATER_BUNDLE_FILE must be absolute"
            );
            println!("cargo:rerun-if-changed={}", path.display());
            let bytes = fs::read(&path).expect("Could not read the bundled LiWo launcher");
            assert!(
                bytes.starts_with(b"MZ"),
                "The bundled LiWo launcher must be a Windows executable"
            );
            let digest = format!("{:x}", Sha256::digest(&bytes));
            format!("Some(Bundle {{ bytes: include_bytes!({path:?}), sha256: {digest:?} }})")
        }
        None => "None".into(),
    };
    fs::write(out.join("embedded_liwo.rs"), bundle).expect("Could not write LiWo bundle metadata");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let result = if msvc {
        let resource = out.join("liwo.res");
        (
            "rc.exe",
            resource.clone(),
            vec![format!("/fo{}", resource.display()), "liwo.rc".into()],
        )
    } else {
        let resource = out.join("liwo.o");
        (
            "x86_64-w64-mingw32-windres.exe",
            resource.clone(),
            vec![
                "liwo.rc".into(),
                "-O".into(),
                "coff".into(),
                "-o".into(),
                resource.display().to_string(),
            ],
        )
    };
    match Command::new(result.0)
        .args(&result.2)
        .current_dir("assets")
        .status()
    {
        Ok(status) if status.success() => {
            println!("cargo:rustc-link-arg-bin=liwo={}", result.1.display());
            println!(
                "cargo:rustc-link-arg-bin=liwo-updater={}",
                result.1.display()
            );
        }
        _ => println!("cargo:warning=resource compiler unavailable, using runtime window icon"),
    }
}
