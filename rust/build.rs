//! Puts the icon, the manifest and the version into the program. The GNU toolchain comes without a resource compiler,
//! so this writes the object file that one would make: a single `.rsrc` section, which the linker takes as it is.

use std::path::PathBuf;

const ICON: &str = "GlassDock.ico";
const MANIFEST: &str = "glassdock.manifest";

// Kinds of resources.
const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const RT_VERSION: u32 = 16;
const RT_MANIFEST: u32 = 24;
const US_ENGLISH: u32 = 1033;

struct Resource {
    kind: u32,
    id: u32,
    bytes: Vec<u8>,
}

fn main() {
    println!("cargo:rerun-if-changed={ICON}");
    println!("cargo:rerun-if-changed={MANIFEST}");
    println!("cargo:rerun-if-changed=build.rs");
    let icon = std::fs::read(ICON).expect("the icon");
    let manifest = std::fs::read(MANIFEST).expect("the manifest");
    let version = std::env::var("CARGO_PKG_VERSION").expect("cargo says the version");

    let mut all = icon_resources(&icon);
    all.push(Resource {
        kind: RT_VERSION,
        id: 1,
        bytes: version_info(&version),
    });
    all.push(Resource {
        kind: RT_MANIFEST,
        id: 1,
        bytes: manifest,
    });
    let folder = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo says the folder"));
    let file = folder.join("resources.o");
    std::fs::write(&file, object(&all)).expect("writing the object file");
    println!("cargo:rustc-link-arg-bins={}", file.display());
}

fn half(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// Each size of the icon, and the list of them.
fn icon_resources(icon: &[u8]) -> Vec<Resource> {
    const HEADER: usize = 6;
    const ENTRY: usize = 16;
    let mut group = icon[..HEADER].to_vec();
    let mut all = Vec::new();
    for i in 0..half(icon, 4) {
        let entry = &icon[HEADER + i as usize * ENTRY..][..ENTRY];
        let (size, at) = (word(entry, 8) as usize, word(entry, 12) as usize);
        let id = i + 1;
        // In a program the number of the picture stands where its place in the file was.
        group.extend(&entry[..12]);
        group.extend(id.to_le_bytes());
        all.push(Resource {
            kind: RT_ICON,
            id: id.into(),
            bytes: icon[at..at + size].to_vec(),
        });
    }
    all.push(Resource {
        kind: RT_GROUP_ICON,
        id: 1,
        bytes: group,
    });
    all
}

// ---- the version ----------------------------------------------------------------------------------------

fn utf16(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().chain([0]);
    units.flat_map(u16::to_le_bytes).collect()
}

fn pad(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}

/// One entry of the version's tree. `length` counts bytes, or letters for a text.
fn node(key: &str, value: &[u8], length: usize, text: bool, inside: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0, 0];
    out.extend((length as u16).to_le_bytes());
    out.extend((text as u16).to_le_bytes());
    out.extend(utf16(key));
    pad(&mut out);
    out.extend(value);
    for entry in inside {
        pad(&mut out);
        out.extend(entry);
    }
    let whole = out.len() as u16;
    out[..2].copy_from_slice(&whole.to_le_bytes());
    out
}

fn version_info(version: &str) -> Vec<u8> {
    let mut parts = version.split(['.', '-']).map(|p| p.parse().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0u32);
    let high = next() << 16 | next();
    let low = next() << 16;
    const SIGNATURE: u32 = 0xFEEF_04BD;
    const STRUCTURE: u32 = 0x0001_0000;
    const FLAGS_MASK: u32 = 0x3F;
    const WINDOWS_NT: u32 = 0x0004_0004;
    const PROGRAM: u32 = 1;
    let fixed = [
        SIGNATURE, STRUCTURE, high, low, high, low, FLAGS_MASK, 0, WINDOWS_NT, PROGRAM, 0, 0, 0,
    ];
    let fixed: Vec<u8> = fixed.into_iter().flat_map(u32::to_le_bytes).collect();
    // Task Manager shows the description as the program's name.
    let texts = [
        ("CompanyName", "GimojjiMan"),
        ("FileDescription", "GlassDock"),
        ("FileVersion", version),
        ("InternalName", "GlassDock"),
        ("OriginalFilename", "GlassDock.exe"),
        ("ProductName", "GlassDock"),
        ("ProductVersion", version),
    ];
    let text = |(key, value): (&str, &str)| {
        let letters = value.encode_utf16().count() + 1;
        node(key, &utf16(value), letters, true, &[])
    };
    const ENGLISH_UNICODE: &str = "040904B0";
    let table = node(ENGLISH_UNICODE, &[], 0, true, &texts.map(text));
    let translation = [0x09, 0x04, 0xB0, 0x04];
    let translation = node("Translation", &translation, 4, false, &[]);
    let inside = [
        node("StringFileInfo", &[], 0, true, &[table]),
        node("VarFileInfo", &[], 0, true, &[translation]),
    ];
    node("VS_VERSION_INFO", &fixed, fixed.len(), false, &inside)
}

// ---- the object file ------------------------------------------------------------------------------------

/// The section: three levels of folders (kind, number, language), the places of the data, the data. Also says where
/// those places are, as the linker has to add the section's own address to them.
fn section(all: &[Resource]) -> (Vec<u8>, Vec<u32>) {
    const FOLDER: usize = 16;
    const ENTRY: usize = 8;
    const PLACE: usize = 16;
    const SUBFOLDER: u32 = 0x8000_0000;
    let mut kinds: Vec<u32> = all.iter().map(|r| r.kind).collect();
    kinds.dedup();
    assert!(kinds.is_sorted(), "Windows searches the kinds in order");

    let ids_at = FOLDER + kinds.len() * ENTRY;
    let languages_at = ids_at + kinds.len() * FOLDER + all.len() * ENTRY;
    let places_at = languages_at + all.len() * (FOLDER + ENTRY);
    let folder = |out: &mut Vec<u8>, entries: usize| {
        out.extend([0; FOLDER - 2]);
        out.extend((entries as u16).to_le_bytes());
    };
    let entry = |out: &mut Vec<u8>, number: u32, to: u32| {
        out.extend(number.to_le_bytes());
        out.extend(to.to_le_bytes());
    };
    let mut out = Vec::new();
    folder(&mut out, kinds.len());
    let of = |kind: u32| all.iter().filter(move |r| r.kind == kind).count();
    let mut at = ids_at;
    for &kind in &kinds {
        entry(&mut out, kind, at as u32 | SUBFOLDER);
        at += FOLDER + of(kind) * ENTRY;
    }
    let mut index = 0;
    for &kind in &kinds {
        folder(&mut out, of(kind));
        for resource in all.iter().filter(|r| r.kind == kind) {
            let language = languages_at + index * (FOLDER + ENTRY);
            entry(&mut out, resource.id, language as u32 | SUBFOLDER);
            index += 1;
        }
    }
    for i in 0..all.len() {
        folder(&mut out, 1);
        entry(&mut out, US_ENGLISH, (places_at + i * PLACE) as u32);
    }
    let mut fix = Vec::new();
    let mut data_at = places_at + all.len() * PLACE;
    for resource in all {
        fix.push(out.len() as u32);
        for n in [data_at, resource.bytes.len(), 0, 0] {
            out.extend((n as u32).to_le_bytes());
        }
        data_at = (data_at + resource.bytes.len()).next_multiple_of(4);
    }
    for resource in all {
        out.extend(&resource.bytes);
        pad(&mut out);
    }
    (out, fix)
}

fn object(all: &[Resource]) -> Vec<u8> {
    const X64: u16 = 0x8664;
    const HEADERS: u32 = 20 + 40;
    const RELATIVE_TO_IMAGE: u16 = 3;
    const DATA_READ_ALIGNED_4: u32 = 0x4030_0040;
    const STATIC: u8 = 3;
    const NAME: &[u8; 8] = b".rsrc\0\0\0";
    let (data, fix) = section(all);
    let fixes_at = HEADERS + data.len() as u32;
    let symbols_at = fixes_at + fix.len() as u32 * 10;
    let mut out = Vec::new();

    out.extend(X64.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    for n in [0, symbols_at, 1, 0] {
        out.extend(n.to_le_bytes());
    }

    out.extend(NAME);
    for n in [0, 0, data.len() as u32, HEADERS, fixes_at, 0] {
        out.extend(n.to_le_bytes());
    }
    out.extend((fix.len() as u16).to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend(DATA_READ_ALIGNED_4.to_le_bytes());

    out.extend(&data);
    for at in fix {
        out.extend(at.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(RELATIVE_TO_IMAGE.to_le_bytes());
    }

    // The section's own symbol, then an empty table of long names.
    out.extend(NAME);
    out.extend(0u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out.extend([STATIC, 0]);
    out.extend(4u32.to_le_bytes());
    out
}
