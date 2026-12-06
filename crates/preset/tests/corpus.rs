//! Parse every preset in `MILKDROP_CORPUS` and compile all of its equation blocks.
//! Run with: `cargo test -p preset --test corpus -- --ignored --nocapture`

use std::path::PathBuf;

fn corpus_dir() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("MILKDROP_CORPUS") {
        return Some(PathBuf::from(d));
    }
    let d = PathBuf::from(std::env::var("APPDATA").ok()?).join("WACUP/Plugins/Milkdrop2/presets");
    d.is_dir().then_some(d)
}

#[test]
#[ignore = "needs a preset corpus (MILKDROP_CORPUS)"]
fn parse_corpus() {
    let Some(dir) = corpus_dir() else { return };
    let (mut n, mut with_warp, mut with_comp, mut fails) = (0, 0, 0, Vec::new());
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path
            .extension()
            .is_none_or(|x| !x.eq_ignore_ascii_case("milk"))
        {
            continue;
        }
        n += 1;
        let p = preset::Preset::load(&path).unwrap();
        with_warp += !p.warp_shader.is_empty() as usize;
        with_comp += !p.comp_shader.is_empty() as usize;
        let mut blocks = vec![&p.per_frame_init_code, &p.per_frame_code, &p.per_pixel_code];
        for w in &p.waves {
            blocks.extend([&w.init_code, &w.per_frame_code, &w.per_point_code]);
        }
        for s in &p.shapes {
            blocks.extend([&s.init_code, &s.per_frame_code]);
        }
        for b in blocks {
            if let Err(err) = eel::Vm::new().compile(&preset::eel_source(b)) {
                fails.push(format!("{}: {err}", p.name));
            }
        }
    }
    eprintln!(
        "{n} presets; {with_warp} with warp shader, {with_comp} with comp shader; {} eel failures",
        fails.len()
    );
    for f in fails.iter().take(20) {
        eprintln!("  {f}");
    }
    assert!(n > 0);
}
