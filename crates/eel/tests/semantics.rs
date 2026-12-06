use eel::{Globals, Vm};

fn run(src: &str) -> (Vm, Globals) {
    let mut g = Globals::default();
    let mut vm = Vm::new();
    let p = vm.compile(src).unwrap_or_else(|e| panic!("{src}: {e}"));
    vm.run(&p, &mut g);
    (vm, g)
}

fn val(src: &str, var: &str) -> f64 {
    let (mut vm, _) = run(src);
    let v = vm.var(var);
    vm.get(v)
}

#[test]
fn arithmetic_precedence() {
    assert_eq!(val("x = 1 + 2*3", "x"), 7.0);
    assert_eq!(val("x = -2^2", "x"), -4.0);
    assert_eq!(val("x = 2^3^2", "x"), 64.0); // pow(2, 3)^2 via text rewriting
    assert_eq!(val("x = 10 - 4 - 3", "x"), 3.0);
    assert_eq!(val("x = 7 % 3", "x"), 1.0);
    assert_eq!(val("x = 5 | 2", "x"), 7.0);
    assert_eq!(val("x = 6 & 3", "x"), 2.0);
}

#[test]
fn assignment_sanitizes() {
    assert_eq!(val("x = 1/0", "x"), 0.0);
    assert_eq!(val("x = 0; x += 1/0", "x"), f64::INFINITY);
    assert_eq!(val("x = sqrt(-4)", "x"), 2.0);
}

#[test]
fn comparisons_and_logic() {
    assert_eq!(val("x = 1 == 1.000001", "x"), 1.0);
    assert_eq!(val("x = 1 != 1.000001", "x"), 0.0);
    assert_eq!(val("x = 2 > 1 && 3 < 4", "x"), 1.0);
    assert_eq!(val("x = 0 || 0.000001", "x"), 0.0);
    assert_eq!(val("x = !0", "x"), 1.0);
    assert_eq!(val("x = above(3, 2) + below(3, 2) + equal(2, 2)", "x"), 2.0);
}

#[test]
fn ternary_and_if() {
    assert_eq!(val("a = 5; x = a > 3 ? 10 : 20", "x"), 10.0);
    assert_eq!(val("x = if(0, 1, 2)", "x"), 2.0);
    // Only the taken branch is evaluated.
    let (mut vm, _) = run("y = 0; x = if(1, 1, y = 9)");
    let y = vm.var("y");
    assert_eq!(vm.get(y), 0.0);
}

#[test]
fn short_circuit() {
    let (mut vm, _) = run("y = 0; x = 0 && (y = 1)");
    let y = vm.var("y");
    assert_eq!(vm.get(y), 0.0);
    let (mut vm, _) = run("y = 0; x = band(0, y = 1)");
    let y = vm.var("y");
    assert_eq!(vm.get(y), 1.0);
}

#[test]
fn sequences_in_parens() {
    assert_eq!(val("x = (a = 2; b = 3; a*b)", "x"), 6.0);
    assert_eq!(val("x = exec2(1, 2)", "x"), 2.0);
    assert_eq!(val("x = exec3(1, 2, 3)", "x"), 3.0);
}

#[test]
fn loops() {
    assert_eq!(val("i = 0; loop(10, i += 1)", "i"), 10.0);
    assert_eq!(val("i = 0; loop(-3, i += 1)", "i"), 0.0);
    assert_eq!(val("i = 0; loop(2.9, i += 1)", "i"), 2.0);
    assert_eq!(val("i = 0; while(i += 1; i < 5)", "i"), 5.0);
    assert_eq!(val("i = 0; while((i += 1) < 2000000)", "i"), 1_048_576.0);
}

#[test]
fn megabuf_and_brackets() {
    let (vm, _) = run("megabuf(10) = 3; i = 2; i[5] = 4; megabuf(-1) = 7");
    assert_eq!(vm.megabuf(10), 3.0);
    assert_eq!(vm.megabuf(7), 4.0);
    assert_eq!(val("megabuf(3) = 9; x = megabuf(2.99999)", "x"), 9.0);
    assert_eq!(val("x = megabuf(1000000000000)", "x"), 0.0);
}

#[test]
fn memset_memcpy() {
    let (vm, _) = run("memset(100, 2, 10); memcpy(105, 100, 10)");
    assert_eq!(vm.megabuf(109), 2.0);
    assert_eq!(vm.megabuf(114), 2.0);
    assert_eq!(vm.megabuf(115), 0.0);
}

#[test]
fn shared_globals() {
    let mut g = Globals::default();
    let mut a = Vm::new();
    let mut b = Vm::new();
    let pa = a.compile("reg07 = 42; gmegabuf(5) = 1.5").unwrap();
    let pb = b.compile("x = reg07 + gmegabuf(5)").unwrap();
    a.run(&pa, &mut g);
    b.run(&pb, &mut g);
    let x = b.var("x");
    assert_eq!(b.get(x), 43.5);
    // megabuf is per VM.
    let pa = a.compile("megabuf(1) = 5").unwrap();
    let pb = b.compile("y = megabuf(1)").unwrap();
    a.run(&pa, &mut g);
    b.run(&pb, &mut g);
    let y = b.var("y");
    assert_eq!(b.get(y), 0.0);
}

#[test]
fn pointer_semantics() {
    // The left operand is read after the right side runs.
    assert_eq!(val("a = 1; x = a + (a = 5)", "x"), 10.0);
    // Assigning through a conditional / min.
    let (mut vm, _) = run("a = 1; b = 2; (a > b ? a : b) = 9; min(a, b) = 0");
    let (a, b) = (vm.var("a"), vm.var("b"));
    assert_eq!((vm.get(a), vm.get(b)), (0.0, 9.0));
}

#[test]
fn names_case_and_truncation() {
    assert_eq!(val("Foo = 3; x = fOO", "x"), 3.0);
    assert_eq!(
        val("abcdefghijklmnopQ = 4; x = abcdefghijklmnopZ", "x"),
        4.0
    );
    assert_eq!(val("x = $PI", "x"), std::f64::consts::PI);
    assert_eq!(val("x = int(2.7) + 0x10", "x"), 18.0);
}

#[test]
fn comments_and_statements() {
    assert_eq!(val("x = 1; // y = 2\n x = x + 1; /* x = 100; */", "x"), 2.0);
    assert_eq!(val(";;x=3;;", "x"), 3.0);
}

#[test]
fn compile_errors() {
    let mut vm = Vm::new();
    assert!(vm.compile("x = sin(1, 2)").is_err());
    assert!(vm.compile("x = (1 + 2").is_err());
    assert!(vm.compile("x = 1; y = sin").is_err());
    assert!(vm.compile("x = 1e5").is_err()); // no exponent notation in EEL
    assert!(vm.compile("").unwrap().is_empty());
}

#[test]
fn rand_is_deterministic_and_bounded() {
    let (vm, _) = run("a = rand(100); b = rand(0)");
    for (name, v) in vm.vars() {
        match name {
            "a" => assert!((0.0..=100.0).contains(&v)),
            "b" => assert!((0.0..=1.0).contains(&v)),
            _ => {}
        }
    }
    assert_eq!(val("x = rand(100)", "x"), val("x = rand(100)", "x"));
}

#[test]
fn milkdrop_style_per_frame() {
    let src = "
        wave_r = 0.5 + 0.5*sin(time*1.13);
        zoom = zoom + 0.02*bass_att;
        q1 = (bass > 1.2) ? 1 : q1*0.9;
        rot = rot + 0.01*sign(q1 - 0.5);
    ";
    let mut g = Globals::default();
    let mut vm = Vm::new();
    let (time, zoom, bass, bass_att, q1) = (
        vm.var("time"),
        vm.var("zoom"),
        vm.var("bass"),
        vm.var("bass_att"),
        vm.var("q1"),
    );
    let p = vm.compile(src).unwrap();
    vm.set(time, 2.0);
    vm.set(zoom, 1.0);
    vm.set(bass, 1.5);
    vm.set(bass_att, 1.0);
    vm.run(&p, &mut g);
    assert!((vm.get(zoom) - 1.02).abs() < 1e-12);
    assert_eq!(vm.get(q1), 1.0);
}
