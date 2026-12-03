// These checks inspect the executable Cargo will package, not the test binary.
#![cfg(not(debug_assertions))]

#[cfg(windows)]
#[test]
fn windows_ships_each_text_face_once() {
    let binary = std::fs::read(env!("CARGO_BIN_EXE_sqltools-rust")).unwrap();
    for (name, font) in [
        ("Hack", epaint_default_fonts::HACK_REGULAR),
        ("Ubuntu Light", epaint_default_fonts::UBUNTU_LIGHT),
    ] {
        let copies = binary
            .windows(font.len())
            .filter(|&data| data == font)
            .count();
        assert_eq!(copies, 1, "{name} copies in the Windows release executable");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn macos_release_omits_local_symbols() {
    let output = std::process::Command::new("xcrun")
        .args(["otool", "-l", env!("CARGO_BIN_EXE_sqltools-rust")])
        .output()
        .unwrap();
    assert!(output.status.success());
    let load_commands = String::from_utf8(output.stdout).unwrap();
    let locals = load_commands
        .lines()
        .find_map(|line| line.trim().strip_prefix("nlocalsym "));
    assert_eq!(locals, Some("0"));
}
