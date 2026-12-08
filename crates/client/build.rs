// Windows (MSVC): embeds the manifest (common controls v6, run as invoker)
// and the app icon (assets/lan-remote.ico as icon resource 1). Other
// targets need nothing: the Mac icon goes into the .app by make-app.sh.
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=lanr-client.manifest");
    println!("cargo:rerun-if-changed=../../assets/lan-remote.ico");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if windows && msvc {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{dir}\\lanr-client.manifest");
        let ico = Path::new(&dir).join("../../assets/lan-remote.ico");
        let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("lan-remote.res");
        let ico = std::fs::read(&ico).expect("assets/lan-remote.ico");
        std::fs::write(&out, icon_res(&ico)).expect("write lan-remote.res");
        // link.exe takes compiled resource (.res) files as inputs.
        println!("cargo:rustc-link-arg-bins={}", out.display());
    }
}

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

/// A compiled resource file holding an .ico file as icon group 1, so no
/// resource compiler (rc.exe) is needed.
fn icon_res(ico: &[u8]) -> Vec<u8> {
    let u16_at = |i: usize| u16::from_le_bytes([ico[i], ico[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([ico[i], ico[i + 1], ico[i + 2], ico[i + 3]]);
    assert!(ico.len() > 6 && u16_at(2) == 1, "not an .ico file");
    let count = u16_at(4) as usize;
    let mut res = Vec::new();
    entry(&mut res, 0, 0, 0, &[]); // every .res file starts with an empty entry
    let mut group = vec![0, 0, 1, 0];
    group.extend_from_slice(&(count as u16).to_le_bytes());
    for i in 0..count {
        let e = 6 + 16 * i;
        let (size, offset) = (u32_at(e + 8) as usize, u32_at(e + 12) as usize);
        let id = i as u16 + 1;
        entry(&mut res, RT_ICON, id, 0x1010, &ico[offset..offset + size]);
        group.extend_from_slice(&ico[e..e + 4]); // width, height, colours
        group.extend_from_slice(&u16_at(e + 4).max(1).to_le_bytes()); // planes
        group.extend_from_slice(&ico[e + 6..e + 12]); // bits, bytes
        group.extend_from_slice(&id.to_le_bytes());
    }
    entry(&mut res, RT_GROUP_ICON, 1, 0x1030, &group);
    res
}

/// One resource: a 32-byte header with numeric type and name, then the
/// data, padded to 4 bytes.
fn entry(res: &mut Vec<u8>, ty: u16, name: u16, flags: u16, data: &[u8]) {
    let lang: u16 = if ty == 0 { 0 } else { 0x0409 };
    res.extend_from_slice(&(data.len() as u32).to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes());
    for v in [0xFFFF, ty, 0xFFFF, name] {
        res.extend_from_slice(&v.to_le_bytes());
    }
    res.extend_from_slice(&0u32.to_le_bytes()); // data version
    res.extend_from_slice(&flags.to_le_bytes());
    res.extend_from_slice(&lang.to_le_bytes());
    res.extend_from_slice(&0u32.to_le_bytes()); // version
    res.extend_from_slice(&0u32.to_le_bytes()); // characteristics
    res.extend_from_slice(data);
    while !res.len().is_multiple_of(4) {
        res.push(0);
    }
}
