# NeoTeletext: licensing

NeoTeletext follows the teletext engine's licensing rule, set out in `LICENSING.md` of the neoteletext repository: using third-party material must never compromise the MIT licence. Anyone who takes our code must be able to use, change and ship it, open or closed, under the MIT licence alone. This document applies that rule to the browser and records what the browser uses.

This is the project's reading of the licences, not legal advice.

## 1. The browser's own licence

**MIT,** as the engine, decided by the owner on 20 October 2026 (decision 41 of `architecture.md`): the `LICENSE` file at the repository's root, and the `license` field of the workspace's crates.

## 2. What is acceptable

| Kind | Licences | Why our licence is not compromised | Conditions |
|---|---|---|---|
| **Code compiled into the browser** | MIT, Apache-2.0 (also with the LLVM exception), BSD-2-Clause, BSD-3-Clause, Zlib, ISC, CC0-1.0, and Unicode-3.0 for ICU4X's text data (`native/deny.toml`); `webpki-roots` alone under CDLA-Permissive-2.0, Mozilla's root certificates as data (an exception in `native/deny.toml` and `native/tuf/deny.toml`) | Permissive: they ask for a notice and nothing more | Keep their notices in any binary distribution |
| **A choice of licences** | For example `byteorder` (Unlicense or MIT), `r-efi` (MIT, Apache-2.0 or LGPL-2.1-or-later) | We take it under a permissive choice | None beyond that choice's own |
| **Fonts shipped with the browser** | SIL Open Font License 1.1 (Roboto, Open Sans, in `native/draw-raster/fonts/` with their licence texts; the engine's Noto Teletext, compiled in with the engine, its licence text in `native/decoder/NotoTeletext-OFL.txt`) | The OFL binds the font, not the program that draws it | Ship the OFL text with each font; never sell a font on its own |
| **System libraries loaded at run time and not shipped** | LGPL-2.1-or-later (glibc, ALSA's `libasound`), GPL with the GCC Runtime Library Exception (`libgcc_s`), and each operating system's own libraries | Linked dynamically from the user's own system, so the user can always replace them, which is all the LGPL asks | Never link them statically and never bundle them (section 3) |

The owner accepted the system's LGPL `libasound` for sound on Linux on 19 October 2026 (decision 40).

`landlock` (MIT or Apache-2.0), `seccompiler` (Apache-2.0 or BSD-3-Clause) and `libc` (MIT or Apache-2.0), approved on 22 October 2026 for the Linux sandboxes (decision 52), are Linux-only dependencies of `confine`.

**The general web client** (22 November 2026, neoteletext-common's DEC-7260 items 6 to 8, adopted by DEC-7262), in the fetcher only: `hyper` 1.12.0 (MIT) for HTTP/1.1 and HTTP/2, with `h2` 0.4.20, `http-body` 1.1.0, `tokio-util` 0.7.20, `try-lock` 0.2.5 and `want` 0.3.2 (MIT), `http` 1.5.0, `httparse` 1.10.1, `itoa` 1.0.19, `futures-channel` and `futures-sink` 0.3.34 (MIT or Apache-2.0) and `fnv` 1.0.7 (Apache-2.0 or MIT); `tokio` 1.54.1 (MIT), its single-threaded runtime, with `mio` 1.2.5 and `tokio-macros` 2.7.2 (MIT) and `socket2` 0.6.5 (MIT or Apache-2.0); `tokio-rustls` 0.26.6 (MIT or Apache-2.0) over the `rustls` and `ring` already here; `url` 2.5.9 with `idna` 1.1.0, `idna_adapter` 1.2.2 and `form_urlencoded` 1.2.3 (MIT or Apache-2.0), whose Unicode tables are the ICU4X crates already in the tree for the interface's text (Unicode-3.0, accepted for this use by the owner in DEC-7261); `cookie` 0.18.3 and `cookie_store` 0.22.1 (MIT or Apache-2.0) with `time` 0.3.55, `time-core`, `time-macros`, `deranged`, `num-conv`, `powerfmt`, `document-features` and `litrs` (MIT or Apache-2.0); `publicsuffix` 2.3.0 and `psl-types` 2.0.11 (MIT or Apache-2.0), the reader of the public suffix list; the list itself, `native/fetcher/data/public-suffix/public_suffix_list.dat`, the publisher's file of 21 November 2026 kept unmodified under MPL-2.0 with its licence text, provenance and refresh procedure beside it (`NOTICE.txt`), which the owner accepted as data for the cookie rules (DEC-7340) and which the commit gate holds to its recorded SHA-256; `flate2` 1.1.10 (MIT or Apache-2.0) over `miniz_oxide` for gzip and deflate bodies, never a C zlib; and `brotli-decompressor` 6.3.2 (BSD-3-Clause or MIT) with `alloc-no-stdlib` 3.0.0 and `alloc-stdlib` 0.3.0 (BSD-3-Clause), without its `unsafe` feature. All are pure Rust, taken under the owner's standing approval of pure-Rust libraries (DEC-6579) with hyper, h2, tokio and the cookie crates named in DEC-7260; they add no native code. zstd is not decoded, its library being C; no program links libcurl (DEC-7253). `cargo deny check licenses` passes.

**The shared connection's QUIC** (20 November 2026, neoteletext-common's DEC-6979), in the fetcher only, through the engine's `neoteletext-transport`: `quinn-proto` 0.11.19 (MIT or Apache-2.0), QUIC as a state machine without input or output, with its default features off and `rustls-ring` on, and what it brings: `bytes` 1.12.2 and `slab` 0.4.12 (MIT), `rand` 0.10.4, `rand_core` 0.10.1, `rand_pcg` 0.10.3, `chacha20` 0.10.2, `cpufeatures` 0.3.1 and `getrandom` 0.4.3 (MIT or Apache-2.0), `rustc-hash` 2.1.3 and `pin-project-lite` 0.2.18 (Apache-2.0 or MIT), `lru-slab` 0.1.3 and `tinyvec` 1.13.3 (MIT, Apache-2.0 or Zlib), `thiserror` 2.0.21 (MIT or Apache-2.0), and `tracing` 0.1.44 with `tracing-core` 0.1.36 (MIT), for which no subscriber is installed, so nothing is logged. All are pure Rust, taken under the owner's standing approval of pure-Rust libraries (DEC-6579) and recorded by name in the engine's DEC-6988; the one piece of native code under them is `ring`, already in the tree under rustls. **Decided 6 December 2026, not yet built:** `ring` is replaced throughout by `aws-lc-rs` (ISC AND (Apache-2.0 OR ISC)) and `aws-lc-sys` (ISC, Apache-2.0, MIT, BSD-3-Clause, and Apache-2.0 OR ISC OR MIT, OR MIT-0: every part permitted), approved by name by the owner in DEC-7820 for post-quantum TLS and signatures; quinn-proto then takes `rustls-aws-lc-rs` (TODO-7821, `post-quantum.md`). The engine's own `neoteletext-http3` (MIT, no dependency) reads and writes the HTTP/3 on it.

The viewer key file's sealing key (`viewer-keys.bin`, neoteletext-common's `docs/viewer-state.md` VS-108), and the old cookie file's key it deletes once (VS-603), are kept since 22 November 2026 by the browser's own `native/secret-store`, which calls the platform's store itself (DEC-7168): Security.framework on macOS, `windows-sys`'s Credential Manager calls on Windows, and on Linux the Secret Service over the browser's own D-Bus client (`native/dbus`). It replaced `keyring` 4.2.0 (decision 62), which brought `security-framework`, the Secret Service over `zbus` and RustCrypto's ciphers; no library is added. The broker alone calls it.

**The script engine's C and JavaScript** (neoteletext-common's DEC-7246, DEC-7256 and DEC-7261), compiled into the script host's module `native/script/qjs/nt-quickjs.wasm` and its prelude, and run in the `wasmi` interpreter in the confined script host for every channel's script. None is a Cargo dependency, so neither `cargo deny` nor RustSec sees it; each is pinned by SHA-256 and watched for security releases by hand (the security review of 3 December 2026, finding P02-4, rdm TODO-7277 item 4):
- **quickjs-ng 0.18.0** (MIT), the JavaScript engine, `https://github.com/quickjs-ng/quickjs`, tag `v0.18.0`: pinned by its archive's SHA-256 in `native/script/qjs/build.sh`; its licence in `native/script/qjs/licenses/`. Security fixes are published in its releases (`https://github.com/quickjs-ng/quickjs/releases`) and its advisories (`https://github.com/quickjs-ng/quickjs/security/advisories`).
- **wasi-libc** at tag `wasi-sdk-34` (Apache-2.0 WITH LLVM-exception, Apache-2.0 or MIT, with musl's MIT, dlmalloc's CC0 and cloudlibc's BSD-2-Clause parts), rebuilt from source, and **wasi-sdk 34.0**'s compiler and its compiler-rt builtins (Apache-2.0 WITH LLVM-exception), `https://github.com/WebAssembly/wasi-libc` and `https://github.com/WebAssembly/wasi-sdk`: both pinned by SHA-256 in `build.sh`; fixes are published in wasi-sdk's releases, which carry wasi-libc.
- **web-streams-polyfill 4.5.1** (MIT), the Streams standard in JavaScript, `https://github.com/MattiasBuelens/web-streams-polyfill`: pinned by its package's SHA-256 in `native/script/src/web/streams/fetch.py` and its two files' in `SHA256SUMS` beside it; fixes are published in its releases.

`native/script/qjs/UPSTREAM-CHECK` records the date of the last check of the three projects and the versions checked; the full gate fails when that date is more than 30 days old or names a version other than the one built (`upstream-check.sh` beside it). A security release found is taken by rebuilding the module through `build.sh` from the new pinned archives, with its new SHA-256 and a decision recording the move.

`arboard`, approved on 21 October 2026 for the clipboard (decision 49), uses two crates on Windows only under BSL-1.0, the Boost Software License: `clipboard-win` and `error-code`. It is permissive, OSI-approved and FSF-free, and asks less than MIT: its notice need not be carried in a binary distribution. `native/deny.toml` allows it for those two crates alone.

## 3. What is not acceptable

- **GPL and AGPL code.** Linking it into the browser would put the whole browser under the GPL. CREDITS.md names one GPL project, fullPage.js, for an idea only; no code was taken.
- **LGPL code compiled in or linked statically,** for example a fully static Linux build that includes `libasound`.
- **LGPL libraries bundled with a release** unless the release also carries the LGPL text and offers that library's source. A `.deb` or `.rpm` lists `libasound2` as a dependency instead. An AppImage or Flatpak must leave `libasound` out of the bundle or meet both conditions.
- **File-level copyleft code compiled in** (MPL-2.0, EPL-2.0) without the owner's decision.
- **Licences that are not open source** (Business Source License, Server Side Public License, Commons Clause, non-commercial terms), and **code with no licence.**

## 4. How it is enforced

- `cargo-deny` checks every crate against `native/deny.toml`, and the updater's workspace against `native/tuf/deny.toml`, on every full gate (`scripts/check.sh full`). The allow list is the engine's plus Unicode-3.0.
- Every library is a library choice that needs the owner's approval (requirement 14.3), whatever its licence.
- System libraries are outside cargo-deny's view. A new one is recorded in section 5 before it is used.

## 5. What is in use

Measured on 20 October 2026 from `cargo metadata --all-features` and from the built programs.

- **Crates:** 405 from crates.io in `native/Cargo.lock` and 172 in `native/tuf/Cargo.lock` (3 November 2026, every platform's), all under the licences of section 2, and on Windows `clipboard-win` and `error-code` under BSL-1.0 (section 2). Most are MIT or Apache-2.0. Besides those are the 22 ICU4X crates (Unicode-3.0), which `parley` and `winit` use for text. `tiny-skia` (BSD-3-Clause) and the font readers under winit's Wayland title bar left on 3 November 2026 (DEC-2339). The engine's crates are MIT.
- **The installer and updater's crates** (23 October 2026, decision 74; `cargo deny` in both workspaces): in the browser's workspace `miniz_oxide` (MIT, Zlib or Apache-2.0) and `rustix` (Apache-2.0 WITH LLVM-exception, Apache-2.0 or MIT), named directly; in the updater's own workspace, `native/tuf`, `tough` (MIT or Apache-2.0) and what it brings, among them `tokio` (MIT), `serde_json` (MIT or Apache-2.0), `jiff` (MIT or Unlicense, taken under MIT), `aws-lc-rs` (ISC and Apache-2.0 or ISC) and `aws-lc-sys`, the AWS-LC library built from source (ISC, Apache-2.0, MIT and BSD-3-Clause, every part permitted); and `rcgen` (MIT or Apache-2.0), in the release tool only, for test certificates.
- **The picture converter's crates** (3 November 2026, DEC-2390), in the decoder only, through the engine's `neoteletext-picture`: `image` (MIT or Apache-2.0, approved by the owner in the engine's DEC-2142) and what it brings with PNG, JPEG, GIF, BMP and WebP alone: `png`, `gif`, `image-webp`, `zune-jpeg` and `zune-core` (MIT, Apache-2.0 or Zlib), `moxcms` and `pxfm` (BSD-3-Clause or Apache-2.0), `fdeflate`, `weezl`, `crc32fast`, `flate2` and `bytemuck` (MIT or Apache-2.0, `bytemuck` also Zlib), `color_quant` (MIT), `byteorder-lite` (Unlicense or MIT, taken under MIT), `quick-error` (MIT or Apache-2.0), and a second `miniz_oxide`, 0.8.9 (MIT, Zlib or Apache-2.0); `cargo deny check licenses` passes. The engine's resampler and quantizers follow Pillow's, whose MIT-CMU notice the engine keeps (the engine's `CREDITS.md`, its TODO-2353).
- **Fonts:** Roboto 3.015 and Open Sans 3.003 (SIL OFL 1.1), their provenance in `native/draw-raster/fonts/NOTICE.txt` and their bytes held by the commit gate to `SHA256SUMS` beside them (the security review of 3 December 2026, finding P14-3); Noto Teletext (SIL OFL 1.1), the engine's one font, compiled into the engine's core as data. Font data is not a Cargo dependency, so `cargo deny` does not see it and `native/deny.toml` needs no OFL entry; its licence is shipped beside it as the table above requires.
- **The icon:** the owner's own art (decision 124), `native/icon/neoteletext-icon.png`, and the copies made from it; no third party's work and no licence of another's.
- **Linux system libraries,** linked dynamically and not shipped:
  - glibc (`libc`, `libm`): LGPL-2.1-or-later
  - `libasound`, for sound, linked by the sound helper alone (decision 55): LGPL-2.1-or-later
  - `libgcc_s`: GPL-3.0 with the GCC Runtime Library Exception
  - `libfontconfig`, through `fontique`, to find system fonts, loaded at run time when present (`fontconfig-dlopen`): MIT-style
  - `libfreetype`: the FreeType License, which it offers as an alternative to GPL-2.0
  - `libexpat`: MIT
  - `libpng`: the libpng licence
  - `libz`: Zlib
  - `libbz2`: BSD-style
  - `libbrotli`: MIT

  The Wayland libraries (MIT) are opened at run time by `winit`; no X11 library is built or opened (DEC-7604).
- **Windows:** Windows's own libraries. Microsoft's C runtime is linked into each program from the build tools' static libraries (`libvcruntime`, `libucrt`, `libcmt`; `.cargo/config.toml`), so no program needs `VCRUNTIME140.dll` or the universal C runtime's libraries, and none is shipped; the owner to confirm this use against the build tools' licence terms.
- **macOS:** the system frameworks and libraries (AppKit, Core Audio, `libSystem`, `libiconv` and others), part of macOS and never shipped.
