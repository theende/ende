// Copyright 2026 the Ende authors. MIT license.

//! (Ende only.) The hash of everything the type checker embeds (the lib .d.ts
//! files and the TypeScript compiler sources). The type-check cache uses it as
//! part of its version, so a change to any of them empties the cache even when
//! Ende's version string stays the same, as in debug builds. tsc's incremental
//! build info reports the built-in libs as version "1", so without this it
//! keeps reusing results from the old types.
//!
//! cli/build.rs computes it into `ENDE_TSC_SOURCES_HASH`. Under the `hmr`
//! feature the files are read from disk at run time, so the cache computes it
//! again then.

use std::path::Path;
use std::path::PathBuf;

use sha2::Digest;

/// The hashed files, relative to the cli crate folder, in hash order.
pub fn tsc_source_files(cli_dir: &Path) -> Vec<PathBuf> {
  let dts_dir = Path::new("tsc/dts");
  let mut files = Vec::new();
  for entry in std::fs::read_dir(cli_dir.join(dts_dir)).unwrap() {
    let entry = entry.unwrap();
    if entry.path().is_file() {
      files.push(dts_dir.join(entry.file_name()));
    }
  }
  files.sort();
  for js in [
    "tsc/00_typescript.js",
    "tsc/97_ts_host.js",
    "tsc/98_lsp.js",
    "tsc/99_main_compiler.js",
  ] {
    files.push(PathBuf::from(js));
  }
  files
}

/// The first 16 hex digits of the SHA-256 of `tsc_source_files`.
pub fn tsc_sources_hash(cli_dir: &Path) -> String {
  let mut hasher = sha2::Sha256::new();
  for path in tsc_source_files(cli_dir) {
    let contents = std::fs::read(cli_dir.join(&path)).unwrap();
    hasher.update(path.to_string_lossy().as_bytes());
    hasher.update((contents.len() as u64).to_le_bytes());
    hasher.update(&contents);
  }
  let hash = format!("{:x}", hasher.finalize());
  hash[..16].to_string()
}
