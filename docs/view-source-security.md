# NeoTeletext: view source, security analysis

| | |
|---|---|
| **Status** | Written 14 December 2026, before adoption, for the owner's instruction to build a view-source capability ("build the view source tab"). Its findings are applied to the design adopted by DEC-8160 and specified by REQ-8161 to REQ-8167. |
| **Design** | [`settings-home-console-proxy.md`](settings-home-console-proxy.md) section 3.3, the developer console's Source tab, and [`menu-bar.md`](menu-bar.md) section 2, View Page Source. |
| **Method** | That of [`security-analysis.md`](security-analysis.md): what is new, what is protected, who attacks, each boundary crossed, the answers, and the risk that remains, ranked. |

## 1. What is new

A **Source** tab in the developer console shows the open page of the active tab as its source: its rows with the teletext control codes named, the page as TTI lines or as packets in the form it arrived in, its ReGIS or NAPLPS picture as one command a line, the scripts the page runs with where each came from, and the channel's `channel.ttx` as the engine read it. **View → View Page Source** (Control-U; Command-Option-U on macOS) opens the console on that tab.

It adds one output of untrusted input: text made from a channel's page content, its scripts and its channel file, shown in the browser's own panel. It adds no input from outside the browser, no file, no network request and no library. Four messages are new, each between processes that already speak:

| Message | From | To | Carries |
|---|---|---|---|
| `ToCore::ViewSource(bool)` | Interface | Trusted core | Whether the console's Source tab is shown. Nothing else: no page, no channel, no address. |
| `ToDecoder::Source { generation, page }` | Trusted core | The active channel's decoder | Make the source of this page, as the decoder draws it now. |
| `FromDecoder::Source(SourcePart)` | Decoder | Trusted core | Lines of that source, untrusted, each bounded, a bounded number a message, the last marked. |
| `FromFetcher::ChannelFile(Vec<String>)` | Fetcher | Trusted core | The channel's `channel.ttx` as the engine's descriptor reader read it, as lines, untrusted, bounded. |
| `ToInterface::Source(SourceUpdate)` | Trusted core | Interface | The lines, cleaned by the trusted core, bounded. |

## 2. What is protected

1. **Concealed text.** A teletext page hides text behind the Conceal attribute (EN 300 706 clause 12.2, and the display attributes of X/26, clause 12.3) until the viewer asks for it with reveal (requirement REQ-892; the engine's REQ-L1-010). Quiz answers and punchlines are concealed (REQ-5358). A view of the page's source that showed them would undo the viewer's choice not to see them yet.
2. **What the console never shows**: a viewer key, a form's values, a key typed into a page, the pairing secret (requirement 19.8, REQ-848, and the separate privacy requirement it names).
3. **The trusted core's rule that page bytes pass unread** (requirement 5.3): the trusted core does not parse teletext, pictures or scripts.
4. **The interface process**, which may receive only cleaned, bounded text and images our encoder made (`security-analysis.md` section 5.5).
5. **The truth of the browser's own panel**: a channel must not be able to make its text look like the browser's own words.
6. **Availability**: neither the interface, the trusted core nor the decoder may be made to hold or do unbounded work by a channel's source.

## 3. Attackers

A channel's author (pages, pictures, scripts, its `channel.ttx`); a network attacker on a plain HTTP channel, who is a channel's author for this purpose; a compromised decoder or fetcher; a compromised interface.

## 4. Boundaries and answers

### 4.1 The channel's content into the decoder's source builder

**Threat.** The source is made from what the channel sent: a stored sub-page, picture bytes, scripts. Malformed content could make the new formatting code fault, loop or allocate without bound.

**Answer.** The source builder reads only what the decoder already holds, after the engine's and the renderers' bounded, fuzzed readers have read it: the engine's stored sub-page (its rows, X/26 triplets, X/27 links and X/28 data), the picture source kept for the sub-page (PAR-34, within `MAX_KEPT_PICTURE_SOURCE_BYTES`), and the scripts held (each at most `MAX_SCRIPT_BYTES`, at most `MAX_SCRIPTS_HELD`). It writes the page with the engine's own writers (its page file, its TTI writer, its packet encoder) and splits a picture into commands with the renderers' own readers (`regis::Reader`; `naplps::Validator::feed_reading`), so it parses nothing a second way. Every line is cut to `MAX_SOURCE_LINE` bytes and the source to `MAX_SOURCE_LINES` lines and `MAX_SOURCE_BYTES` bytes, counted as it is made. The decoder runs confined (no network, no files, its pipes alone), so a fault there is a fault in a process that can reach only its own channel. A fuzz target (`decoder_source`) feeds arbitrary bytes to a decoder and builds the source of every page they gave, with reveal off and on, checking every bound; the concealment rule below is checked by the decoder's unit tests, which compose the page to know which cells are concealed (section 6).

**Finding V1** (applied): the builder must never index or slice untrusted data without a check, and must not panic: the decoder's crate root already denies the panicking lints (DEVELOPMENT.md section 6), so this holds by construction; the fuzz target checks it.

### 4.2 Concealed text

**Threat.** The source of a page shows its bytes, and concealed characters are bytes like any other: a TTI `OL` line, a packet's data bytes and a row's cells hold them. The page's rows drawn with the codes named would show them in plain sight.

**Answer.** The decoder makes the source from the sub-page it draws, and **the viewer's reveal for that page in the decoder is the reference**: the reveal the page area itself draws with, and which lapses when another page is opened (REQ-5358).
- With reveal **on**, the source is the stored sub-page as it is.
- With reveal **off**, the source is made from a copy of the stored sub-page in which **every character that a concealed cell would show is blanked**: a Level 1 code at or above the space under a concealed cell becomes a space, and an enhancement triplet whose character lands in a concealed cell is written as a space. The concealed cells are found from the decoder's own composed page, the grid the page area is drawn from, at every level, as the snapshot's blanking (REQ-6885 item 4) finds them; the spacing attributes stay, so the layout shown does not move. The rows, the TTI lines and the packets are all made from that blanked copy, so no form of the source holds what reveal would show.
- The blanked copy is checked before it is used: composed again, it must show nothing in any concealed cell but a space or an attribute's held mosaic. A page that fails the check gives no rows, TTI or packets: its source says that the page's text was withheld because concealed text could not be blanked.
- The header says which: "Concealed text is hidden: the page is not revealed" or "Concealed text is shown: the page is revealed".

**Finding V2** (applied, and a departure from the snapshot's rule): the snapshot's blanking (REQ-6885 item 4) keeps a concealed character when **another cell shows the same glyph**, so that a held mosaic carried past a concealed run is kept. In a source view that rule would leak: a concealed `YES`, on a page that shows a Y, an E and an S anywhere else, would be listed in full in its row. The source view's blanking is strict: every non-blank glyph of a concealed cell is blanked, whatever other cells show; a held mosaic is never lost by this, because a held mosaic is shown in an attribute's cell, whose code is below the space and is never blanked. The snapshot's weaker rule is a finding against REQ-6885 too: a stored snapshot's source can hold the concealed text whose letters the page shows elsewhere, though it is drawn concealed (TODO-8171).

**Finding V3** (recorded, outside this feature): the console's existing **Packets** tab lists every fetched and pushed packet's data bytes as text and hexadecimal, concealed characters included, whatever the reveal, because the trusted core reads only a packet's address and cannot know which cells are concealed. The owner's rule for the Source tab, that concealed text is shown only when the page is revealed, is not yet the Packets tab's rule, nor that of the traffic recording (REQ-6406), which writes the bytes whole by design. TODO-8172 asks for a decision.

**Accepted.** A page's **script** may hold what the page conceals, in its own JavaScript (a quiz's answers, for instance). The Source tab shows a script's text whole, as a web browser's View Source shows a quiz page's JavaScript: the conceal rule protects the text a page marks concealed, which the viewer agreed to see only by reveal; it cannot see into a program's data. The other sub-pages of a page are not shown: the source is of the sub-page drawn alone.

### 4.3 What the console never shows

**Threat.** The source could carry a viewer key, a key typed into a page, a form's values or the pairing secret.

**Answer.** None of them is among the source's inputs. The decoder holds no viewer key or pairing secret (they are the trusted core's, `security-analysis.md` section 9.3). The viewer's keys reach a decoder only as a script's input events, which the source builder never reads; the browser draws nothing of typed keys (the echo was withdrawn, the engine's decision E.134), so typed text appears in a page only as the channel itself drew it, which is page content the page area already shows. The channel file's lines are the engine's descriptor as read, which holds no viewer state; the script's address is the channel's folder and the script's name. This holds by construction: the source builder's inputs are the decoder's stored sub-page, its kept picture stream, its scripts and the fetcher's reading of `channel.ttx`, none of which can hold what the decoder never receives. It was verified by reading the builder's inputs (section 6), not by a test, since no test can feed a decoder something it never receives.

### 4.4 The decoder and the fetcher into the trusted core

**Threat.** A compromised decoder floods the trusted core with source lines unasked, or with huge ones; a compromised fetcher sends a huge channel file.

**Answer.**
- The readers refuse a `SourcePart` with more than `MAX_SOURCE_LINES_PER_MESSAGE` lines, a line over `MAX_SOURCE_LINE` bytes or a kind not known, and a `ChannelFile` with more than `MAX_CHANNEL_FILE_LINES` lines or a line over `MAX_SOURCE_LINE` bytes, as every reader refuses a malformed message (requirement 4.3). The existing fuzz targets `decoder_messages` and `fetcher_messages` read every kind, the new ones included.
- The trusted core takes a `SourcePart` only from the decoder of the active tab's channel, only while the Source tab is shown, only of the generation it last asked for, and only until the part marked last; it counts the lines and bytes it passes on and stops at `MAX_SOURCE_LINES` and `MAX_SOURCE_BYTES`, with one line of its own saying the source was cut. Anything else is dropped unread, so a decoder that answers unasked costs the trusted core one message's reading, which the helper budget of 16 MB (`core/src/budget.rs`, finding F-10) already holds.
- The trusted core keeps nothing of a source: it cleans each line and passes it on. It keeps each channel's file lines, at most `MAX_CHANNEL_FILE_LINES` of at most `MAX_SOURCE_LINE` bytes, replaced when the fetcher sends them again and forgotten with the channel.
- The trusted core still parses no page byte (requirement 5.3): what it relays is text lines, cleaned as text.

**If a decoder is compromised.** It **can** show any text as its own channel's source, which its channel's server could put in its pages anyway; it **cannot** show another channel's source, reach the interface with anything but cleaned bounded text, or make the trusted core hold more than one channel file and one message at a time.

### 4.5 The trusted core into the interface

**Threat.** Text that hides or reorders characters (bidirectional controls, a "Trojan Source" script whose code reads differently from how it runs), deceptive text, or a flood.

**Answer.**
- Every line is cleaned by the trusted core (`protocol::clean`: control and invisible characters removed, combining runs cut, length cut) and the interface's reader refuses text that still holds a hidden character, as for every text it is sent (requirements 4.8 and 11.5).
- **Finding V4** (applied): cleaning alone would drop a script's bidirectional controls silently, so the developer would read the code in its logical order without knowing the file holds controls that reorder it on other screens. The decoder writes every control and invisible character of a script, a TTI line or a ReGIS stream as a visible escape (`\u{202E}`, `\x1B`), so the source shows that it is there and where; the trusted core's cleaning then has nothing to remove from an honest decoder's lines and still removes anything a compromised one sends.
- Text is drawn as text runs; there is no markup.
- At most `MAX_SOURCE_LINES` lines and `MAX_SOURCE_BYTES` bytes reach the interface for one source, in messages of at most `MAX_SOURCE_LINES_PER_MESSAGE`, each within `protocol::MAX_PAYLOAD` (asserted). The interface keeps one source, replaced by the next.

### 4.6 Spoofing the browser's own words

**Threat.** A channel writes a line that looks like the browser's own: a heading, "Concealed text is hidden", or a notice of its own making.

**Answer.** Every line the channel's content fills is prefixed by what it is (a row's number, a script's line number, a packet's address), and the browser's headings and notes are lines of their own kinds, drawn in the heading's and the note's colours, which no text of the channel's can take: the kind is set where the line is made, never read from the text. A compromised decoder can set any kind on its own lines; that gains it only what its channel's server could show on a page. The console is a developer's tool behind a shortcut, whose every other tab already shows a channel's text.

### 4.7 The interface into the trusted core

**Threat.** A compromised interface asks for the source of pages to learn what it may not, or asks so often that it loads the decoder.

**Answer.** `ToCore::ViewSource` carries one flag. The trusted core asks only the active tab's decoder, only for the tab's open page, and asks again only when the page shown, its sub-page or its reveal changes, or the page is updated, and then at most once every `SOURCE_REFRESH_INTERVAL` (one second). A compromised interface **can** see the source of the page it already shows, and, by sending the reveal key it can already send (strip input `?`), the page's concealed text, which it could already see as the page's pixels; it **cannot** name a page, a channel or a tab, reach another channel's decoder, or make the decoder work faster than once a second for updates.

### 4.8 The menu item and its key

View Page Source is a key the interface core already takes, as every menu item is (`menu-bar.md` section 7 item 1, `menu-bar-security.md`): the menu sends the key, and the key opens the console on its Source tab. Control-U and Command-Option-U are not keys a channel is given: the browser's own modifier keeps its keys for the browser while keys go to a page (decision 48). No new message reaches the trusted core from the menu.

## 5. Risks that remain, ranked

1. **The existing Packets tab and the traffic recording show concealed characters** (finding V3; medium likelihood that a viewer sees an answer there, low consequence): outside this feature, recorded for a decision (TODO-8172).
2. **The snapshot store's blanking keeps concealed letters the page shows elsewhere** (finding V2; low, low): recorded against REQ-6885 (TODO-8171).
3. **A compromised decoder shows false source for its own channel** (low, low): what its server could show anyway.
4. **A long script costs a refresh** (low, low): a page updated every second with two scripts of `MAX_SCRIPT_BYTES` each is relayed again each second, about 2 MB a second between three processes, while the Source tab is shown and only then.

## 6. What building changed

Built on 14 December 2026, recorded in DEC-8160's build decision:
1. **The fuzz target checks the bounds, not the concealment rule.** The fuzz target cannot see which cells the composed page conceals; the unit tests `concealed_text_is_not_shown_without_reveal`, `concealed_text_is_shown_when_the_page_is_revealed` and `a_row_under_double_height_is_emptied_without_reveal` (`native/decoder/src/engine/source_tests.rs`) check the rule on pages built for it. The first fails under the snapshot's rule (finding V2), which keeps a concealed letter the page shows elsewhere.
2. **No test of section 4.3.** It said a test would check that typed text and a viewer key never reach the source. The decoder never receives either, so a test could only feed it something it never receives; the property holds by the builder's inputs, read on 14 December 2026.
3. **Every line is bounded as it is made, not only cut.** A picture's run of bytes with no command in it, which the renderers' readers would leave as one line of up to `MAX_KEPT_PICTURE_SOURCE_BYTES`, is broken every `MAX_SOURCE_LINE / 4` bytes, so the builder never makes a line longer than the escaped form of that many bytes before cutting it.
4. **Escapes are written by the decoder for scripts, TTI lines, ReGIS commands and NAPLPS text** (finding V4) as designed; the channel file's lines are the engine descriptor reader's plain text, cleaned by the trusted core like every other line.

