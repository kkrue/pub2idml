// SPDX-License-Identifier: MPL-2.0
//! Feed damaged versions of real files to the converter and make sure it
//! never panics or hangs: truncate each stream and flip bytes throughout.
//!
//!     cargo run --release --example robustness -- some/*.pub

use std::io::{Read, Write};

fn streams(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut ole = cfb::CompoundFile::open(std::io::Cursor::new(bytes)).unwrap();
    let paths: Vec<String> = ole
        .walk()
        .filter(|e| e.is_stream())
        .map(|e| e.path().to_string_lossy().into_owned())
        .collect();
    paths
        .into_iter()
        .map(|p| {
            let mut v = Vec::new();
            ole.open_stream(&p).unwrap().read_to_end(&mut v).unwrap();
            (p, v)
        })
        .collect()
}

fn rebuild(parts: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut ole = cfb::CompoundFile::create(std::io::Cursor::new(Vec::new())).unwrap();
    for (p, data) in parts {
        let path = std::path::Path::new(p);
        if let Some(parent) = path.parent() {
            let _ = ole.create_storage_all(parent);
        }
        ole.create_stream(path).unwrap().write_all(data).unwrap();
    }
    ole.into_inner().into_inner()
}

fn main() {
    let mut runs = 0;
    for f in std::env::args().skip(1) {
        let bytes = std::fs::read(&f).unwrap();
        let parts = streams(&bytes);
        for (i, (name, data)) in parts.iter().enumerate() {
            let n = data.len().max(1);
            for step in 0..24 {
                // Truncated stream
                let mut p = parts.clone();
                p[i].1.truncate(n * step / 24);
                let _ = pub2idml::load(&rebuild(&p)).map(|d| pub2idml::idml::write(&d));
                // Corrupted bytes
                let mut p = parts.clone();
                let mut x = (step + 1) * 2654435761usize;
                for _ in 0..16 {
                    x = x
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    let at = (x >> 16) % n;
                    if let Some(b) = p[i].1.get_mut(at) {
                        *b ^= (x >> 8) as u8 | 1;
                    }
                }
                let _ = pub2idml::load(&rebuild(&p)).map(|d| pub2idml::idml::write(&d));
                runs += 2;
            }
            eprintln!("{f}: {name} ok");
        }
    }
    println!("{runs} damaged files handled without a crash");
}
