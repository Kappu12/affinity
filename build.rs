use std::{env, fs, path::PathBuf};

// Rasterize the same infinity stroke as the notification-area icon at shell sizes.
fn icon() -> Vec<u8> {
    let sizes = [16u32, 20, 24, 32, 48, 64, 128, 256];
    let mut header = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut data = Vec::new();
    let curve: Vec<_> = (0..512)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 512.;
            (16. + 13. * a.sin(), 16. + 6.5 * (2. * a).sin())
        })
        .collect();
    for n in sizes {
        let stride = n.div_ceil(32) * 4;
        let length = 40 + n * n * 4 + stride * n;
        let offset = 6 + 16 * sizes.len() as u32 + data.len() as u32;
        header.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        header.extend(length.to_le_bytes());
        header.extend(offset.to_le_bytes());
        for x in [40, n, 2 * n, 0x00200001, 0, 4 * n * n, 0, 0, 0, 0] {
            data.extend(x.to_le_bytes())
        }
        let scale = n as f32 / 32.;
        for y in (0..n).rev() {
            for x in 0..n {
                let a = (x as f32 + 0.5) / scale;
                let b = (y as f32 + 0.5) / scale;
                let dist = curve
                    .iter()
                    .map(|(x, y)| (x - a) * (x - a) + (y - b) * (y - b))
                    .fold(f32::INFINITY, f32::min)
                    .sqrt();
                let alpha = ((2.15 - dist) * scale + 0.5).clamp(0., 1.);
                data.extend([0xdd, 0x85, 0x42, (255. * alpha) as u8]);
            }
        }
        data.resize(data.len() + (stride * n) as usize, 0);
    }
    header.extend(data);
    header
}
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let ico = out.join("affinity.ico");
    fs::write(&ico, icon()).unwrap();
    let resource = out.join("affinity.rc");
    let v = env!("CARGO_PKG_VERSION");
    let digits = v.replace('.', ",");
    let path = ico.to_string_lossy().replace('\\', "/");
    fs::write(
        &resource,
        format!(
            r#"
101 ICON "{path}"
1 VERSIONINFO
FILEVERSION {digits},0
PRODUCTVERSION {digits},0
FILEOS 0x40004
FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904b0"
  BEGIN
   VALUE "ProductName", "Affinity"
   VALUE "FileDescription", "Affinity process manager"
   VALUE "FileVersion", "{v}"
   VALUE "ProductVersion", "{v}"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"#
        ),
    )
    .unwrap();
    embed_resource::compile(&resource, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
