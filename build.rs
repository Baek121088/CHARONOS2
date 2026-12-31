//! Puts `assets/icon.ico` into the program file, so that Explorer and the taskbar show it.

use std::{env, fs, path::Path};

const ICON: u16 = 3;
const GROUP_ICON: u16 = 14;

/// One entry of a compiled resource file (.res), which the linker takes as it is.
fn resource(kind: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend((data.len() as u32).to_le_bytes());
    entry.extend(32_u32.to_le_bytes());
    for number in [0xffff, kind, 0xffff, id] {
        entry.extend(number.to_le_bytes());
    }
    // Data version, memory flags, language (none), version and characteristics.
    entry.extend(0_u32.to_le_bytes());
    entry.extend(0x1030_u16.to_le_bytes());
    entry.extend([0; 10]);
    entry.extend(data);
    entry.resize(entry.len().next_multiple_of(4), 0);
    entry
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|name| name == "msvc");
    if !msvc {
        return;
    }
    let icon = fs::read("assets/icon.ico").expect("assets/icon.ico");
    let number = |at: usize| u32::from_le_bytes(icon[at..at + 4].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes([icon[4], icon[5]]);

    let mut file = resource(0, 0, &[]);
    file[20..].fill(0);
    let mut group = icon[..6].to_vec();
    for id in 1..=count {
        let entry = 6 + 16 * (usize::from(id) - 1);
        let (size, start) = (number(entry + 8), number(entry + 12));
        file.extend(resource(ICON, id, &icon[start..start + size]));
        // Same as in the file, but with the number of the picture in place of its position.
        group.extend(&icon[entry..entry + 12]);
        group.extend(id.to_le_bytes());
    }
    file.extend(resource(GROUP_ICON, 1, &group));

    let output = Path::new(&env::var("OUT_DIR").unwrap()).join("icon.res");
    fs::write(&output, file).expect("icon.res");
    println!("cargo:rustc-link-arg-bins={}", output.display());
}
