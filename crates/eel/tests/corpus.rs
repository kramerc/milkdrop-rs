//! Compile every equation block in a directory of `.milk` presets.
//!
//! Run with: `MILKDROP_CORPUS=<dir> cargo test -p eel --test corpus -- --ignored --nocapture`
//! This uses a rough block extractor; the real `.milk` parser lives in the `preset` crate.

use std::collections::BTreeMap;
use std::path::PathBuf;

fn corpus_dir() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("MILKDROP_CORPUS") {
        return Some(PathBuf::from(d));
    }
    let appdata = std::env::var("APPDATA").ok()?;
    let d = PathBuf::from(appdata).join("WACUP/Plugins/Milkdrop2/presets");
    d.is_dir().then_some(d)
}

/// Equation-block prefixes, matched in order (longer/more specific first).
fn block_key(name: &str) -> Option<(String, u32)> {
    const SIMPLE: &[&str] = &["per_frame_init_", "per_frame_", "per_pixel_"];
    for p in SIMPLE {
        if let Some(n) = name.strip_prefix(p) {
            return n.parse().ok().map(|n| (p.to_string(), n));
        }
    }
    for kind in ["wave_", "shape_"] {
        if let Some(rest) = name.strip_prefix(kind) {
            let (idx, rest) = rest.split_once('_')?;
            idx.parse::<u32>().ok()?;
            for sub in ["init", "per_frame", "per_point"] {
                if let Some(n) = rest.strip_prefix(sub) {
                    return n.parse().ok().map(|n| (format!("{kind}{idx}_{sub}"), n));
                }
            }
        }
    }
    None
}

/// MilkDrop strips `//` comments per line and joins lines with no separator.
fn strip_comment(line: &str) -> &str {
    match line.find("//") {
        Some(i) => &line[..i],
        None => line,
    }
}

#[test]
#[ignore = "needs a preset corpus (MILKDROP_CORPUS)"]
fn compile_corpus_equations() {
    let Some(dir) = corpus_dir() else {
        eprintln!("no corpus directory; skipping");
        return;
    };
    let mut files = 0;
    let mut blocks = 0;
    let mut failures = Vec::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path
            .extension()
            .is_none_or(|e| !e.eq_ignore_ascii_case("milk"))
        {
            continue;
        }
        files += 1;
        let bytes = std::fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        let mut groups: BTreeMap<String, BTreeMap<u32, String>> = BTreeMap::new();
        for line in text.lines() {
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            if let Some((key, n)) = block_key(name.trim()) {
                groups
                    .entry(key)
                    .or_default()
                    .insert(n, strip_comment(value).to_string());
            }
        }
        for (key, lines) in groups {
            // ReadCode stops at the first missing line number.
            let mut src = String::new();
            for i in 1.. {
                match lines.get(&i) {
                    Some(l) => src.push_str(l),
                    None => break,
                }
            }
            blocks += 1;
            let mut vm = eel::Vm::new();
            if let Err(e) = vm.compile(&src) {
                failures.push(format!(
                    "{}: {key}: {e}",
                    path.file_name().unwrap().to_string_lossy()
                ));
            }
        }
    }
    eprintln!(
        "{files} presets, {blocks} equation blocks, {} failed",
        failures.len()
    );
    for f in failures.iter().take(40) {
        eprintln!("  {f}");
    }
    assert!(files > 0);
}
