//! @file `build.rs`
//!
//! @version 0.1.1
//! @author `BleckWolf25`
//! @license MIT
//!
//! @summary Embeds `assets/beaudyshell.ico` as a `Win32` `PE` icon resource on `Windows` `MSVC`.
//!
//! @since 14/12/2026
//! @updated 14/12/2026

#![forbid(unsafe_code)]
#![warn(missing_docs)]

// ---------- IMPORTS
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

// ---------- CONSTANTS
/// `Win32` resource type ordinal for individual icon frames (`RT_ICON`).
const RT_ICON: u16 = 3;

/// `Win32` resource type ordinal for the icon directory (`RT_GROUP_ICON`).
const RT_GROUP_ICON: u16 = 14;

/// Relative path from `crates/bs-ui` to the workspace icon asset.
const ICO_REL_PATH: &str = "../../assets/beaudyshell.ico";

// ---------- TYPES
/// `Win32` `.res` ordinal header descriptor.
#[derive(Clone, Copy)]
struct ResHeaderSpec {
    data_size: u32,
    res_type: u16,
    res_id: u16,
    flags: u16,
}

// ---------- FUNCTIONS
fn main() {
    println!("cargo:rerun-if-changed={ICO_REL_PATH}");

    let is_win_msvc = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !is_win_msvc {
        return;
    }

    let Ok(out_dir) = env::var("OUT_DIR") else {
        return;
    };
    let ico_path = Path::new(ICO_REL_PATH);
    let Ok(ico_bytes) = fs::read(ico_path) else {
        return;
    };
    let Some(res_bytes) = compile_ico_to_res(&ico_bytes) else {
        return;
    };

    let res_path = PathBuf::from(out_dir).join("beaudyshell.res");
    if fs::write(&res_path, res_bytes).is_ok() {
        println!(
            "cargo:rustc-link-arg-bin=beaudyshell={}",
            res_path.display()
        );
    }
}

/// Converts a standard `.ico` file into a `Win32` `.res` binary accepted by `link.exe`.
fn compile_ico_to_res(ico: &[u8]) -> Option<Vec<u8>> {
    if ico.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let dir_end = 6_usize.checked_add(usize::from(count).checked_mul(16)?)?;
    if count == 0 || ico.len() < dir_end {
        return None;
    }

    let mut out = Vec::with_capacity(ico.len() + 256);
    // Standard empty 32-byte `.res` file preamble.
    push_res_header(
        &mut out,
        ResHeaderSpec {
            data_size: 0,
            res_type: 0,
            res_id: 0,
            flags: 0,
        },
    );

    let mut group_dir = Vec::with_capacity(6 + usize::from(count) * 14);
    group_dir.extend_from_slice(&ico[..6]);

    for idx in 0..usize::from(count) {
        let entry_off = 6 + idx * 16;
        let entry = ico.get(entry_off..entry_off + 16)?;
        let size = usize::try_from(u32::from_le_bytes([
            entry[8], entry[9], entry[10], entry[11],
        ]))
        .ok()?;
        let data_off = usize::try_from(u32::from_le_bytes([
            entry[12], entry[13], entry[14], entry[15],
        ]))
        .ok()?;
        let frame = ico.get(data_off..data_off.checked_add(size)?)?;
        let ordinal = u16::try_from(idx + 1).ok()?;

        group_dir.extend_from_slice(&entry[..12]);
        group_dir.extend_from_slice(&ordinal.to_le_bytes());

        push_res_entry(&mut out, RT_ICON, ordinal, frame);
    }

    push_res_entry(&mut out, RT_GROUP_ICON, 1, &group_dir);
    Some(out)
}

/// Appends one `DWORD`-aligned resource entry to `out`.
fn push_res_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    let data_size = u32::try_from(data.len()).unwrap_or(0);
    push_res_header(
        out,
        ResHeaderSpec {
            data_size,
            res_type,
            res_id,
            flags: 0x1030,
        },
    );
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// Writes a 32-byte ordinal-type / ordinal-name `Win32` resource header.
fn push_res_header(out: &mut Vec<u8>, spec: ResHeaderSpec) {
    out.extend_from_slice(&spec.data_size.to_le_bytes());
    out.extend_from_slice(&32_u32.to_le_bytes());
    out.extend_from_slice(&0xFFFF_u16.to_le_bytes());
    out.extend_from_slice(&spec.res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFF_u16.to_le_bytes());
    out.extend_from_slice(&spec.res_id.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&spec.flags.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
}
