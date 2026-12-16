# NeoTeletext: settings, the home page, the developer console and proxies

| | |
|---|---|
| **Status** | Adopted 21 October 2026 on the owner's instruction to design, specify, number the requirements of and build each of these (decision 51). Requirements: section 19 of the requirements in rdm, with requirements 11.2, 12.6 and 12.7 amended. Security: [`settings-home-console-proxy-security.md`](settings-home-console-proxy-security.md). Section 7 lists what building changed. |
| **Engine** | Proxy encoding and the agent's report of each exchange are the engine's (its decision E.102, REQ-WEB-032 and REQ-WEB-033), so `neottx` has them too. |

## 1. Settings

The browser keeps a few settings between runs, and the bookmarks with them. The trusted core owns them; the interface only shows them and asks for changes (requirements 3.6 and 12.6).

### 1.1 What is kept

| Setting | Values | Default | Where it is changed |
|---|---|---|---|
| Home | An address, or `neoteletext:home` | `https://app.neottx.com/home/`, the home channel | The settings panel; "Use this page" |
| Sound | On or off | On | The settings panel |
| Volume | 0 to 100 | 100 | The settings panel |
| Proxy | None, an HTTP proxy or a SOCKS5 proxy, with its host and port | None | The settings panel (a security setting) |
| Bookmarks | Up to 1 000 addresses | None | The star in the strip |
| 4:3 aspect correction (REQ-737) | On or off | Off | The View menu and the menu button's menu |
| Mouse wheel (REQ-6351) | Normal or inverted, for a wheel that moves in notches | Normal | The settings panel |
| ReGIS and NAPLPS pictures (REQ-6363) | Contain (an open picture page laid out in the picture's shape with its rows 0 and 24, filling the page area, layout H2 of DEC-7716 item 11) or contain to teletext (the 960 by 540 picture in the teletext page's band, 270 lines from line 115) | Contain | The settings panel |

Nothing else is kept: no history, no cookies (the engine keeps cookies only for the life of a fetcher, its REQ-SEC-013), no window position. *Amended 22 October 2026:* history and bookmarks are kept (decision 57), and the window and its tabs as the session (decision 59), each in a file of its own (`history-and-bookmarks.md`).
- *Amended 22 and 23 October 2026:* persistent cookies are kept, sealed (decision 62); `settings.txt` also keeps the bookmarks bar (`bar`), restoring the session (`restore`), checking for updates (`updates`), the cookie policy and blocked channels (`cookies`, `cookie-block`), and the remote control's place (`remote`); the bookmarks are in `bookmarks.txt` (decision 57).
- *Amended 20 November 2026:* cookies removed (DEC-6471, 18 November 2026): no cookie is kept, and `settings.txt` has no cookie policy or block list. In their place it keeps whether channels may ask to know the viewer (`viewer-state`) and the channels blocked from it (`viewer-state-block`); the keys of channels the viewer chose to be remembered by are kept, sealed, in `viewer-keys.bin` (neoteletext-common's `docs/viewer-state.md` VS-108, VS-112).

### 1.2 The file

One text file, `settings.txt`, in the platform's place for an application's settings:

- macOS: `~/Library/Application Support/NeoTeletext/`
- Windows: `%APPDATA%\NeoTeletext\`
- Linux and other Unix systems: `$XDG_CONFIG_HOME/neoteletext/`, or `~/.config/neoteletext/` when that is not set.

Each line is a name, one space, and a value: `home neoteletext:home`, `sound on`, `volume 80`, `proxy socks5 127.0.0.1 1080`, `aspect on`, `bookmark https://news.example/teletext/`. The first line is `neoteletext-settings 1`, the format's version. The file is at most 256 KB and a line at most its name, a space and a value of 2 048 bytes, the longest address; a value is checked as the setting's own rule says (an address by the trusted core's address rules of requirement 11.3, a number within its range). A line that breaks a rule, or a name not known, is dropped and written to the log; the rest stand. The file is written whole to a temporary file beside it and renamed over it, so a crash never leaves half a file.

### 1.3 The settings panel

A panel of the trusted strip (requirement 11.1), opened by a gear button at the right of the strip, by Command-comma on macOS and by Control-comma elsewhere, and closed by Escape or the button again. It is drawn by the interface from the trusted core's settings view, in the strip's own colours, over the page area as the phone keyboard's panel is; no page can draw it or send it input, and its input reaches the trusted core as strip input. It holds:

- **Home:** the address, a field that takes an address on Enter, and "Use this page", which takes the open channel's address.
- **Sound:** a switch, and the volume with minus and plus buttons in steps of 10.
- **Proxy:** None, HTTP or SOCKS5, and a host and port field.
- **Local network:** a line saying that only `--allow-local-ips`, given when the browser starts, reaches this computer or the local network. No setting does (the browser's DEC-7466 item 2): a compromised interface can change any setting the panel offers, so none of them may open the local network. A settings file from before, holding `allow-local` lines, is read without error; the lines are ignored, and the log says so once.

The trusted core checks every change; a refused one is said in the panel ("Not an address on this computer or the local network"), and nothing is kept. The interface receives the security settings only as the cleaned text the panel shows, as it receives the strip's "Not secure": it acts on none of them, and a change it asks for is checked by the trusted core as any strip input is (requirement 3.6, amended by decision 51).

## 2. The home page

### 2.1 The Home button

A Home button, a house, sits in the strip after Forward (requirement 11.2). It, Command-Shift-H on macOS and Alt-Home elsewhere open the home address in the active tab, as a navigation the user starts (requirement 8.2). A new tab opens the home address.

### 2.2 The start page

The default home is the home channel, `https://app.neottx.com/home/`: what a new browser opens and a new tab shows, with links to every channel and how to use and host NeoTeletext (neoteletext-common's DEC-1652). `neoteletext:home` is a channel the trusted core serves itself as teletext, with no network: its pages are TTI the trusted core writes and gives to a decoder as a channel's pages. It stays the page of a private tab, and of a home that cannot be opened, and any `home` line a user's settings file holds is kept. When nothing answers for the home address, as on a computer with no network or when the home channel's server is down, the start page opens in its place in the tab in front, with the home address behind it so that Back or Home tries again; a home that answered with a refusal is said in the tab as any channel's is (DEC-2364, 3 November 2026).

**Where the bookmarks are reached.** Since the start page is no longer the first page, a viewer meets their bookmarks in the strip: the star, the Bookmarks bar, the bookmarks menu, the manager and the address field's suggestions (`history-and-bookmarks.md`), and on the start page whenever it is shown, typed as `neoteletext:home` or opened in its place as above. A channel cannot link to the start page: a page's link target names only a page, a service or an `https` or `http` address (requirement 17.12), so the home channel does not link to it, and the start page stays the browser's own.

- **Page 100**, NeoTeletext: how to open a channel ("Type a channel's address above"), the keys, and the bookmarks, each with a page number from 201: `201 news.example/teletext`.
- **Pages 201 to 299**: one a bookmark, which says where it leads and opens it.

Choosing a bookmark, by its number or by clicking it, opens it in the tab as the user's own navigation: the start page is the browser's, so its links are not a page's. Its text is built from the bookmarks' addresses, cleaned as every address is (requirement 11.5). Any other `neoteletext:` address is refused.

## 3. The developer console

### 3.1 What it shows

A panel docked at the bottom of the window (requirement 12.7), opened by Command-Option-I on macOS and Control-Shift-I elsewhere, for the active tab's channel, with tabs:

- **Network:** each exchange the fetcher made, newest last: the time, the method, the address, the status, the bytes received and how long it took; and the push connection's events: connected, each message's kind and size, lost and why.
- **Packets:** each packet received on the tab, newest last: the time, where it came from (fetched or pushed), its magazine and row, the page number of a header, and its 40 data bytes as text and as hexadecimal.
- **Pages:** the pages the channel's decoder holds, with their titles and when each last changed.
- **Log** (decision 70; until then **Notices**): the browser's log as a web browser's console shows one: each line with its level, error, warning or information, in red, yellow or white, and the process it came from (`fetcher: ...`, `decoder: ...`); the channel's refusals, warnings and protocol errors, and the browser's own lines, about no one channel, shown in every channel's Log: how each process was confined, what was dropped reading the settings, history, bookmarks and session, why remembered viewer keys are unavailable, a helper that stopped. Buttons show or hide each level; a search keeps the lines holding its text. A channel's own lines, a TTI page's `LG` lines (the engine's REQ-INP-026, E.109), join it since the re-pin at `00c90ea`, marked as the channel's (`FromDecoder::ChannelLog`).
- *Removed 18 November 2026 with cookies (DEC-6471):* the **Cookies** tab of decision 63. What channels know of the viewer is shown in the settings panel's "Channels that know you" (VS-112).

Each of the first four tabs keeps its newest 1 000 entries a channel. The panel can pause, which stops it scrolling, and clear. It never shows a viewer key, a form's values, a key typed into a page or the pairing secret: the interface never receives those (requirement 3.6).

### 3.2 Where it comes from

- The **fetcher** reports each exchange (the engine's REQ-WEB-033) and each push event to the trusted core.
- The **trusted core** already passes every byte the fetcher received to the decoder; it reads each 42-byte packet's address with the engine's Hamming decoder as it goes, and keeps the packet entries.
- The **decoder** already reports the pages it holds.
- The trusted core keeps each tab's entries and sends the open tab's to the interface while the console is open, as text it has cleaned, at most 200 entries a message.

Everything shown is the channel's own data, shown as text, never interpreted.

### 3.3 The Source tab

DEC-8160 adopted it on 14 December 2026, with requirements 19.8.1 to 19.8.7 (REQ-8161 to REQ-8167); its security analysis is `view-source-security.md`. A sixth tab, **Source**, shows the open page of the active tab as its source. **View Page Source** opens the console on it: Control-U (Control-Shift-U also works) away from macOS, Option-Command-U on macOS (Command-U also works), the menu bar's View menu and the browser menu's own list (REQ-8162). The tab reads from the top, as a file does, and the wheel scrolls it. Each line is drawn in its kind's colour, which the browser sets where the line is made and no text of the channel's can choose: headings grey; orange for the browser's notes of what is missing, withheld or cut (a page the decoder does not hold, text withheld, a picture's start no longer held, the source cut at its bound); white for every other line, the facts of the page and its scripts and the source itself.

What it shows, in order:
1. **The page.** Its number and sub-page, whether it arrived as a TTI page file or as packets, and whether concealed text is shown.
2. **Rows**, one a line: the row's number, then its 40 cells, each spacing attribute as a named marker (`[RED]`, `[MOSAIC YELLOW]`, `[DOUBLE HEIGHT]`, `[CONCEAL]`, `[HOLD]` …, found by the engine's constants, REQ-8163) and every other cell as the character the page area draws there. Row 0's first eight columns, the header's address and control bits, are blank; a row the page area does not show (row 25, or a row under a row of double height) is marked "(not displayed)".
3. **TTI**, for a page that came in a page file: the lines the engine's TTI writer writes for it.
4. **Packets**, as the engine encodes the page, each as the Packets tab shows one: magazine, row, a header's page number, the data bytes as text and in hexadecimal.
5. **Picture**, for a page with a ReGIS or NAPLPS picture: the stream kept for drawing it again, a ReGIS command or macrograph definition a line, as the ReGIS renderer's reader finds them; a NAPLPS instruction (its code's column and row, `opcode 2/4`, and its bytes) or run of text a line, as the NAPLPS renderer's validator reads them.
6. **Scripts**: the channel's script and the page's, each with where it came from (`channel.ttx`'s channel script, `channel.ttx`'s page scripts, or the page file's own `JS` or `SCRIPT_REF` line), its address, its size, and its text read-only with its lines numbered as the script host numbers them, so that a line the Log tab's error names is the line numbered so here (REQ-8165). A script named for the page that has not arrived is noted.
7. **The channel file**: `channel.ttx` as the engine's descriptor reader read it, a member a line (REQ-8166).

**Concealed text** is shown only while the viewer has revealed the page: the decoder's own view of the page is the reference (REQ-8164). Otherwise every form, the rows, the TTI and the packets, is made from a copy of the sub-page with every concealed character blanked and every row the page area does not show emptied, checked again before it is used; a page whose copy fails the check gives none of the three, and says its text was withheld. A script's text is shown whole: the rule protects what a page marks concealed, not a program's data.

**Characters a reader could not see** (a control, a bidirectional override, a zero-width space) are written as visible escapes, `\x1B` and `\u{202E}`, and a backslash doubled, so that what is there shows where it is; a tab is spaces to the next multiple of four columns.

**How it travels.** While the tab is shown, the interface tells the trusted core so (`ViewSource`). The trusted core asks the decoder of the active tab's channel for the open page's source (`ToDecoder::Source`, with a generation it raises at each request), at most once a second, again when the page arrives or changes, and again when another page or view is opened; one request is in flight at a time, and an answer not come in five seconds is given up. The decoder writes the source then, from what it holds, in parts of at most 128 lines (`FromDecoder::Source`), the last marked. The trusted core takes only the parts of the generation it asked for, cleans each line, counts lines and bytes, cuts the source at 65 536 lines or 4 MiB with a note, adds the channel file's lines it holds from the fetcher (`FromFetcher::ChannelFile`, at most 64 lines), and sends the interface the lines (`ToInterface::Source`), replacing the tab's on the first part. It keeps nothing of a source.

#### What building changed

Built on 14 December 2026 (DEC-8160's build decision records these):
1. **No inline scripts.** The proposal listed a script's origin as the channel file, the page file's own line, or inline. The browser has no inline scripts: a page file names a script by `JS` or `SCRIPT_REF`, and `channel.ttx` names the channel's script and a table of page scripts, so those three are the origins shown.
2. **Line numbers follow QuickJS.** QuickJS ends a script's line at a line feed, a carriage return and line feed together, or a carriage return alone, so the Source tab does too; the proposal said line feeds alone. A test runs a script in the script host that throws on its third line, with each ending, and checks the error names line 3.
3. **Picture lines are bounded as they are made.** A run of picture bytes with no command in it is broken every 512 bytes, so that no line is built longer than a line may be, then cut.
4. **The fuzz target checks the bounds;** the concealment rule is checked by the decoder's unit tests, which compose the page.

## 4. Proxies

### 4.1 What is supported

- **HTTP proxies,** by `CONNECT` (RFC 9110 section 9.3.6): every connection, plain or TLS, is a tunnel through the proxy, so TLS stays end to end and the proxy sees only the address and port asked for (`CONNECT 203.0.113.7:443`).
- **SOCKS5 proxies** (RFC 1928), with no authentication, asked for the checked address (address types 1 and 4), never a name (DEC-637 version 4).

Proxies that need credentials are not supported: the browser would have to hold a password. Proxy settings of the operating system are not read; the proxy is the browser's own setting.

### 4.2 What goes through it

Every connection the fetcher makes: descriptors, contents files, pages, push, and every request of a channel's scripts through the web client. The phone keyboard's relay connections, the updater's, and `neottx`'s, go through the same encoding (`neottx --proxy`), each asking the proxy for a checked address.

### 4.3 The local network

A proxy is no exception to the local-network rule (requirement 5.10, the engine's REQ-SEC-006, the browser's DEC-7466 and DEC-637 version 4). The browser judges the host before any lookup, as for a direct connection: a local name (`localhost`, a name of one label, names under `.local`, `.internal`, `.home.arpa` and the others of DEC-7467) is refused unless `--allow-local-ips` was given, and a name read as a number is refused always. It then resolves the name itself, through the system resolver, judges every address of the answer by the one rule, refuses the whole answer if any address is refused, refuses the whole answer for `localhost` or a name under `.localhost` unless every address of it is a loopback address (127.0.0.0/8 or `::1`), since the browser takes such a name for this computer by its name alone (the engine's `judge_answer`; finding P09-2 of the security review of 3 December 2026), and asks the proxy for the first checked address, never the name; the name is kept for TLS's server name, the certificate and `Host`. This tells the system resolver the names a page asks for, which a proxy set for privacy would otherwise have kept from it; DEC-637 version 4 chose the local network's safety over that.

The proxy's own name is resolved when the proxy is set and when the browser starts, by the broker at the trusted core's request, since the core has no network (DEC-7469), and by the same resolution the broker's own proxy connections use, so the address shown is the first they try; the panel shows the address beside the proxy's kinds ("at 203.0.113.9:3128", "resolving", or "does not resolve" with the resolver's reason), and every process started after it resolved is given the proxy by that address. That one address and port are reached as the proxy, whatever `--allow-local-ips` says, and for the proxy's connections alone: asked for as a destination, through the proxy, they are judged as any address is, so a proxy on this computer is no way to this computer without the flag. The gateway of each process (`native/fetcher/src/gateway.rs`) does all of this, in front of its connect step (DEC-7470).

On Windows a fetcher runs in an AppContainer, which Windows' loopback isolation keeps from connecting to this computer's own addresses itself. It needs no exemption from it: the broker, which is in no container, makes every connection for it and hands it the connected socket (DEC-7502), so `--allow-local-ips` alone lets it reach a channel on this computer, as on macOS and Linux. Until 16 December 2026 the browser told the user to have an administrator run `CheckNetIsolation.exe LoopbackExempt -a -p=<SID>` (decision 78, TODO-1251), in the panel and in the strip; that was withdrawn by DEC-8365, once the fetcher's confined tests were shown reaching a server on 127.0.0.1 with no exemption (TODO-8330).

### 4.4 Errors

A proxy that refuses, answers with anything but success, or does not answer within the engine's connection timeout fails that connection, with "The proxy refused the connection to *host*" in the strip's notice; nothing goes direct instead.

## 5. Messages

| Message | From | To | Carries |
|---|---|---|---|
| `Settings` | Trusted core | Interface | The settings view: home, sound, volume, proxy, the last refusal |
| `ChangeSetting` | Interface (strip input) | Trusted core | One change, checked again by the trusted core |
| `Home` | Interface (strip input) | Trusted core | Open the home address |
| `Console(open)` | Interface | Trusted core | Start or stop sending the console |
| `ViewSource(shown)` | Interface | Trusted core | The Source tab shown or not (section 3.3) |
| `Source { generation, page }` | Trusted core | Decoder | Make the open page's source now |
| `Source(part)` | Decoder | Trusted core | Part of the source, untrusted lines |
| `ChannelFile(lines)` | Fetcher | Trusted core | `channel.ttx` as read, untrusted lines |
| `Source(update)` | Trusted core | Interface | The source's lines, cleaned text |
| `ConsoleEntries` | Trusted core | Interface | A tab's new entries, cleaned text |
| `Exchange`, `PushEvent` | Fetcher | Trusted core | One exchange or push event, bounded |

The fetcher takes its proxy as a command-line argument when it is started, as it takes the channel's address: no message changes where it connects (requirement 4.7).

## 6. Requirements

Requirements 19.1 to 19.12 of `requirements.md`.

## 7. What building changed

Built on 21 October 2026. Building changed these:

1. **A line's bound.** A line of 2 048 bytes could not hold the longest address the address rules accept, so such a bookmark would have been dropped at the next start (the test `the_longest_address_is_kept` failed). A line is now at most its name, a space and a value of 2 048 bytes; requirement 19.2 is amended.
2. **The strip's notice** is a field of the strip's state, text the trusted core writes; it takes the address's place for ten seconds. A proxy's failure reaches the trusted core as `ProxyFailed`, a message that carries nothing, and the trusted core says it in its own words with the channel's host as the strip shows it, so a fetcher cannot write the strip. The fetcher calls any failure on the way to the proxy the proxy's: its name not found, no answer, a refusal.
3. **Push events** are not a message of their own (section 5's `PushEvent`): the trusted core reads them from the fetcher's existing `Pushing` and pushed `Page` messages. The Network tab shows "push: connected", "push: lost" and each pushed message's form and size.
4. **The Pages tab** is a log of each page's arrival, with its title, and of each change, rather than a table of the decoder's store.
5. **The Packets tab** lists the packets a fetcher received as T42, fetched or pushed. A file channel's data and TTI pages are not packets; the trusted core does not read a file channel's bytes, so they are not listed.
6. **The console** docks in the overview's place while it is open. Clear empties the interface's view; the trusted core keeps its own entries.
7. **The settings panel** is centred over the window below the strip, not over the page area, which is too small for it at the smallest window. The gear sits to the left of the mute-all and menu buttons. Volume steps by 10. A proxy's kind, host and port go together with Apply or Enter; None goes at once.
8. **Shortcuts.** The interface core is the same on every platform, so it takes each platform's shortcut everywhere: Home is Command-Shift-H (Control-Shift-H away from macOS) and Alt-Home; the console is Command-Option-I and Command-Shift-I (Control-Shift-I away from macOS). Shortcuts are read from the key without its modifiers, as Option changes the character a key types on macOS.
9. **Local addresses** are allowed only by `--allow-local-ips=LIST` on the command line, read once by the trusted core and given to each fetcher and web client when it starts; no setting allows one (the browser's DEC-7466, which removed the panel's list of 16 addresses and the `--allow-local` switch).
10. **The start page** lists 15 bookmarks on page 100, with a line naming the pages of the rest; pages 201 to 299 hold the first 99 bookmarks, and later ones are kept but have no page. Its page list shows each bookmark's address as the title. It is written when the tab opens it, so a bookmark added while it is shown appears the next time it opens. Characters the English G0 set draws as other symbols (`#`, `[`, `\`, `]`, `^`, `_`, `` ` ``, `{`, `|`, `}`, `~`) show as `?`. The strip names it "NeoTeletext" where a channel shows its padlock or "Not secure". Going back from a bookmark it opened returns to page 100, not to the bookmark's page, which would open it again.
11. **The phone keyboard** process takes `--proxy` when it starts, as the fetcher does.
12. **The view types** of the settings and the console live in the interface core, as the strip's do, and the protocol encodes them.
