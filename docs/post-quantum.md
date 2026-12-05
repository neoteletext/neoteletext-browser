# NeoTeletext: post-quantum cryptography

| | |
|---|---|
| **Asked** | By the owner on 6 December 2026, after the analysis of the NSA's post-quantum advisory: "use the aws lib but research how to get the best out of it in terms of minimising size also research rust projects using it", then a document on post-quantum cryptography in NeoTeletext "with its own security analysis". |
| **Decision** | DEC-7820 (aws-lc-rs in place of ring). The move, program by program, is TODO-7821. |
| **Rules and build notes** | neoteletext-common's `DEVELOPMENT.md`, section 7 ("Cryptography: aws-lc-rs") and sections 13.1 and 13.2. |
| **Measurements** | `tmp/aws-lc-rs-2026-12/FINDINGS.md` (an ignored scratch folder), with its probe program. |
| **Security analysis** | `post-quantum-security.md`. |

NeoTeletext has not been released: no browser is installed anywhere, no release key or update root exists yet, and no viewer's traffic has crossed the network. Every choice here can therefore be made before the first release, with nothing to migrate. This document explains what NeoTeletext uses cryptography for, what the advisory of December 2026 changes, and what each use moves to. The rules are in rdm and `DEVELOPMENT.md`; this document links to them and does not restate them as rules.

## 1. What happened

- **1 December 2026:** the NSA published the cybersecurity advisory "Immediate Actions to Push Toward Post-Quantum" (PP-26-4956).
- **2 December 2026:** the NSA advised owners and vendors of National Security Systems to "immediately accelerate the transition to post-quantum cryptography".
  - Its press release says "Frontier SI companies have engaged with the U.S. government to responsibly disclose recent discoveries that impact the security of some cryptographic systems currently in use".
  - The NSA, CISA and the Office of the National Cyber Director said in a joint statement that, in their current assessment, the advances "do not present an immediate and widespread threat".
- **What is not public:** which algorithm is affected and how the attack works. Sophos's analysis of 4 December 2026 says that claims that a particular algorithm has been broken "go beyond the public evidence".
- **The advisory's six actions:**
  1. Inventory where cryptography is used.
  2. Move TLS to version 1.3 with post-quantum key exchange: the hybrid X25519MLKEM768 of RFC 10024.
  3. Stand up post-quantum certificate authorities and roots of trust.
  4. Re-sign software, firmware and update packages with the new algorithms.
  5. Update products to enable post-quantum cryptography.
  6. Contain what cannot be upgraded.
- **The algorithms it names for inventory and replacement**, as outside the NSA's CNSA suites: DSA; EdDSA, including Ed25519; elliptic curves other than P-384 and P-521, so P-256 and X25519; deprecated Diffie-Hellman groups; and pairing-based cryptography.
- **The post-quantum algorithms it names (CNSA 2.0):** ML-KEM (FIPS 203) for key establishment and ML-DSA (FIPS 204) for signatures, at ML-KEM-1024 and ML-DSA-87 for National Security Systems. AES-256 and SHA-384 or SHA-512 cover the symmetric side.
- **What NeoTeletext takes from this.** NeoTeletext is not a National Security System, and CNSA's parameter sizes are not binding on it.
  - The direction is clear, and it is the one the rest of the industry is taking: hybrid post-quantum key exchange in TLS now, and post-quantum signatures where a key must be trusted for years.
  - The Rust ecosystem followed within days. rustls 0.23.48 (3 December 2026) always prefers X25519MLKEM768 and deprecates its ring provider, which has no post-quantum algorithms. The Rust Foundation recommends every ring user migrate.

## 2. Where NeoTeletext uses cryptography

The inventory the advisory asks for, read from the code on 6 December 2026: the browser at `c9fad0f0`, and the engine at livedevelopment.

| Use | Where | Algorithm today | How long it must stay secret or trusted |
|---|---|---|---|
| TLS to channels, pages, scripts and sounds | The browser's fetcher (`native/fetcher`), through the engine's `neoteletext-transport`; HTTP/3 through quinn-proto | rustls 0.23.46 with ring's provider: X25519 or P-256 key exchange, ECDSA or RSA certificates | What a viewer reads, posts or is sent (guestbooks, polls, remembered preferences) stays private for as long as it matters. Recorded traffic could be decrypted later. |
| TLS to the update host | The updater (`native/update`, `native/tuf`) | rustls with aws-lc-rs on this branch, through `tough`; ring's provider on the branch `own-tuf` (DEC-7188) | Low secrecy: updates are public. Authenticity rests on the signatures, below. |
| **Update signatures (Linux)** | Each release file's detached signature, checked by the launcher (`native/update/src/signature.rs`); made by the release tool (`native/tuf/release`) | **Ed25519** | **Years, from the first release.** The release public key will be built into every browser released. A forged signature would then install code on every viewer's machine. |
| **Update metadata (The Update Framework)** | `native/tuf`: root, targets, snapshot and timestamp roles | **Ed25519** | **Years for the root keys**, which the first key ceremony makes (TODO-1404, not yet held). |
| Windows and macOS platform signing | Authenticode and Apple's code signing | The certificate authorities' algorithms (RSA or ECDSA) | Set by Microsoft and Apple. NeoTeletext follows them. |
| Viewer-state proofs | The trusted core signs a channel's challenge (`native/core/src/viewer_keys.rs`, the engine's `neoteletext_web::viewer_state`) | Ed25519 | Weeks to months: a proof that a returning viewer is the same viewer. This is part of the push protocol, which the cutover to request and response removes (DEC-7246 item 7, DEC-7644). |
| Phone keyboard pairing | The engine's `neoteletext-qrkeyboard`: SPAKE2 with a PIN over P-256, then AES-256-GCM with keys from HKDF and HMAC-SHA-256; TLS to the qrkeyboard.com relay | P-256 (SPAKE2), AES-256-GCM, SHA-256; rustls with ring | Minutes: one pairing's keystrokes. The phone side is qrkeyboard.com's page, using WebCrypto. |
| Subresource integrity | The fetcher checks a page's `integrity` digests (`native/fetcher/src/web/integrity.rs`) | SHA-256, SHA-384, SHA-512 | Hashes are not weakened in the way public-key algorithms are; SHA-256 keeps a large margin. |
| Script randomness | The script host's seeded generator (`native/script/src/random.rs`) | ChaCha20-Poly1305 with HKDF-SHA-256 | Symmetric, and not affected. |
| Digests in tools and tests | The script runner, tests | SHA-256 | Not a security boundary. |
| Server side | The Rust app server, to be retired (rustls with ring, Ed25519 viewer-state checks). The new Python and Node back ends behind Caddy on the IONOS server. | Caddy's TLS (Go). Certificates from the public certificate authority. | Caddy's Go TLS offers X25519MLKEM768 by default in current releases; the deployed version is to be checked at the cutover. Public certificate authorities do not yet issue post-quantum certificates. |

**What is not affected:** symmetric encryption (AES-256, ChaCha20) and hashes (SHA-2). Their margins against quantum search are already large, and the advisory names none of them.

## 3. What each use moves to

The library for all of it is aws-lc-rs (DEC-7820).
- It gives rustls its post-quantum key exchange.
- It provides ML-DSA signatures and ML-KEM directly.
- It is rustls's default provider, maintained by AWS, and FIPS-validated.

ring leaves every program as it moves (TODO-7821). The configuration that keeps its size down is in `DEVELOPMENT.md` section 13.1. Measured on x86_64 Linux, it costs about 0.44 MB per program over ring, where the library's defaults would cost 2.2 MB.

| Use | Moves to | Order | Waiting on |
|---|---|---|---|
| TLS in the fetcher, transport and HTTP/3 | rustls 0.23.48 on aws-lc-rs, X25519MLKEM768 preferred, with a test that the handshake negotiates it | First: the engine's transport, then the browser's pin | Nothing |
| TLS in the updater | The same | With the updater's move | The `own-tuf` branch (TODO-7189, TODO-7190) |
| **Update signatures and update metadata** | **Ed25519 and ML-DSA-87 together, both required, from the first key ceremony (DEC-7823)** | **Before the first key ceremony (TODO-1404) and the first release.** Nothing is released, so the first roots can be post-quantum from the start; roots made with Ed25519 alone would later have to be replaced in every browser released. | Decided (DEC-7823) |
| Viewer-state proofs | Retired with the push protocol at the cutover. If kept, ML-DSA-44 or ML-DSA-65 on aws-lc-rs. | With the cutover | The cutover (DEC-7644) |
| Phone keyboard pairing | Hybrid key agreement (X25519 with ML-KEM-768) inside the pairing, keeping the PIN's SPAKE2 for authentication | With qrkeyboard's protocol change | The owner asked for qrkeyboard to be fixed (6 December 2026). It changes the protocol shared with qrkeyboard.com, whose phone page needs ML-KEM in the phone's browser or in its own code. |
| Server TLS (Caddy) | Confirm X25519MLKEM768 is offered | At the cutover | The deployment (TODO-7667 item 4) |
| Certificates | Post-quantum or hybrid certificates once public certificate authorities issue them | Later | The certificate authorities |

## 4. Decisions taken

1. **Update signing (DEC-7823, 6 December 2026, at the owner's instruction "you need to make the decision about the crypto question").**
   - Every update signature is a pair, Ed25519 and ML-DSA-87 over the same bytes, and both must verify.
   - The first key ceremony makes both keys of every role from the start.
   - A forgery has to break both algorithms. That guards against the December 2026 discoveries or a quantum computer on the one hand, and a flaw in the young ML-DSA on the other.
   - The cost is 64 bytes beside ML-DSA-87's 4,627, and one more key in the ceremony.
2. **The phone keyboard's pairing:** the owner asked for qrkeyboard to be fixed. PIN pairing gains an ML-KEM-768 exchange mixed into its keys beside SPAKE2, as a protocol version of qrkeyboard, and NeoTeletext's screen side follows it.
3. **Viewer-state proofs (DEC-7823 item 3):** they retire with the push protocol at the cutover. If any form of them survives, it uses ML-DSA-87 alone.

## 5. Size and build

Each program that moves takes the size build and the feature rules of `DEVELOPMENT.md` sections 7 and 13.1. Measured costs over ring, per program:
- about +0.44 MB on x86_64 Linux with the browser's release profile;
- +0.2 MB (armv7) to +0.5 MB (aarch64) at the smallest profile.

What each target needs to build aws-lc-sys, and the build issues met so far, are in section 13.1 and 13.2 of that document:
- a C compiler;
- the cross C library headers on chunko;
- NASM on Windows;
- clang-cl on Arm Windows.

## 6. How it is checked

- **Every TLS client and server** has a test that the handshake negotiates X25519MLKEM768 against a local peer. rustup shipped for months with post-quantum support present but never chosen, and rustls 0.23.46 was measured negotiating plain X25519 without the preference.
- **Each workspace's gate fails if ring is linked** (`cargo tree -i ring`).
- **The update tools' tests** sign and verify with the algorithms the owner rules for, and refuse a release whose signatures do not all verify.
- **This document's section 2 is revised** whenever a cryptographic use is added or changed, so the inventory stays true.
