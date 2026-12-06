# NeoTeletext

A desktop browser for teletext channels on the web, built on the neoteletext engine (`~/devel/neoteletext-renderer-teletext`) at a pinned commit. The code is in `native/`. The earlier Tauri design and its prototypes were removed on 21 October 2026 (decision 50) and are kept in git at the tag `prototypes-final`; a path under `prototypes/` in any document is a path there.

## How we work

@~/devel/neoteletext-common/DEVELOPMENT.md

That is the one document of how we work, for every NeoTeletext repository, with rdm as the record of all work (DEC-2162). This file says only what is particular to this repository; where the two differ, that document holds.

## Requirements, decisions, checklists and to-dos: rdm only

They are records in rdm, reached through its MCP tools (search, get_record, list_records, create_record, revise_record, set_status, link_records), since 30 October 2026 (rdm decision DEC-1389). **Never create or edit a file to record one:** there is no `docs/requirements.md`, `TECH-DEBT.md` or decisions section in `docs/architecture.md` any more, and a hook refuses edits to those files. Old identifiers still work in rdm: "Requirement 6.3", "Decision 50", "Open decision 4", "TECH-DEBT 12". A requirement has its Statement, Reason, Source, Verification and State in its body; its State is also rdm's implementation status. Work owed is an rdm to-do, not a list in a file. If a merge brings one of those files back, record what it adds in rdm and delete the file.

## Key documents

- The requirements (the only normative text) and the owner's decisions: rdm, above.
- `docs/architecture.md`: the design. Section 5 the engine and its pinned commit; section 15 what is built; section 17 the glossary.
- `docs/security-analysis.md`, and one security analysis per feature beside its design: `hyperlinks.md` with `hyperlinks-security.md`, `interaction.md` with `interaction-security.md`, `sandboxing.md` with `sandboxing-security.md`, `history-and-bookmarks.md` with `history-and-bookmarks-security.md`, `discovery.md` with `discovery-security.md`, `post-quantum.md` with `post-quantum-security.md`.
- `docs/licensing.md` and `CREDITS.md`.
- `docs/native-interface-design.md`: how the native interface was chosen and what was built when.

## Rules particular to this repository

- **Security first** (decision 4, requirement 1.2): the browser runs as separate processes (the launcher, then the broker, the trusted core, a decoder for each channel, the fetcher, the interface, the keyboard, the sound helper, the file chooser and the updater), and security never depends on the interface's code (decision 20). A change touching requirement sections 3 to 8, 10, 11 or 13 is reviewed against `security-analysis.md`.
- **The engine does the teletext** (requirement 2.1): recognition, decoding, rendering and web-protocol reading are the engine's; every limit is an engine constant used by name (requirement 2.4). What the engine lacks is added there, by its own process, and the pin moved here (`DEVELOPMENT.md` section 11).
- **No script engine, web engine or interpreter** in the tree (requirement 1.3).
- **Unsafe code** only in `dock-menu` (`src/mac.rs`), `web-opener` (`src/windows.rs`), `confine`'s platform modules (its `linux/`, `unix/` and `windows/` leaves), `os-install`, and the platform modules of `presenter` and `sound-output` (requirement 10.12, DEC-7168).
- **No broadcast recordings or sites built from them** are committed; they stay in ignored folders such as `native/target/sites` (requirement 14.6).

## Commands

- Tools: `scripts/tools.sh` installs the pinned tools into the ignored `tools/`; the check script sources it and refuses other versions.
- Edit loop: `scripts/try.sh` (Clippy on every save) or `scripts/try.sh <crate> [filter]`.
- Gates and the work branch: `scripts/check.sh commit | push | full`; the Linux stage runs on `NEOTELETEXT_LINUX_HOST`, `foundintelquiet4060` by default. How they work and the day-to-day routine: `DEVELOPMENT.md` section 9.
- The reference channel: `cargo run -p neoteletext-site -- terminal [port] [--relay URL] [--podcast FILE.wav]`.
- A local qrkeyboard relay for tests: `NEOTELETEXT_QRKEYBOARD_RELAY` names one, in a debug build only, which alone gives the phone keyboard the local network (decision 100); qrkeyboard.com runs protocol 3 since 21 October 2026.
- Input trace: `neoteletext --input-trace` shows each input event sent to a channel on the open page's row 0, with a count of the same event running (decision 115).
- Diagnostics on standard error: `NEOTELETEXT_AUDIO_TRACE=1` reports the sound operations, the device's peak level and each start and stop of the output device; `NEOTELETEXT_FRAME_TRACE=1` reports every frame drawn and its cost, every page frame and update that arrives, and every look asked for under the pointer (decision 117). Each helper reports what confined it at start (`confine`); every layer is required, and a process that cannot have one does not run (decision 58).
- Windows: built and tested by hand in the virtual machine (`DEVELOPMENT.md` section 12.1).
