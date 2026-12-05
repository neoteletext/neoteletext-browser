# NeoTeletext: post-quantum cryptography, security analysis

The design is `post-quantum.md` (DEC-7820, TODO-7821). This analysis follows `security-analysis.md`'s form. It was written on 6 December 2026, before any program moved, and is to be checked against what is built (section 6).

## 1. What changes

NeoTeletext's programs replace ring with aws-lc-rs.
- **TLS:** it gains hybrid post-quantum key exchange (X25519MLKEM768, RFC 10024).
- **Update signatures:** they become a pair, Ed25519 and ML-DSA-87, both required (DEC-7823).

NeoTeletext has not been released, so no viewer is exposed today: the threats below apply from the first release, and the change is made before it.

The change answers a threat that is partly hypothetical and partly undisclosed:
- **Quantum computers:** a future quantum computer would break the elliptic-curve and RSA algorithms in use, so traffic recorded today could be decrypted then.
- **The December 2026 disclosures:** frontier AI companies disclosed discoveries affecting "some cryptographic systems currently in use". The US agencies judge these not an immediate and widespread threat, and have not named the algorithm.

## 2. Threats

| Threat | How | What protects against it, after the change |
|---|---|---|
| **Recorded now, decrypted later** | An adversary records a viewer's TLS traffic to a channel (what was read, posted or sent) and decrypts it once quantum computers or a classical advance allow | Hybrid X25519MLKEM768 key exchange: the session keys depend on both X25519 and ML-KEM-768, so recorded traffic stays secret while either holds. A test in every program proves the handshake really negotiates the hybrid group, since a client can support it and still not choose it. |
| **A forged update** | An adversary who can forge the release key's Ed25519 signature serves a malicious update to every browser released | Update signatures and metadata as a pair, Ed25519 and ML-DSA-87, both required, from the first key ceremony (DEC-7823): a forgery needs both algorithms broken. Doing this before the first ceremony and the first release means no released browser ever trusts an Ed25519-only root that would have to be replaced. **This is the highest-value item:** it is the one key that protects code on every viewer's machine for years. |
| **A downgrade of the key exchange** | An active attacker strips the hybrid group from the handshake so that only X25519 is negotiated | TLS 1.3 signs the whole handshake transcript, so a removed group is detected; the client offers X25519MLKEM768 first. A server that does not support it negotiates classically, which is no worse than today. |
| **A forged viewer-state proof** | An adversary able to forge Ed25519 impersonates a returning viewer to a channel | Low value (a channel's memory of a viewer), and the proofs leave with the push protocol at the cutover. If kept, ML-DSA. |
| **Keystrokes from the phone keyboard recorded and decrypted later** | An adversary records a pairing's traffic and later breaks P-256 | The keystrokes are short-lived and seldom secret beyond their moment, but a password typed through the phone would be exposed. Hybrid key agreement (an ML-KEM-768 secret mixed into the PIN pairing's keys beside SPAKE2) comes with qrkeyboard's protocol change, which the owner asked for on 6 December 2026. Until it ships, the risk is recorded here. |
| **A flaw in the new library** | aws-lc-rs and AWS-LC are a larger body of C and assembly than ring, reached by network input in the fetcher | The fetcher already runs confined (`sandboxing.md`), and the move changes no boundary: TLS parsing was C and assembly in ring too. AWS-LC is FIPS-validated, widely deployed (rustls's default, used by rustup, reqwest and the Mullvad VPN app), and fuzzed by its maintainers. Versions are pinned exactly and updated through `cargo deny`'s advisories. |
| **A new algorithm's implementation weakness** | A side channel or bug in ML-KEM or ML-DSA code | The hybrid key exchange keeps X25519 as well, so one algorithm's failure does not expose the session. The update signatures' pair does the same for updates. |
| **Two cryptography libraries in one program** | ring kept in beside aws-lc-rs through a dependency's default features, doubling the code that parses untrusted input | Default features off on every crate that wraps rustls, and a gate step that fails when ring is linked (`DEVELOPMENT.md` section 7). |
| **The build pulls a different library than reviewed** | A floating version, or a FIPS build turned on by another crate | Exact version pins, lockfiles reviewed (`DEVELOPMENT.md` section 7), and the `non-fips` feature, which turns any `fips` feature in the graph into a compile error. |

## 3. What does not change

- **The process boundaries:** which process holds which key, and which talks to the network. The trusted core still holds the viewer keys, and a fetcher is given only signatures over bytes the core built.
- **Symmetric encryption and hashes:** AES-256-GCM, ChaCha20-Poly1305, SHA-256 and SHA-384, which the advisory does not touch.
- **Windows and macOS platform signing:** it follows Microsoft's and Apple's certificate authorities.

## 4. Requirements and records

- **DEC-7820:** aws-lc-rs approved, ring replaced, size minimised.
- **TODO-7821:** the move, with its tests and documents.
- **TODO-1404:** the first key ceremony, which the update-signing ruling must precede.
- **TODO-7189 and TODO-7190:** the own update-framework client, whose TLS and signatures move.

## 5. Remaining risk

- **Today:** none to viewers, since nothing is released. Were it released as it stands, the risk would be medium for recorded TLS traffic (exposed if X25519 or P-256 falls) and low for the rest; no update root has been made yet.
- **After the move, at the first release:** low.
  - The hybrid key exchange protects recorded traffic while either algorithm holds.
  - The update roots are post-quantum from their first ceremony.
  - The residual risks are the phone keyboard's pairing until the owner rules, and certificates, which stay classical until public certificate authorities issue post-quantum ones.

## 6. Checked against what was built

To be written as each program moves (TODO-7821): each row of section 2 checked against the code and its tests, with the date.
