//! Translate every warp/comp shader in `MILKDROP_CORPUS` and validate the WGSL with naga.
//! Run with: `cargo test -p shader-xlat --test corpus -- --ignored --nocapture`

use std::collections::BTreeMap;
use std::path::PathBuf;

use shader_xlat::{ShaderKind, translate};

fn corpus_dir() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("MILKDROP_CORPUS") {
        return Some(PathBuf::from(d));
    }
    let d = PathBuf::from(std::env::var("APPDATA").ok()?).join("WACUP/Plugins/Milkdrop2/presets");
    d.is_dir().then_some(d)
}

fn validate(wgsl: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(wgsl).map_err(|e| e.emit_to_string(wgsl))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| format!("{:?}", e.into_inner()))?;
    Ok(())
}

#[test]
#[ignore = "needs a preset corpus (MILKDROP_CORPUS)"]
fn translate_corpus() {
    let Some(dir) = corpus_dir() else { return };
    let mut total = 0;
    let mut ok = 0;
    let mut reasons: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let dump = std::env::var("XLAT_DUMP").ok();
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path
            .extension()
            .is_none_or(|x| !x.eq_ignore_ascii_case("milk"))
        {
            continue;
        }
        let p = preset::Preset::load(&path).unwrap();
        for (kind, text) in [
            (
                ShaderKind::Warp,
                p.warp_shader_or_generated(shader_xlat::DEFAULT_WARP),
            ),
            (
                ShaderKind::Comp,
                p.comp_shader_or_generated(shader_xlat::DEFAULT_COMP),
            ),
        ] {
            total += 1;
            let r = translate(kind, &text)
                .map_err(|e| e.to_string())
                .and_then(|t| {
                    validate(&t.wgsl).map_err(|e| {
                        if dump.as_deref() == Some(p.name.as_str()) {
                            eprintln!("{}", t.wgsl);
                        }
                        format!("naga: {}", e.lines().next().unwrap_or(""))
                    })
                });
            match r {
                Ok(()) => ok += 1,
                Err(msg) => {
                    let key: String = msg.chars().take(70).collect();
                    reasons
                        .entry(key)
                        .or_default()
                        .push(format!("{} ({kind:?})", p.name));
                }
            }
        }
    }
    let mut sorted: Vec<_> = reasons.into_iter().collect();
    sorted.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    for (k, v) in sorted.iter().take(25) {
        eprintln!("{:4}  {k}\n        e.g. {}", v.len(), v[0]);
    }
    eprintln!(
        "translated+validated {ok}/{total} ({:.1}%)",
        100.0 * ok as f64 / total as f64
    );
    assert!(total > 0);
}
