//! DEC-7605 (TODO-7590, the security review of 3 December 2026, P03-2):
//! the sound helper holds the sound server's socket, so it parses and
//! renders no instrument of a page's; its instrument process, confined as
//! a decoder is, alone links them. The commit gate checks the whole tree
//! (`scripts/check.sh`); this holds the helper's own manifest to it.

/// The sound helper's manifest, as it was built.
const MANIFEST: &str = include_str!("../Cargo.toml");
/// The engine's instruments.
const INSTRUMENTS: &str = "neoteletext-audio-instruments";

/// The names of the dependencies in the manifest's `[dependencies]` and
/// target-specific dependency tables, which a shipped build links; its
/// development dependencies are left out.
fn linked() -> Vec<&'static str> {
    let mut names = Vec::new();
    let mut linking = false;
    for line in MANIFEST.lines().map(str::trim) {
        if line.starts_with('[') {
            linking = line == "[dependencies]" || (line.starts_with("[target.") && line.ends_with(".dependencies]"));
        } else if linking
            && !line.starts_with('#')
            && let Some((name, _)) = line.split_once('=')
        {
            names.push(name.trim().trim_end_matches(".workspace").trim());
        }
    }
    names
}

/// Fails on the code before DEC-7605, whose helper linked the instruments
/// and rendered every local sound in its own audio thread.
#[test]
fn the_sound_helper_links_no_instrument() {
    let linked = linked();
    assert!(linked.contains(&"protocol") && linked.contains(&"sound-output"), "the manifest was read: {linked:?}");
    assert!(!linked.contains(&INSTRUMENTS), "the sound helper links the instruments: {linked:?}");
}
