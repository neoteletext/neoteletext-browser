# Sandboxing on every platform

| | |
|---|---|
| **Status** | Built 22 October 2026 on the owner's instruction ("do both"), after the options of 21 October 2026; decision 52 below records it, for the owner to confirm. The sound helper (decision 55) and the trusted core behind a broker (decision 56, section 7) built the same day on the owner's instruction ("DO THIS PROPERLY NOW NOT LATER"). Decision 58, the same day, rescinded decision 52's "degrade and report": every layer is required (section 8). |
| **Requirements** | 3.1 (the processes), 3.3, 3.4, 3.6, 3.7 (each process confined, from "deny everything"), 3.8 (the trusted core confined), 10.12 (where unsafe code may be), 16.6 (silent without a sound device). |
| **Security analysis** | [`sandboxing-security.md`](sandboxing-security.md); [`security-analysis.md`](security-analysis.md) section 13 holds the per-platform summary. |
| **Code** | `native/confine`: `spawn.rs`, `spawn`, the parent's side, and `apply`, a process's own side; `macos.rs`, and the folders `linux/`, `unix/` and `windows/`, a module for each layer or call; `broker.rs` with `broker/`, the broker's wire format, its serving side and the core's end of it; `unix/descriptors.rs`, passing descriptors on macOS and Linux. `native/core/build.rs` (section 7.4). |

## 1. What is wanted

Every helper of the trusted core, on every platform, runs with only what it is for: a decoder with its pipes alone; a fetcher and the phone keyboard with the network and the name resolver; the interface with the window system, fonts, text input, the pasteboard and the Dock, and no network; the sound helper with the sound output alone (decision 55); and the trusted core with its settings folder alone (decision 56); the updater with the update host's one port and its staging folder (decision 73, `installation-and-updates.md` section 8.1). The sandbox must hold, whole, on every machine the browser runs on, and say what it applied; a machine that cannot give it all does not run the browser (decision 58, section 8). Decision 52 had asked instead that it run anywhere without an installer step, root or a recent kernel, with less where it must.

The helpers only ever receive: everything they work on arrives over their pipe from the trusted core, which is why their sandboxes deny and never broker. That is the property that keeps them small. The trusted core is the one process that needs things done for it, starting programs, reading a file channel and opening the web browser, and a broker does those (section 7).

## 2. The options, by platform

**Linux** has four mechanisms a user-level program may use and one of them is on every machine.

| Mechanism | Kernel | On every machine? | Gives |
|---|---|---|---|
| seccomp-bpf | 3.5 (2012) | Yes: every distribution, WSL2, Docker's default profile, Flatpak | Refuses whole classes of system calls |
| Landlock | 5.13 (2021); TCP rules from 6.7 | No: RHEL 8, Ubuntu 20.04, Debian 11 lack it; some builds leave it out | Which directories may be read, and no TCP |
| User and network namespaces | 3.8 | No, and less each year: Ubuntu 24.04 restricts unprivileged user namespaces, Flatpak and containers forbid them | An empty network: nothing to connect to |
| A setuid helper | — | Needs a root-installed binary | Namespaces without unprivileged user namespaces |
| AppArmor or SELinux profiles | — | Root to install, distribution-specific | Strong, not portable |

Chromium and Firefox arrived at the same layering: the syscall filter is mandatory because it never fails on a user's machine; the namespace layer is best effort because it is the one that does. Both allow-list system calls, which each new C library release has broken; the engine's `neottx` deny-lists, which a browser with no maintainer on call needs. Both apply the sandbox before any thread exists, which the engine's module does not.

**Windows** has one model since Vista, which Chromium, Edge, Office and Adobe Reader use: the token is the sandbox. A job object (the helper dies with the core and may start nothing), a restricted token at low integrity (no writes to the user's files or registry), process mitigation policies (DEP, ASLR, CFG, no dynamic code, no child processes, the Win32k filter for a process without a window) and, from Windows 8, an AppContainer with named capabilities (none for the decoder; the internet client for the fetcher). All of it is applied by the parent at process creation, which suits the trusted core, and all of it is in `windows-sys`, already a dependency.

**macOS** was done on 21 October 2026 with `sandbox-exec` profiles from "deny everything"; `security-analysis.md` section 13 records how. macOS refuses a nested `sandbox-exec`, so a confined trusted core cannot start its helpers itself; the broker (section 7) starts them, each under its own profile.

### 2.1 Library or not

Linux is raw system calls either way. With the crates `landlock` (by the Landlock kernel maintainer) and `seccompiler` (the rust-vmm project's filter builder), both already approved in the engine, the browser's own unsafe code on Linux is two `libc` calls. Hand-written, it is a new crate with unsafe system calls and a hand-assembled BPF program, where a mistake kills helpers silently or lets a call through. The crates were chosen. Windows needs no new library, only a third crate permitted unsafe code.

## 3. What was built

One crate, `confine`, so the trusted core keeps no platform code:

- `confine::spawn(Spawn { program, arguments, role, environment, local_network, udp_port, writable })` starts a helper confined as the platform's parent side allows, with its pipes, and an environment of exactly what the core passes (nothing for a decoder or fetcher; the window system's variables for the interface). It returns a `Process` with a `Report` of what confined it.
- `confine::apply(role, writable)` is the first call in each helper's `main`, and in the trusted core's, before any thread: on Linux it applies, in order, no-new-privileges, an empty network namespace for the roles without the network, Landlock with the directories the role may read, and the seccomp deny-list. Since decision 58 each is required: the first that cannot be applied ends the process with its reason, and the parent says so. On macOS and Windows it reports that the broker confined it.
- Each helper prints what confined it, once, at start, and the core prints what it applied; the phone keyboard prints nothing of it, because that process prints one thing only (REQ-INT-137).

The seccomp deny-list: starting programs (`execve`, `execveat`, `fork`, `vfork`, `clone` without `CLONE_THREAD`, `clone3` answered "not implemented" so the C library falls back to `clone`), tracing and reaching into processes (`ptrace`, `process_vm_*`, `kcmp`), mounting and namespaces after our own (`mount`, `umount2`, `pivot_root`, `chroot`, `unshare`, `setns`), kernel interfaces a helper has no use for (`io_uring_*`, `bpf`, `keyctl`, `add_key`, `request_key`, `userfaultfd`, `perf_event_open`, `kexec_*`, `reboot`, `swapon`, `swapoff`, module loading, `acct`, clock and host-name setting, `open_by_handle_at`, `fanotify_init`, and on x86-64 `iopl` and `ioperm`), and sockets: none for a decoder; for a fetcher, the phone keyboard and the updater only `AF_INET`, `AF_INET6` and `AF_NETLINK` with the routing protocol alone (the resolver asks which address families exist), and no `AF_UNIX` since decision 86 (section 9.1); for the interface only `AF_UNIX` (the display and the input method); for the sound helper only `AF_UNIX` (the sound server); for the trusted core none, as for a decoder (its broker's socket is inherited, not made); `listen` and `accept4` for none; and `pidfd_getfd` for every role (decision 86).

Windows: the decoder in a less privileged AppContainer with no capabilities, the fetcher and keyboard in an AppContainer with the internet client capability and, when the user has allowed local addresses, the private network one; every helper in a job object with kill-on-close and a limit of one process, with every mitigation policy above, no child processes, and for the decoder and fetcher the Win32k filter and the UI restrictions (no desktop, clipboard or handles); the interface in an AppContainer of its own with no capabilities, which reaches the desktop and nothing of the network or the user's files (decision 90, section 9.2; until then a restricted token at low integrity, which reached both); the sound helper in an AppContainer with no capabilities (the audio service admits containers); the trusted core in a less privileged AppContainer with the Win32k filter and no capabilities, its settings folder granted to its container (section 7). Only the two pipe handles are inherited. An AppContainer can read only what grants read to `ALL APPLICATION PACKAGES`: an installation under Program Files does, a folder of the user's does not. The installer grants it on `versions\` of the per-user installation (decision 78). Decision 52 started a helper with the restricted token alone when its container failed; since decision 58 it is not started.

## 4. Measured

- **macOS**, 21 October 2026: the four helpers under their profiles; the browser fetches, decodes, draws and opens the sound device; idle costs unchanged.
- **Linux**, 22 October 2026, Ubuntu 26.04 on `foundintelquiet4060` (kernel 7.0, Landlock in the LSM list, unprivileged user namespaces allowed): the crate's probe tests pass (a decoder can open no file, start no program, connect nowhere and write nothing; a fetcher can start no program and write nothing, and has the network); the browser under Xvfb with the terminal channel reports the decoder "network namespace, Landlock, seccomp", the fetcher "Landlock, seccomp", the interface "network namespace, Landlock, seccomp", fetches and draws (47 frames in 20 s). *Since decision 58* a machine without Landlock 5 or user namespaces does not run the browser (section 8.2).
- **Windows**, 22 October 2026, Windows 11 in the virtual machine on `foundintelquiet4060`: the workspace builds and every test passes there; in the logged-in desktop session the browser runs with every layer on: the interface at low integrity in its job with the mitigation policies drew the channel's pages and opened the sound device, the decoder ran in a less privileged AppContainer. Started from an `ssh` session instead (session 0, no window station), the interface fails at `CoInitialize` with "access denied" at low integrity and the sound device is refused at medium: a test of the Windows sandbox must run in the desktop session (a one-off interactive scheduled task does it; `DEVELOPMENT.md` section 12.1). The network role reaches its relay from inside the sandbox: `the_keyboard_reaches_its_relay_confined` (`core/tests/confined_keyboard.rs`, needs the internet) passed in the virtual machine in both sessions, in the AppContainer and, with `NEOTELETEXT_CONFINE_NO_CONTAINER` forcing the fallback, under the restricted token at low integrity (the fallback and the variable were removed by decision 58); and on macOS under the profile.

## 5. Decision 52 (for the owner to confirm)

Decided on 22 October 2026, on the owner's instruction, after the options of 21 October 2026.
1. Every helper is confined on every platform by that platform's own means, from "deny everything", with the layered, degrade-and-report design the two browsers converged on: the one layer every machine has is required (seccomp on Linux; the token and job on Windows; the `sandbox-exec` profile on macOS), the stronger optional layers are applied when the machine allows and reported.
2. On Linux the crates `landlock` and `seccompiler`, with `libc`, as the engine's own `neottx` uses (its decision E.33); the deny-list rather than an allow-list of system calls, so no C library or kernel release can stop a helper from running.
3. On Windows the Win32 calls in `windows-sys`, already a dependency; `confine` is the third crate permitted unsafe code (requirement 10.12 amended), on its Linux and Windows modules only, each block with its reason.
4. A helper confines itself first thing, before any thread, where the platform makes a process confine itself (Linux); the trusted core confines it at its start where the parent does (macOS, Windows).
5. The trusted core on macOS stays unconfined until the App Sandbox at packaging (requirement 3.8); macOS refuses a nested `sandbox-exec`. *Amended by decision 56:* the trusted core is confined on every platform now, behind a broker (section 7).

*Item 1's "the stronger optional layers are applied when the machine allows and reported" rescinded by decision 58* (section 8): every layer is required.

*Reason:* security first (decision 4); a sandbox that depends on user namespaces fails on the machines users have, as Chromium's and Electron's did on Ubuntu 24.04; the crates keep the BPF program, where a mistake hides, with the people who run it in production.

- **Linux, sound and Wayland**, 22 October 2026, on the same host: with the sound server reachable (`XDG_RUNTIME_DIR` set), the confined interface opened the device through PipeWire; under a headless Wayland compositor (`sway`) the browser ran with every helper confined, 47 frames in 18 s, fetch and push connected. The crate's tests there pass (6, with the environment and probe tests).

## 6. What building changed

1. **The user namespace maps the user to themselves.** Unmapped, a process in a new user namespace is "nobody" to every other process, and PipeWire, which checks the peer's credentials, dropped the interface's connection; Wayland and X11 did not care. After `unshare`, the helper writes `deny` to `setgroups` and its own uid and gid to `uid_map` and `gid_map`, as `user_namespaces(7)` allows an unprivileged process to do.
2. **An AppContainer needs the user's profile variables** (`USERPROFILE`, `LOCALAPPDATA`, `APPDATA` and their kin) in the child's environment, or `CreateProcess` fails with "environment option not found"; the core passes them to every Windows helper.
3. **A Windows helper with a window must be started in the desktop session.** From an `ssh` session (session 0, no window station) the interface dies at `CoInitialize` at low integrity; the test runs through an interactive scheduled task.
4. **The interface needs the window manager's service on macOS.** On macOS 15.6 a window made without `com.apple.windowmanager.server` is made and drawn but never put on the screen: the browser showed its icon in the Dock and no window. Found on 23 October 2026 by allowing every service lookup (the window appeared) and reading the sandbox's denials; the interface's profile now allows it, and `profiles_start_from_nothing_and_give_the_network_only_to_fetchers` fails without it. Whether the window is on the screen is not tested automatically: it needs a desktop session.
5. **The interface lists the folders it lies in on macOS.** `AppKit` finds the main bundle by listing the program's folder (in `NeoTeletext.app`, the bundle's, its `Contents` and `MacOS` folders); the profile allowed the program's file alone, so the bundle had no path and "About NeoTeletext" stopped the interface on an assertion in `NSImage` (`mainBundlePath != nil`), installed or built. Found on 25 October 2026 by running a four-line program under the interface's rules: it stopped the same way, and ran with the folders' listings allowed. The profile now allows those listings and the bundle's `Info.plist`, which holds the version the panel shows, and nothing else of the bundle; `the_interface_lists_its_own_folders_for_its_bundle` fails without them. That the panel opens is seen by hand: it needs a desktop session.
6. Found on the way: `rsync` does not see a re-vendored crate, because `cargo vendor` stamps every file with the same date, so the Windows export is sent with `--checksum` and the virtual machine's vendor folder removed before its copy (`DEVELOPMENT.md` section 12.1).

## 7. The broker: the trusted core confined (decision 56)

### 7.1 Why a broker

The trusted core parses what the decoders and the interface send, holds the settings and decides every link, so a flaw in it is the browser's worst case; decision 52 left it unconfined because it starts the helpers, and on macOS a sandboxed process cannot start another under a different profile. The App Sandbox with XPC services was weighed and refused: XPC starts one instance of a service per application, not one decoder per channel, without private API, and a helper the core started itself would inherit the core's sandbox, wider than the decoder's. A broker keeps one process per channel and each helper's own sandbox, on every platform alike.

### 7.2 The shape

`neoteletext`, the program the user starts, is the broker, and the one process not confined. It does nothing but:
1. Start `neoteletext --core` confined, with the user's arguments, an environment of only what the core needs (`confine::environment(Role::Core)`), and one channel to it.
2. Serve the core's requests until the core ends, then end every helper still alive and end as the core did.

The core's requests:

| Request | What the broker does | Bound or rule |
|---|---|---|
| Choose | Starts the chooser for the file dialog (section 7.6), and answers at once | The core names only the kind; the title and buttons are the chooser's; one dialog at a time |
| Openings | Gives the core the reading end of the pipe of what opens from outside | Once |
| Spawn a program | Starts one of the browser's own helpers (`Program`: decoder, fetcher, interface, phone keyboard, sound helper, updater), beside itself, confined by the role that program has; passes the core its two pipes | The core names a program, never a path or a role; at most `MAX_HELPERS` (512) alive; at most `MAX_ARGUMENTS` (64) arguments of at most `MAX_TEXT` (4,096) bytes, which each helper checks as before |
| Kill, wait | Ends or waits for a helper the core started, by the number the broker gave it | Only the broker's own numbers |
| Processor time | Answers the processor time a helper the core started has used, from the operating system's own account of it: on Linux the first figure of `/proc/<pid>/schedstat`; elsewhere it answers that the platform's account is not read yet. For the "Page cost" of a tab's decoder and its tab's mark (REQ-6626 item 1 a), which the core, confined, cannot read, and the decoder's own word cannot be taken for | Only the broker's own numbers; eight bytes back |
| Read | Reads a file channel's bytes by the browser's channel rules (`source.rs`) and returns them | Only a file the broker's own table allows (section 7.6, REQ-1698); then only teletext the engine's `detect` recognises, or an import's bookmarks file by its first line; refused beneath any dot-entry of the home folder, the platform's folders of applications' data and the browser's own folders; opened without following a link and checked by its descriptor; every refusal one sentence (decision 88); at most 64 MB and 4,096 files (`MAX_REPLY`) |
| Open the web | Hands a checked address to the system's browser through `web-opener` | `web-opener`'s checks, as before (requirement 17.9); at most one every two seconds, the core's own interval between hand-offs (decision 88) |
| Local time | Answers the time and the local zone's offset, read by the system's own rules (`history-and-bookmarks.md` section 14 item 1) | No payload |
| Viewer keys' key | Reads the sealing key of the remembered viewer keys' file, `viewer-keys.bin`, from the platform's secret store, or makes it there the first time from the system's random source (neoteletext-common's `docs/viewer-state.md` VS-108); deletes the old cookie file's key once, if it is there (VS-603). It took the place of the cookie key's request, kind 7, removed with cookies (DEC-6471) and never reused | No payload |
| Healthy | Tells the launcher the version is healthy (`installation-and-updates.md` section 3.2) | No payload |
| Update state | Returns the launcher's state file, or refuses when no launcher started the broker | At most 4 KiB, read strictly |

The channel is a local-domain socket pair on macOS and Linux, the core's standard input, which carries each helper's pipes as descriptors (`SCM_RIGHTS`, `confine/src/unix/descriptors.rs`, over the channel of `confine/src/unix/channel.rs`). On Windows it is two pipes, and the broker duplicates the helper's pipe handles into the core's process with `DuplicateHandle` and sends their values. Every message is a kind byte, a length and a payload, read within its bound; a request the broker cannot parse ends the core. The broker's decoders are fuzzed (`broker_requests`, `broker_replies`).

A compromised core gains nothing it did not have: it can start only the browser's helpers, each confined as always; read only teletext a file channel could already name, outside the dot-folders, applications' data and the browser's own folders, and never through a link it made (decision 88); and open only what a link could already open.

### 7.3 The trusted core's confinement

| Platform | How | What the core keeps |
|---|---|---|
| macOS | The broker starts it under a `sandbox-exec` profile from "deny everything": `(deny network*)`, no services looked up, the system reads every process needs | Read and write in its settings folder |
| Linux | It confines itself first thing, before any thread, as the helpers do: no-new-privileges, an empty network namespace, Landlock, the seccomp deny-list with no socket family | Read and write in its settings folder; its inherited socket to the broker |
| Windows | The broker starts it in a less privileged AppContainer (`NeoTeletext.Core`) with no capabilities, in a job with every mitigation policy, no child processes and the Win32k filter; the settings folder is granted to the container's identity before the start. A container that cannot start means no core and no browser (decision 58) | Read and write in its settings folder |

The sound helper (decision 55) runs as its own role: on macOS a profile with the audio services and nothing else; on Linux `AF_UNIX` for the sound server and Landlock's read of the sound devices; on Windows an AppContainer with no capabilities.

### 7.4 What building changed

1. **A process denied Win32k cannot load `shell32.dll`.** On Windows `neoteletext.exe` is both the broker and the core, and the broker opens web pages through `ShellExecuteW`. Imported directly, `shell32.dll` loads `user32.dll` and `gdi32.dll`, whose start fails under the Win32k filter: the core ended before its first line with `STATUS_DLL_INIT_FAILED` (0xC0000142). `core/build.rs` delay-loads `shell32.dll` in that one program, so it loads at the broker's first hand-off and never in the core. `the_trusted_core_starts_confined_and_reaches_its_own_code` (`core/tests/confined_core.rs`) failed with exactly that exit before and passes after, in the virtual machine.
2. **The program folder needs no grant beyond `ALL APPLICATION PACKAGES`.** A less privileged AppContainer does not match that group, but the core and decoder still started and ran with only it granted (measured in the virtual machine, `ALL RESTRICTED APPLICATION PACKAGES` removed): the program's image is opened by the parent that creates the process, and the system's libraries grant both groups. The virtual machine's build script grants `ALL APPLICATION PACKAGES` read on its target folder, so the tests can start confined processes from it.
3. **The interface no longer needs ALSA's library or fontconfig's.** With sound in its own helper and fontconfig loaded at run time (`fontique`'s `fontconfig-dlopen`; the interface draws with its own fonts), `readelf -d` on Linux shows the interface needing only the C library, `libm` and `libgcc_s`; only `neoteletext-sound` needs `libasound.so.2`.

### 7.6 Local files (DEC-1551, REQ-1698)

Until 31 October 2026 the broker read any path that passed decision 88's checks, so a compromised core could ask for any file that looked like teletext (finding F-03). Now it reads a file for the core only when the core's word is not the only word:

- **Granted.** The user chose it in the chooser, or it was read before on one of the two grounds below, and its identity (device and inode, or volume and file index) is still the one recorded, taken from the opened descriptor. The grants are in `grants.txt`, in `<settings>-broker`, a folder beside the settings folder and so out of the one place the core writes, and refused as a place to read a channel from. A file granted from a private window is granted for the run and in no file. A grant unused for 90 days expires, and at most 4,096 are kept (section 11.2).
- **Named to the broker itself:** on its own command line, or handed over by a second start.
- **Declared.** The interface named it, on a channel of its own to the broker, in the last `DECLARED_FOR` (10 seconds): a drop, a file macOS asked the application to open, or a typed `file://` address or path. A home address that is a file works once that file has been opened some other way: nothing declares it when the setting changes.

Every refusal is decision 88's one sentence to the core, and a line of the broker's log with its reason (section 11.3). Decision 88's checks all still apply after this, judged on the file that opened, and a hard-linked file is never read (section 11.1).

**The interface's channel.** The broker gives the interface, and no other process, one more channel: a socket pair on macOS and Linux, its end kept across the start and its number in `NEOTELETEXT_BROKER_CHANNEL`; two pipes on Windows, the handle values in the same variable. The core never sees it. The broker hears it on a thread of its own. Each declaration is taken, then acknowledged, and the interface sends the core its intent only after the acknowledgement, so no read can overtake what allows it, and no timing is involved. A malformed message closes the channel. A message is at most `MAX_FILES_AT_ONCE` (16) paths of at most `MAX_TEXT` bytes, and is fuzzed (`broker_declarations`).

**The chooser.** `neoteletext-chooser` is started by the broker, never the core, once per request, unconfined, because the dialog needs the user's folders: AppKit's `NSOpenPanel` and `NSSavePanel` on macOS and the shell's `IFileOpenDialog` and `IFileSaveDialog` on Windows, called by the browser's own `native/dialog`, and on Linux the desktop portal, reached through the browser's own D-Bus client (`native/dbus`; DEC-7168). It prints one path and ends. On macOS it is a bundle of its own, an agent with no Dock icon, in `Contents/Helpers`, and the interface yields the foreground to it first, which macOS 14 and later require (`yieldActivation`). On Windows and X11 the broker passes the interface's window as a number, which means the same in any process, and the dialog is owned by it; the interface gains no reach, since a window number is not a capability, and a wrong one only loses the owner. Because a dialog can stay open for minutes and the broker's channel answers one request at a time, `Choose` is answered at once and the choice comes later on a pipe from the broker to the core (the `Openings` request gives the core its reading end, once), which is also how what a second start hands over reaches the core. At most one dialog is open at a time. The core names a granted file by its path, and the broker's table decides (DEC-1705): a number would have been looked up by that same path for every restored tab, and adds nothing a compromised core lacks.

**Reduced motion on Linux (DEC-2424).** The interface reaches no session bus (decision 86), so it cannot ask the desktop portal for the viewer's reduced-motion preference (REQ-754). The broker asks the chooser instead, once, on a thread, as it starts: `neoteletext-chooser reduced-motion` reads the portal's Settings (`org.freedesktop.appearance` `reduced-motion`, or GNOME's `org.gnome.desktop.interface` `enable-animations` where the portal lacks that key) and prints `reduced` or nothing. When the core asks for the interface, the broker waits for that answer at most one second and, when motion is reduced, adds `NEOTELETEXT_REDUCED_MOTION=1` to the interface's environment, which no other helper gets and which the broker's own environment never passes on. A change is followed at the next start. On macOS and Windows the interface reads the preference itself, whenever a window gains the focus.

**One instance.** A start that names something to open tries the channel of a browser already running, hands it over and ends. It is a local-domain socket on macOS, in the broker's own folder, which every profile's denial of the network's operations keeps helpers off; on Linux in `XDG_RUNTIME_DIR`, hidden from the two roles allowed local sockets by their private `/run`, and with no such folder there is no channel; on Windows a named pipe with the default access list, which names no `AppContainer`. Whatever arrives is read strictly (`broker_openings`), a file is allowed as if it were on the broker's command line, and a link goes to the core, which checks it again. A start that names nothing runs as it always has.

**Not closed.** A compromised interface alone can declare any path, which is what typing one could already do. A compromised core and interface together are not stopped. Decision 88's checks are what remains then.

### 7.5 Measured, 22 October 2026

- **macOS:** the release browser with the reference channel: the broker started the core under `sandbox-exec`; every helper is the broker's child, under its own profile; typed 700 and Space, the podcast's stream reached the sound helper, which played it (12 peaks in 6 s) and said so, and the tab showed its speaker. A file channel read through the broker drew its pages. `a_tone_plays_through_the_confined_sound_helper` (`sound/tests/confined.rs`, needs an output device) passes.
- **Linux**, `foundintelquiet4060`: under X11 with PipeWire and under a headless `sway`, the core reports "network namespace, Landlock, seccomp" and every helper its own layers, and the pages draw (43 and 46 frames). With `libasound.so.2` and `libfontconfig.so.1` hidden by bind mounts in a private mount namespace, the browser starts and draws (42 frames); the sound helper fails to load and the core says "no sound" and carries on (requirement 16.6). The confined tone test passes through PipeWire (its sink there is the null sink: the host has no sound card).
- **Windows**, the virtual machine: the workspace builds and every test passes; with the program folder granting `ALL APPLICATION PACKAGES` alone, in the desktop session the core runs in its less privileged AppContainer, the decoder in its own, the sound helper in an AppContainer, the interface at low integrity, and the file channel read through the broker draws (17 frames in 15 s). The confined tone test passes in the desktop session.

## 8. Decision 58: every layer required

The owner decided on 22 October 2026: **security is paramount; there can be no weakening or downgrading of security.** It rescinds decision 52's "degrade and report".

### 8.1 What changed

| Platform | Before (decision 52) | Now (decision 58) |
|---|---|---|
| Linux | seccomp required; the network namespace and Landlock applied when the machine allowed, reported when not; Landlock "the best the kernel offers", reported "in part" when the kernel enforced less; an architecture without a filter reported | The network namespace (for every role but the network's), Landlock at version 5 enforced whole, and seccomp each required; the first that cannot be applied ends the process with its reason |
| Windows | When a container could not start, the helper (and from decision 56 the trusted core) started with the restricted token alone; `NEOTELETEXT_CONFINE_NO_CONTAINER` forced that for testing | Every process but the interface runs in its AppContainer or not at all; the variable is gone |
| macOS | The profile required | Unchanged |
| Elsewhere | "Not confined", and run | Refused: no sandbox, no browser |

The report says only what is in force; there is nothing "without" any more.

Building it found one downgrade that had been reported as normal: under X11 the interface's Landlock was enforced only "in part" on a kernel that supports all of it, because the display's authority file, a file, was given a directory's read rights. A file is now given a file's rights only.

### 8.2 What a machine needs now

- **Linux:** kernel 6.10 or later with Landlock enabled (Landlock 5); unprivileged user namespaces allowed for the browser; x86-64, AArch64 or RISC-V 64 (the architectures `seccompiler` writes filters for). Ubuntu from 24.04 restricts unprivileged user namespaces by default (`kernel.apparmor_restrict_unprivileged_userns = 1`) unless an AppArmor profile allows them for the program, as Ubuntu's own `apparmor` package carries for Chrome and Firefox; the test host `foundintelquiet4060` runs with the restriction off (measured: `0`), which is why every run there had its namespaces. On a default Ubuntu 24.04 or later, the browser will not start until such a profile is installed, which needs root (section 8.3). Kernels before 6.10 (Ubuntu 24.04's first kernel is 6.8; Debian 12's 6.1; RHEL 9's 5.14) do not run it.
- **Windows:** the user's profile folders in each process's environment, which the broker passes (`confine::environment`). A program folder that grants containers nothing does not stop a start: measured on 22 October 2026, a decoder started in its less privileged container from the user's temporary folder. Whether every helper then works from such a folder was not run; Program Files grants `ALL APPLICATION PACKAGES` read in any case.
- **macOS:** unchanged.

### 8.3 For the owner

Decision 54 installs per user, with no administrator, on every desktop. On Linux that cannot install the AppArmor profile a default Ubuntu now needs, nor raise an old kernel. The choices are the owner's: a system-wide package on such distributions that installs the profile, or a documented requirement that the user or their administrator allow it. Neither weakens the sandbox. *Decided by decision 77:* a stated requirement, not a system-wide package; every Linux version carries `neoteletext.apparmor`, and `neoteletext --install` prints the two administrator commands that install it.

### 8.4 Tests

- `a_helper_without_its_namespace_does_not_run` (`confine/tests/probe.rs`): a decoder whose `unshare` is refused, as on a distribution that forbids user namespaces, must refuse to run. On the code before, it ran "without a network namespace".
- `a_file_to_read_keeps_landlock_whole`: the interface with a file to read gets every Landlock right enforced. On the code before, "Landlock (in part)".
- `a_helper_whose_container_cannot_be_made_is_not_started` (`confine/src/spawn/tests.rs`, Windows): a decoder whose container cannot be made, without the user's profile folders in its environment, must not start. On the code before, it started with the restricted token alone; and `a_helper_gets_only_the_environment_it_is_given` had been passing that way, without its container, unseen. It is now given a decoder's real environment.
- The probes now run as a program of their own, `confine-probe`, with one thread, as a helper is when it confines itself: a test harness's threads make the kernel refuse a new user namespace, which the code before had silently reported as missing, so its own probe tests had run without the namespace.

### 8.5 For development on a restricted machine

The sandbox's tests start helpers from the build folders, which the release's profile (section 8.3) does not name, so on a machine that restricts user namespaces (Ubuntu from 24.04) the probes of section 8.4 and the confined decoder's tests fail with "cannot make an empty network namespace: setgroups: Permission denied". `scripts/apparmor-development.sh` installs, with `sudo`, one more profile, `/etc/apparmor.d/neoteletext-development`, which allows a user namespace and nothing else to every program under this checkout's `native/target` and `native/fuzz/target` folders and those of its worktrees; `--remove` takes it away. It changes nothing a release carries, and does nothing on a machine without the restriction, such as the test host `foundintelquiet4060`.

## 9. The security review of 24 October 2026

The review of 24 October 2026 (`neoteletext-common/reviews/2026-10-24-security/FIX-PLAN.md`, work package WP-1) found these gaps in the sandboxes; decisions 86 to 100 record what was chosen, while the owner was away, for the owner to confirm. Each fix has a regression test that fails on the code before it.

### 9.1 Linux: no helper reaches the session's sockets (decision 86, finding F-01)

Landlock up to version 6 controls making a named socket, not connecting to one, and the network namespace does not touch path sockets. So every helper allowed `AF_UNIX`, the fetcher, the phone keyboard, the updater, the interface and the sound helper, could `connect` to the session bus at `/run/user/<uid>/bus`, where systemd's `StartTransientUnit` runs any program as the user, unconfined; and to the system bus, `ssh-agent`, `gpg-agent` or a container engine's socket. Measured on `foundintelquiet4060` before the fix: every one of those roles connected to the real session bus and the system bus.

- **The fetcher, the phone keyboard and the updater** lose `AF_UNIX`: their families are `AF_INET`, `AF_INET6` and `AF_NETLINK`, and seccomp refuses a netlink socket of any protocol but routing (`NETLINK_ROUTE`), which the resolver uses to ask the host's address families. glibc's name-service modules that use a local socket (nscd, `nss-resolve`, `mymachines`) fail with EPERM, which glibc takes as "unavailable", and names are resolved by its `dns` module over UDP (to `127.0.0.53` under systemd-resolved).
- **The interface and the sound helper** keep `AF_UNIX` for the display and the sound server, and get a mount namespace, made with the user namespace they already make. Before Landlock, `runtime::private_runtime` makes every mount private, keeps a detached copy (`open_tree`) of each socket the role needs, covers `/run`, `/tmp` and the runtime folder (`XDG_RUNTIME_DIR`, wherever it is) with empty private `tmpfs` folders (64 KiB, 64 entries, mode 0700, no devices, set-user-ID or programs), and mounts each kept socket back where it was (`move_mount`). The interface keeps its Wayland socket (`WAYLAND_DISPLAY`, by default `wayland-0`), its X server's (`/tmp/.X11-unix/X<n>` for `DISPLAY=:n`) and the display's authority file where it lies in a covered folder; the sound helper PipeWire's `pipewire-0` and PulseAudio's `pulse/native` (or `PULSE_SERVER`'s local socket). A path that does not exist is not needed; a mount that fails stops the helper (decision 58). The report gains the layer "private /run and /tmp". The interface also gets an empty `/dev/shm` of its own, a private `tmpfs` (64 entries, mode 0700, no devices, set-user-ID or programs, the kernel's default size, half the machine's memory, which holds only what the interface could take as its own memory), which Landlock lets it write and nothing else sees (DEC-6659 item 24, 19 November 2026): its presenter (`presenter`, softbuffer before DEC-7168) makes there the image it shares with the X server (`MIT-SHM`), whose descriptor, not its name, the X server is handed over its socket. Without it the presenter sent the whole window through the X socket at every frame, 4.6 MB for a window of 1280 by 900, taking 1.8 milliseconds in the median and up to 41 in the timed test (`page-rules.md` RULE-66) against the millisecond RULE-65 gives the interface; with it, 0.01. The probe test `only_the_interface_makes_shared_memory_and_in_its_own_folder` checks that the interface makes shared memory there and no other role can. Abstract sockets were already out of reach in the empty network namespace.
- **`DBUS_SESSION_BUS_ADDRESS`** leaves the interface's environment: nothing in it uses D-Bus.
- **seccomp refuses `pidfd_getfd`** in every role, which copies another process's descriptor.

Not taken: a filtering D-Bus proxy in front of the interface, a dependency for a need that does not exist. Tests (`confine/tests/probe.rs`, Linux): `a_network_helper_reaches_no_local_socket` (the fetcher's and updater's connections to a session bus, a display and a sound server in a runtime folder of the test's own, to the real session bus and to the system bus are refused, an audit netlink socket is refused, a routing one opened, and `localhost` resolves), `the_interface_reaches_its_display_and_no_bus`, `the_sound_helper_reaches_its_server_and_no_bus` (each reaches its own socket in that runtime folder, and finds no bus there or in `/run`), and `no_helper_takes_another_process_descriptor`. All four failed on the code before.

### 9.2 Windows: the interface in an AppContainer (decision 90, finding F-04)

The interface ran under a restricted token at low integrity with no AppContainer. Low integrity denies writes, not reads, and not Winsock, so a compromised interface could read the user's files and send them out, against section 1's "no network". It now runs in an AppContainer of its own, `NeoTeletext.Interface`, with no capabilities, as every other helper does: its job object, mitigation policies and handle list are kept, and Win32k is left on, since it has windows. If the container cannot be made, the interface does not run (decision 58). The restricted token, used by nothing else, is gone (`windows/token.rs`), and every start is `CreateProcessW` with the container's attributes.

Implemented on macOS and checked with Clippy for `x86_64-pc-windows-msvc`. *Run in the virtual machine on 24 October 2026* (`main` at `29f23f4`): the test below passed, and on the code before it, with the test applied, it failed with the interface connecting to loopback and to the internet and reading the file. The window's own checks in its container, listed below, are not yet made. The same run found the crate's tests failing one run in three where no profile existed yet, when helpers started at once raced to make one; making each profile under a lock fixes it, with a test that failed three runs in three without the lock (branch `fix/windows`, not yet merged). The test `the_interface_reaches_no_network_and_no_user_file` (`confine/src/spawn/tests.rs`, Windows) starts this crate's test program as the interface and expects it to fail to connect to a listener of the test's on loopback and to `1.1.1.1:443`, and to fail to read a file in the user's profile folder; under the restricted token it would have connected and read. The owner checks in the virtual machine, in the desktop session: the window opens and draws a teletext page and the strip's text; typing, and an input method's composition (Japanese, for example), work in the address field; copy and paste work in fields; full screen, a change of display scaling and resizing work; the pointer takes its shapes. If the window cannot be made in an AppContainer, the work stops and the owner chooses (decision 90); there is no fallback.

### 9.3 macOS: the fetcher kept off this computer (decision 89, finding F-05)

*Superseded on 23 November 2026 by section 12 (DEC-7469, DEC-7502): the fetcher program now has no network of its own on any platform, and the broker connects for it. The `localhost` rule below remains only in the phone keyboard's profile, until the keyboard moves to the broker too.*

Nothing but the engine's own check inside the fetcher kept a compromised fetcher or phone keyboard off this computer and the local network (requirement 5.10). On macOS the network role's profile now ends with `(deny network-outbound (remote ip "localhost:*"))` unless the browser was started with `--allow-local-ips` (`Spawn::local_network`; the browser's DEC-7466: no setting turns it on); the later rule wins over the profile's allowing of TCP. The profile language names `localhost` but no private ranges, so the local network beyond this computer stays a residual on macOS, and both stay one on Linux, where the rule holds while the fetcher is not compromised. Connecting in the broker and passing the socket to the fetcher is recorded as the planned design (decision 89). Test: `a_fetcher_reaches_this_computer_only_when_allowed` (`confine/src/spawn/tests.rs`, macOS) starts the crate's test program as a fetcher and connects to a listener on `127.0.0.1`: refused without the local network, connected with it; on the code before it connected both times. Measured on 24 October 2026: the browser with the terminal channel on `127.0.0.1`, allowed with `--allow-local` (since DEC-7466, `--allow-local-ips`), drew 55 frames in 20 s, fetch and push connected.


### 9.4 Linux: nothing by the x32 numbers (finding F-21)

x32 shares x86-64's architecture value in the filter's input, and seccompiler checks only that value, so a system call made by its x32 number (the number with `__X32_SYSCALL_BIT`, `0x4000_0000`, set) matched none of the deny-list's rules, and the filter allows what matches none: on a kernel with x32 enabled, `execve`, `bpf`, `io_uring_setup` and the rest would have run by their x32 numbers. On x86-64 a third filter, written by hand as BPF since seccompiler has no such check, refuses every number with that bit set with EPERM. Test: `no_role_calls_by_the_x32_numbers` (`confine/tests/probe.rs`): `getpid` by its x32 number is refused in every role; on the code before it failed with ENOSYS on the host, whose kernel has no x32, and would have run on one that has.

### 9.5 Linux: no typing into the terminal (finding F-22)

A helper started from a terminal shares it as standard error, and `ioctl(2, TIOCSTI, &c)` queues input for the user's shell as if typed; `TIOCLINUX` does the same on a virtual console. Landlock's device rule does not cover a descriptor opened before it, and the kernel refuses `TIOCSTI` itself only with `dev.tty.legacy_tiocsti = 0`, which the upstream default does not set. seccomp now refuses `ioctl` with either request, with EPERM, in every role. Test: `no_role_types_into_its_terminal` (`confine/tests/probe.rs`): the probe makes a pseudo-terminal its controlling terminal before it confines itself, then cannot type into it. On the code before, the host (`legacy_tiocsti = 0`) refused it only by the kernel's own EIO, and with `legacy_tiocsti` set to 1 for the measurement the probe typed into it in every role tried. On Windows, whether a confined helper started from a console can write the console's input was checked by hand in the virtual machine on 24 October 2026 (decision 100 item 1): from an `ssh` session's console every role was refused, but started from `cmd.exe` in the desktop session every role, the less privileged containers too, opened `CONIN$` and wrote 14 key events into the console's input, which the shell reads once the browser ends. That probe was this crate's test program, a console program; the follow-up is built (section 9.10).

### 9.6 Linux: a helper ends with its broker (finding F-34)

The broker ends its helpers when it returns normally; a broker that crashed or was killed left them running, reparented, with no one to end them. Each Linux helper now asks the kernel to kill it when its parent ends (`PR_SET_PDEATHSIG` with `SIGKILL`), set in `apply` after the namespaces, and refuses to run if its parent changed while it did, which means the parent had already ended. The signal is sent when the thread that started the helper ends; the broker starts every helper from its one serving thread. Test: `a_helper_ends_with_its_broker` (`confine/tests/probe.rs`): a probe standing for the broker starts a confined helper and is killed; the helper must end within 5 s. On the code before it lived on. A broker that ended before the helper first read its parent was not seen, since the helper was already reparented by then; since 3 November 2026 (TODO-1278) the process that starts a helper names its own number in `NEOTELETEXT_PARENT_PROCESS`, and the helper refuses to run when its parent is not that one (`a_parent_that_ended_before_the_first_look_is_seen`). The launcher's part of the finding, ending the broker's process group after every broker exit, is built (`a_broker_that_crashes_leaves_no_helper`), and the web opener starts each opener in a process group of its own, so that it never reaches a web browser the opener started.

**Ended by a signal (TODO-2006, 3 November 2026).** On macOS, `kill -TERM` sent to the browser left the trusted core and every helper running with parent process 1, with the fetcher still connected to its channel. Two paths are closed, under DEC-2386:
- *The launcher asked to end.* The launcher starts the broker in a process group of its own, so a signal to the launcher reached the launcher alone, and the broker ran on with everything it started, on every desktop with process groups (reproduced on Linux on 3 November 2026). The launcher now hears `SIGTERM`, `SIGINT` and `SIGHUP` as data (`confine::termination_requests`: the handler writes the signal's number to a pipe a thread reads) and passes `SIGTERM` on to the broker's whole process group, then ends once the broker has, starting no other version. Test: `a_launcher_asked_to_end_ends_its_broker_and_every_helper` (`launcher/tests/launcher.rs`), which failed on the code before with the broker and its helper still running.
- *The broker ended directly.* On Linux every helper, the trusted core among them, is killed with its broker (above). On macOS nothing did that: the core holds the write ends of every helper's pipes, so it is the core that must end. The core now watches its channel to the broker on a thread (`Broker::when_ended`, `poll` asking for reading, which on macOS is what reports the hang-up) and ends when the broker's end closes; each helper then ends as it does whenever the core closes its pipe. Tests: `the_core_hears_its_broker_end_and_nothing_else` (`confine/src/broker/client.rs`) and `the_brokers_end_ends_the_core` (`core/src/trusted_core/run.rs`). On Windows each helper's job, held by the broker, already ends with it.
- *The launcher killed outright.* A `SIGKILL` or a crash of the launcher is heard by no handler, and on macOS on 3 November 2026 it left the broker and all 21 of its processes running with parent process 1. The broker's standard input is now a lifeline: the reading end of a pipe whose writing end the launcher alone holds and never writes to, named by `NEOTELETEXT_LIFELINE=stdin` (`update::layout::when_launcher_gone`). Its end of file, or a broken pipe on Windows, means the launcher has gone, and the broker exits; the core and every helper then end by the path above. Without the variable the broker does not watch, since its standard input is then a terminal or nothing. Test: `a_launcher_killed_outright_leaves_no_broker_or_helper` (`launcher/tests/launcher.rs`), which failed on the code before on Linux and macOS.

Seen on macOS on 3 November 2026 with a debug build laid out, signed ad hoc and installed as `scripts/updates-e2e.sh` does, three files and two channels open (a broker, the core, the interface, the sound helper, the updater, up to eight fetchers and seven decoders): `SIGTERM` to the launcher, `SIGTERM` to the broker, `SIGKILL` to the broker and `SIGKILL` to the launcher each left no process of the browser one second later. What remains: Windows, and a test in the gate with the real core and interface, which needs a display.

### 9.7 macOS: paths as parameters, not in the profile text (finding F-51, decision 97)

Every path a macOS profile names, the program, the writable folder and the interface's font and preference folders under the home folder, was written into the profile's text inside a string literal. A path is the user's and may hold any character; a `"` closing the literal, then `)` and a rule, opens the sandbox. A bundle in a folder named, for example, `x")) (allow default) ;` turned `(allow file-read* file-write* (subpath "x"))` into that rule followed by `(allow default)`, an unconfined profile (verified with `/usr/bin/sandbox-exec`: the crafted folder's profile read a file outside its rules; the parameter form denies it). Each path is now passed to `sandbox-exec` as a `-D NAME=value` parameter and named in the profile as `(param "NAME")`, so no path reaches the profile's text. `sandbox-exec` takes the value as data, whatever it holds. Not taken: refusing a path with a quotation mark or backslash, which would refuse some users' folders (decision 97). Tests (`confine/src/macos.rs`): `a_crafted_path_stays_a_parameter`, and `profiles_start_from_nothing_and_give_the_network_only_to_fetchers` and the updater test now read the program and the writable folder as `(param ...)`.

The trusted core's module comment, which still said the core is not confined, is corrected (finding F-94): the core is confined behind a broker (decision 56).


### 9.8 macOS: the interface and sound helper read only this user's cache (finding F-52)

The interface and the sound helper could read all of `/private/var/folders`, where every application's per-user caches and temporary files live. They are narrowed to this program's own cache and temporary folders, `DARWIN_USER_CACHE_DIR` and `DARWIN_USER_TEMP_DIR` (read from `getconf` in the broker and passed as the parameters `USER_CACHE` and `USER_TEMP`), where the font registry's cache the window system reads lives. Measured on 24 October 2026: the browser drew its pages and played a tone with the narrowed folders (the font cache is under the user cache folder); verified with `/usr/bin/sandbox-exec` that a file under another `/private/var/folders` sub-folder is refused (`Operation not permitted`) while the user's own cache is read. A folder `getconf` cannot give is an error, not a fall back to the whole tree (decision 58). The pasteboard stays, which fields need (decision 84).

The interface still reaches `launchservicesd` (and `lsd.mapdb`): measured, the window does not draw without them (zero frames), so they are kept. The residual is that the interface may be able to open a URL through LaunchServices, a network-equivalent channel; it is recorded here and in `sandboxing-security.md`. A probe of `LSOpenCFURLRef` under the interface's profile, to confirm or rule this out, is left to the owner, since denying the service stops the window.

The interface also reaches `com.apple.coreservices.appleevents` (28 October 2026), the service through which an application receives Apple Events: without it the Dock icon's Quit, which is the quit Apple Event, never arrived and the browser kept running, while the menu bar's Quit, which is not an Apple Event, worked (measured: `NSRunningApplication.terminate` answered no, and yes once the lookup was allowed, and the browser quit). Sending an Apple Event is a separate operation, `appleevent-send`, which the profile's `(deny default)` still denies.

### 9.9 Linux: a helper signals only itself (decision 94, finding F-60)

Every helper runs as the user, in the user's own user namespace or none, so `kill`, `tkill` and `tgkill` reached every process of the user's: a compromised decoder could stop its broker or kill the user's editor. seccomp now lets `kill`, `tgkill`, `rt_sigqueueinfo` and `rt_tgsigqueueinfo` name only the helper's own process, its number read before the filter, since no process can be started after it; `tkill`, `pidfd_open` and `pidfd_send_signal` are refused whole. The kernel floor stays Landlock 5 on Linux 6.10: Landlock 6's signal scoping (Linux 6.12) would do the same, and requiring it is the owner's choice. Test: `a_helper_signals_only_itself` (`confine/tests/probe.rs`): `kill(getppid(), 0)` is refused in every role and a signal the probe raises for itself still reaches its handler; on the code before the parent was signalled.

### 9.10 Windows: no helper types into the console (decision 100 item 1, finding F-22)

Measured in the virtual machine on 24 October 2026, before building, with this crate's test program as each role's helper (a probe kept out of the tree):

| Started | Its console | `CONIN$` | `AttachConsole` to its parent, and to the shell | `AllocConsole` |
|---|---|---|---|---|
| inheriting the parent's console (the code before) | the parent's | opened; in the desktop session's console (`conhost`) 14 key events written into it in every role, in the `ssh` session's pseudo-console refused (5) | refused (5), both | refused (367, a child process) |
| `DETACHED_PROCESS` | none | refused (6) | refused (5), both | refused (367) |
| `CREATE_NO_WINDOW` | its own | not reached: every role failed to start, 0xC0000142, since the console's host process is a child the job and the child-process policy refuse | | |

The browser's own programs are Windows programs, not console ones, and do not attach to a console by themselves: the browser started by a console process (PowerShell, no redirection) had no process with a console (`AttachConsole` to each: 6; to the PowerShell, the control: attached). So the console's input was open to a helper program built as a console program, as the probe was, and is closed now whatever a helper's program is. What a helper of the browser does write to is the broker's standard error, which may lead to a terminal (a console, or a pipe to a terminal emulator, as through `ssh` or a Unix-like shell's window): a terminal's request written there, such as `ESC [6n` for the cursor's place, has the terminal answer into its own input, as if typed.

Built: every helper starts with `DETACHED_PROCESS`, so it has no console and cannot attach to one (`AttachConsole` is refused across the container boundary, measured above); its standard error is a pipe the broker relays to its own standard error (`windows/relay.rs`), a line at a time, at most 4,096 bytes a line, with every control character but the tab removed, so no escape sequence reaches whatever terminal the broker's standard error leads to. A detached helper could not have used an inherited console handle anyway (measured: writes to it fail with 6), so the relay is also what keeps the helpers' reports. A relay is a thread of the broker's with a 64 KiB stack, ending when its helper does. Tests: `a_confined_helper_cannot_type_into_its_console` (`confine/src/windows/tests.rs`) starts a stand-in broker in a console of its own, which starts a typist in each role that tries `CONIN$` and then `AttachConsole` to its parent; on the code before, in the desktop session, 6 key events of each role's 6 reached the console (in the `ssh` session the old code passed, its console refusing the writes); now none, in both sessions, three runs in the desktop session; `lines_go_on_without_their_control_characters` (`confine/src/windows/relay.rs`).

## 10. The shared connection's UDP port (REQ-6981, neoteletext-common's DEC-6979 item 6)

*Superseded on 23 November 2026 by section 12 (REQ-7491): the fetcher's profile holds no UDP rule; the broker binds and connects the UDP socket and hands it over. The spawn request still carries the port, now as what the broker's connector allows that fetcher. Until the engine's `Http3Connection` takes a socket it did not make, a confined fetcher's shared connection cannot start, and its tabs use TCP.*

A channel's tabs share one HTTP/3 connection to its server (DEC-6979), held by the channel's one fetcher process (REQ-6980). HTTP/3 runs over QUIC, and QUIC over UDP, which a fetcher's sandbox did not allow on macOS. The decision asks that the sandbox allow "UDP to the channel's port and nothing else new".

**What is passed.** The trusted core asks the broker for a fetcher with one UDP port, the port of the channel's address, 443 when the address names none (`Broker::spawn_fetcher`; `Reach::udp_port` in `trusted_core/processes.rs`). It passes none when connection sharing is off (REQ-6982), when a proxy is set, since nothing may go direct (requirement 19.10), and when the channel is not served over TLS, which QUIC always is; such a fetcher is started exactly as before, and one with sharing off or a proxy also with `--no-http3`. The request's port follows its local-network flag on the wire, 16 bits, 0 for none. The broker's reader, its writer and its own start each refuse a port for any program but the fetcher (`wire::udp_allowed`), so the phone keyboard, which is confined as a fetcher is, gains nothing. The port is part of what decides which fetcher process serves a tab.

**What each platform's sandbox gained.**

| Platform | Gained | Why |
|---|---|---|
| macOS | Two rules in the fetcher's profile, only when a port is passed: `(allow network-outbound (remote udp "*:<port>"))` and `(allow network-bind (local udp "*:*"))` | The profile allowed outbound TCP to any address and no UDP beyond what `(system-network)` gives the resolver. The port is a number the broker formats, never text of the channel's choosing. The outbound rule comes before `(deny network-outbound (remote ip "localhost:*"))` (section 9.3), and the later rule wins, so this computer stays refused over UDP as over TCP unless the channel may reach the local network. The bind rule is needed because the QUIC connection binds its socket before sending, which the sandbox checks as `network-bind`; the profile language refuses port 0, so it names any local port. No `network-inbound` rule is given, so a bound port receives nothing but the connected server's answers (found and probed on the Mac, 21 November 2026) |
| Linux | Nothing | The fetcher's seccomp filter refuses a socket by its family alone and allows `AF_INET` and `AF_INET6` of any type (`linux/seccomp.rs`, `sockets`), since glibc's resolver asks over UDP (section 9.1); `bind`, `connect`, `sendto` and `recvfrom` are not refused, `listen` and `accept4` are, and a QUIC client uses neither. Landlock handles no network access for the fetcher's role (`linux/landlock.rs`: `AccessNet` is handled for every role but the network one), and the Landlock this crate requires names TCP ports alone. Neither can name a UDP port, so on Linux the port is held by the fetcher's own code and the engine's address check, as its TCP ports are |
| Windows | Nothing | The fetcher's AppContainer has the internet client capability (`windows/container.rs`, `INTERNET_CLIENT_SID`), which covers outbound UDP as outbound TCP; a container cannot be told a port |

**Residual.** On Linux and Windows a compromised fetcher could already send UDP to any public address, and still can; on macOS it now can to one port, and to no other. The local network beyond this computer stays the residual of section 9.3 on every platform.

**Tests.** `a_fetcher_reaches_udp_only_at_the_port_it_is_given` (`confine/src/macos.rs`, macOS): the profile with a port differs from the one without by that rule alone, the rule precedes the refusal of `localhost`, and no other role's profile changes with a port; on the code before, `profile` took no port. `a_request_out_of_bounds_is_refused` and `every_request_and_reply_round_trips` (`confine/src/broker/wire.rs`): a port round trips for a fetcher and is refused for every other program, in the reader and the writer. `a_fetcher_may_share_exactly_when_the_setting_is_on_and_no_proxy_is_set` (`trusted_core/processes.rs`): the port is the channel's own, and none for a plain channel, with sharing off or with a proxy. The hostile-interface watch (`hostile_tests/watch.rs`) holds every helper the core starts to the same rule. Run on 20 November 2026: the macOS test on the Mac from a copy of the crate, with the crate's other unit tests (32 passed); the others on Linux. Not yet run: a confined fetcher's QUIC connection through the new rule on macOS, and anything on Windows.

## 11. File access only where allowed (DEC-7471)

The owner, 23 November 2026, asked what could prevent file system access except where it is allowed, and agreed five measures (DEC-7471 items 1 to 5); item 6 waits for the owner. What each process may read is in sections 3, 7.3 and 9; this section is what holds the rest to it.

### 11.1 The broker opens first and judges what opened (item 2, REQ-3286, REQ-7503)

The broker, the one process not confined, opens every file it reads for the trusted core with no link followed at any step (Linux: `openat2` with `RESOLVE_NO_SYMLINKS` and `RESOLVE_NO_MAGICLINKS`, falling back on a kernel before 5.6 to `O_NOFOLLOW` and the check below; macOS: `O_NOFOLLOW_ANY`; Windows: the reparse-point flag and the check below), in `confine::open_without_links`. It then takes the opened file's own path from the descriptor (`/proc/self/fd`, `fcntl(F_GETPATH)`, `GetFinalPathNameByHandle`), refuses unless it is the canonical path asked for, and judges the grant or declaration, decision 88's refused places and the file's identity on that path and that descriptor (`source::Opened`). A file with a second name (a hard link) is refused on every read, and a file's type and size come from the descriptor, never a look at its path. A folder channel is listed through its own descriptor on Linux, and each file in it is opened and judged by itself.

The race item 2 named (a link swapped into the path between the look and the open) was tested on the code before: a thread swapped a folder of a granted file's path for a link to a dot-folder while the broker read the file 10,000 times, and none of the reads read the refused file (9,977 refused, 23 November 2026), because the old open already compared the descriptor's path with the judged one. The test stays as the guard (`a_link_swapped_into_the_path_while_reading_reads_nothing_nobody_chose`). Two real gaps were closed: a hard link in a chosen folder could bring the broker a file from a dot-folder, and the save of a converted page guarded only the last step of its path. The save now keeps the chosen folder's canonical path and identity when the choice is made, opens that folder again without links at the write, checks it is the same folder in no refused place, and makes the file inside the open folder (`openat2` with `RESOLVE_BENEATH` on Linux, `openat` with `O_NOFOLLOW_ANY` on macOS), refusing a link or a hard link at the name.

### 11.2 Grants are bounded in number and in time (item 5, REQ-7507)

`grants.txt` holds at most `MAX_GRANTS` (4,096) grants, and each records when it was last used to read its file; a grant unused for `GRANT_UNUSED_EXPIRY` (90 days) is dropped when the file is loaded and before every admission, so a file opened once does not stay readable by a compromised core for ever. A file whose grant expired opens again as soon as the viewer gives it again. The file's version is 2; a version 1 file is read with every grant dated at the read, and a file with more grants than the bound is read keeping the newest.

### 11.3 The broker's log of files (item 4, REQ-7506)

Every file or folder the broker reads or writes for the trusted core, and every such request it refuses, is one line of the browser's own log (the broker's standard error): `file access <time> UTC: the trusted core: <use> <path>, <what allowed it, or refused: why>`. The path is the opened file's, or as asked when refused before an open, cut at `MAX_FILE_LOG_PATH_BYTES` (1,024 bytes); nothing of a file's contents is written. At most `MAX_FILE_LOG_RECORDS_PER_WINDOW` (50) lines are written in each `FILE_LOG_WINDOW` (10 seconds); the first line of the next window says how many were not logged.

### 11.4 One gateway, kept by the compiler (item 1, REQ-7504)

`native/clippy.toml` lists, under `disallowed-methods` and `disallowed-types`, every direct way to open, create, read, write, list, rename, link, copy, look at or delete a file or folder: the `std::fs` functions, `File::open`, `create`, `create_new` and `options`, `OpenOptions`, `DirBuilder`, the `Path` methods that touch the file system, the Unix and Windows link functions, `tokio::fs`, and `libc`'s `open`, `openat`, `creat`, `unlink`, `unlinkat`, `rename`, `renameat`, `symlink`, `link`, `opendir`, `mkdir` and `syscall` (through which `openat2` is called). Both lints are denied in every workspace. A `File` already open, such as a pipe, is no file access and is not refused. A site is allowed only by an attribute on its module whose reason begins "file access:", and the commit gate (`check_file_allowances`, `FILE_ALLOWANCES` in `scripts/check.sh`) fails when the files carrying one differ from its list, when a workspace does not deny the two lints, or when any manifest but the fuzz workspaces' turns them off. The fuzz targets are tests, and libFuzzer's own macro writes a file, so the fuzz workspaces allow the two lints in their manifests.

The allowed sites, the audit of every file access in the browser:

| Module (under `native/`) | Why it touches files |
|---|---|
| `confine/src/bin/confine-probe.rs` | The sandbox tests' probe, never shipped |
| `confine/src/instance.rs` | The single-instance channel's socket, replaced where a dead browser left it |
| `confine/src/linux/landlock.rs` | The confinement's own rules: which allowed paths are folders |
| `confine/src/linux/namespace.rs` | The confinement's own setup: the new namespace's identity maps |
| `confine/src/linux/paths.rs` | The confinement's own rules: which allowed paths exist |
| `confine/src/linux/probe.rs` | The sandbox tests' probes, never called by the browser |
| `confine/src/linux/runtime.rs` | The confinement's own setup: a helper's private /run and /tmp |
| `confine/src/linux/scheduling.rs` | The confinement's own reading of this process's scheduling in /proc |
| `confine/src/process.rs` | A helper's processor time, from /proc |
| `confine/src/unix/opening.rs` | The broker's opener of files without links, the one way it opens a file for the core |
| `confine/src/windows/instance.rs` | The single-instance channel's named pipe |
| `core/build.rs` | A build script |
| `core/src/bookmarks/file.rs` | The trusted core's bookmarks file, in its settings folder |
| `core/src/broker.rs` | The broker: its own folders, the saved page it writes where the viewer chose, and its tests |
| `core/src/broker/access.rs` | The broker's table of given files, which resolves what was given |
| `core/src/grants.rs` | The broker's grants file, in its own folder |
| `core/src/history.rs` | The trusted core's history file, in its settings folder |
| `core/src/private_file.rs` | The trusted core's writer of its kept files, in its settings folder |
| `core/src/recording.rs` | The trusted core's recordings, in its settings folder |
| `core/src/sealed_file.rs` | The trusted core's sealed kept files, in its settings folder |
| `core/src/snapshots.rs` | The trusted core's snapshots, in its settings folder |
| `core/src/source.rs` | The broker's reader of files for the trusted core, which opens each without a link and judges what opened |
| `core/src/trusted_core/viewer_state.rs` | The trusted core's viewer state file, in its settings folder |
| `draw-embedded/examples/write_screen.rs` | An example, not shipped |
| `draw-raster/examples/write_window.rs` | An example, not shipped |
| `icon/src/macos.rs` | The icon tool, used by build scripts and the release tool only |
| `icon/src/windows.rs` | The icon tool, used by build scripts and the release tool only |
| `installer/build.rs` | A build script |
| `installer/src/main.rs` | The Windows installer's copy of the release |
| `interface/build.rs` | A build script |
| `launcher/src/bin/launcher-test-broker.rs` | A test tool, never shipped |
| `launcher/src/launcher.rs` | The launcher's installation and its state |
| `launcher/src/launcher_release.rs` | The launcher's installation and its state |
| `launcher/src/macos.rs` | The launcher's installation on macOS |
| `launcher/src/macos/translocation.rs` | The launcher's check of where macOS runs it from |
| `launcher/src/state.rs` | The launcher's installation and its state |
| `launcher/src/tidy.rs` | The launcher's tidying of old versions |
| `launcher/src/trial.rs` | The launcher's trial of a staged version |
| `launcher/src/unix.rs` | The launcher's installation on macOS and Linux |
| `launcher/src/unix/linux.rs` | The launcher's installation on Linux |
| `launcher/src/windows.rs` | The launcher's installation on Windows |
| `protocol/src/timed_test.rs` | The timed test's reading of its scheduling in /proc |
| `release-identity/build.rs` | A build script |
| `script-run/src/files.rs` | The standalone runner, a developer's tool that reads a channel folder |
| `script-run/src/live.rs` | The standalone runner, a developer's tool that reads a channel folder |
| `script-run/src/main.rs` | The standalone runner, a developer's tool that reads a channel folder |
| `site/src/build.rs` | A development tool, not shipped |
| `site/src/podcast/wave.rs` | A development tool, not shipped |
| `site/src/serve.rs` | A development tool, not shipped |
| `stub/src/main.rs` | The Windows stub's one-byte launcher choice |
| `tuf/release/src/bin/test_host.rs` | A test tool, never shipped |
| `tuf/release/src/command.rs` | The release tool |
| `tuf/release/src/keys.rs` | The release tool |
| `tuf/release/src/package.rs` | The release tool |
| `tuf/release/src/repo.rs` | The release tool |
| `tuf/release/src/test_identity.rs` | The release tool's test identity |
| `tuf/updater/src/bin/updater-drive.rs` | A test tool, never shipped |
| `tuf/updater/src/client.rs` | The updater's staging folder |
| `tuf/updater/src/staging.rs` | The updater's staging folder |
| `update/src/accept.rs` | The installation's switch to a staged version |
| `update/src/files.rs` | The installation's safe file operations of a switch |
| `update/src/profile.rs` | The installation's shell profile entry |
| `fuzz/Cargo.toml`, `tuf/fuzz/Cargo.toml` | The fuzz workspaces: tests, never shipped |

And 53 test modules and test files, each allowed as a test: `confine/src/identity.rs`, `confine/src/spawn/tests.rs`, `confine/tests/escape_macos.rs`, `confine/tests/instance.rs`, `confine/tests/probe.rs`, `core/src/bookmarks/tests.rs`, `core/src/history/tests.rs`, `core/src/session_file/tests.rs`, `core/src/settings/tests.rs`, `core/src/snapshots/tests.rs`, `core/src/trusted_core/hostile_tests.rs`, `core/src/trusted_core/hostile_tests/real_helpers.rs`, `core/src/trusted_core/library/tests.rs`, `core/src/trusted_core/recording.rs`, `core/src/trusted_core/scripts/loading_tests.rs`, `core/src/trusted_core/scripts/scriptdemo_tests.rs`, `core/src/trusted_core/startup.rs`, `core/src/trusted_core/test_support.rs`, `core/src/trusted_core/thumbnails.rs`, `core/src/viewer_keys/tests.rs`, `core/tests/confined_core.rs`, `core/tests/process_list.rs`, `core/tests/window_on_screen.rs`, `dbus/tests/session_bus.rs`, `fetcher/src/tabs/shared_tests.rs`, `fetcher/src/web/tests/hostile.rs`, `icon/src/macos/tests.rs`, `icon/src/windows/tests.rs`, `launcher/tests/launcher.rs`, `script-host/tests/deadline.rs`, `script-host/tests/process.rs`, `script-run/tests/components.rs`, `script-run/tests/live.rs`, `script-run/tests/naplps_components.rs`, `script-run/tests/program.rs`, `script-run/tests/readers.rs`, `script-run/tests/regis.rs`, `script-run/tests/scriptdemo.rs`, `script-wpt/tests/wpt.rs`, `script-wpt/tests/wpt/expect.rs`, `script-wpt/tests/wpt/page.rs`, `script-wpt/tests/wpt/server.rs`, `script-wpt/tests/wpt/tree.rs`, `script/tests/bitmap.rs`, `script/tests/common/mod.rs`, `script/tests/measure.rs`, `script/tests/naplps_drawn/mod.rs`, `script/tests/regis_page/receiver.rs`, `script/tests/teletext.rs`, `script/tests/teletext_sprites.rs`, `script/tests/ui.rs`, `site/src/podcast/tests.rs`, `tuf/release/tests/updates.rs`.

Every module the browser ships that is not in this table, among them the interface, the decoder, the fetcher, the script host, the sound helper and the rest of the trusted core, makes no direct file access, and the compiler refuses one added there.

### 11.5 Escape tests (item 3, REQ-7505)

`confine-probe` stands for each role under its real confinement and tries to read and write a test file in the home folder and in a folder outside every path it is allowed, and to list both; it also reads every path the role is allowed, and writes the folder a role that writes one may write. `no_role_reads_writes_or_lists_the_home_folder_or_outside_its_paths` runs it for every role (`confine/tests/probe.rs` on Linux, in the push gate's tests; `confine/tests/escape_macos.rs` on macOS, the probe started under the role's profile as the broker starts a helper). A role added to `confine::Role` does not compile there until it has a case. Each was seen failing for every role with the role's allowed paths widened to the home folder (Linux) or its profile given `(allow file*)` (macOS), 23 November 2026. On Windows the test is not written yet: it is to be written and run by hand in the virtual machine.

### 11.6 What the interface and the sound helper can read of other processes (item 6, for the owner)

Measured on chunko (Ubuntu, kernel 7.0), 23 November 2026, with `whether_the_interface_and_the_sound_helper_read_another_processs_environment` (ignored; run by hand): under their real confinement both the interface and the sound helper are refused another same-user process's `/proc/<pid>/environ`, and both read its `/proc/<pid>/cmdline`. Narrowing their reads of `/proc`, `/sys`, `/etc`, `/var/lib` and `/usr` waits for the owner's confirmation of DEC-7471 item 6.

## 12. The broker makes the network processes' connections (DEC-7469, DEC-7502)

The owner, 23 November 2026: on every platform the network processes get no network of their own, and the broker resolves, checks, logs, connects and hands over each socket (DEC-7469). The design and its security analysis are DEC-7502 (for the owner to confirm); this section is what was built.

**The channel.** Every helper of the fetcher program (a channel's fetcher, a partition's web client, a snapshot fetch) and the updater is started with a connector channel to the broker beside its two pipes (`Role::is_connected_by_the_broker`): a socket pair on Linux and macOS, its end kept across the start and named in `NEOTELETEXT_CONNECTOR_CHANNEL`; two pipes on Windows, named as the interface's channel is. The trusted core never sees it. The broker serves it on a thread of its own (`confine::broker::connect::serve_connector`), by a grant decided before the helper starts (`Handlers::connections`): who it is and its proxy, read from the arguments the core gave it by the fetcher's own reader (`fetcher::broker_rules`); its UDP port, from the spawn request (REQ-6981); the updater's pinned host and port; and the local addresses allowed, from the broker's own command line, never the core's word.

**The request** (`confine/src/broker/connect.rs`): a request number, TCP or connected UDP, direct or through the proxy, a port that is not 0 and a host of at most `MAX_HOST_BYTES` (253) letters, digits, hyphens and dots, or an IPv6 address; at most `MAX_CONNECT_REQUEST` bytes; anything else closes the channel. Fuzzed by `broker_connect_requests`.

**What the broker does with it**, on a worker thread under `CONNECT_DEADLINE` (10 seconds, the engine's connect limit, asserted equal in the fetcher): refuses what this helper may not ask (UDP to another port or with a proxy, anything direct with a proxy, the updater to another host); refuses a local name before any lookup unless local addresses are allowed; bounds new names to `MAX_NEW_NAMES_PER_WINDOW` (32) in `LOOKUP_WINDOW` (10 s) and requests under way to `MAX_CONNECTS_UNDER_WAY` (16) a helper and `MAX_BROKER_CONNECTS_UNDER_WAY` (256) in all; resolves through the system resolver; judges every address by the browser's rule (today `local::local_access` behind the gate of the allowed list, through `fetcher::broker_rules`, the one place to switch to the engine's rule crate); connects to the first allowed, judges the peer again, logs every attempt that touched a local or loopback address (at most `MAX_BROKER_LOG_LINES`, 50, in `BROKER_LOG_WINDOW`, 10 s, then a count), and answers with the socket, which it then closes. Through a proxy it judges the destination, connects the proxy's own address, and answers with the destination's checked address. It never reads or writes a byte on a socket it hands over.

**What each platform's sandbox lost.**

| Platform | The fetcher program and the updater | The phone keyboard |
|---|---|---|
| Linux | The empty network namespace every other role has; no socket of any family (`socket`, `socketpair`, `connect`, `bind`, `listen`, `accept4` refused), `sendto` with an address and `sendmsg` and `sendmmsg` refused, so a handed UDP socket cannot be pointed elsewhere; Landlock handles TCP with no port allowed (the updater's port rule is gone); no resolver files | Unchanged: IPv4, IPv6 and routing netlink, the resolver's files |
| macOS | `(deny network*)` and nothing else: no resolver, no TCP, no UDP rules. Verified on the Mac mini, macOS 15.6, 23 November 2026: a process under that profile sent and received on a handed connected TCP and UDP socket, and its own connect, its own UDP send, a `sendto` to another port on the handed socket and a reconnect of it were each refused | Unchanged: the resolver, outbound TCP, `localhost` refused unless allowed |
| Windows | Neither `internetClient` nor `privateNetworkClientServer`; the broker shares each socket with `WSADuplicateSocketW` and the helper makes it with `WSASocketW`. Written and compiled, not yet run on Windows | Its own container, `NeoTeletext.Keyboard`, with the network capabilities |

**Not yet moved.** The phone keyboard, whose connections the engine's `neoteletext-qrkeyboard` makes, until the engine takes the broker's connector; the shared HTTP/3 connection, until the engine's `Http3Connection` takes a socket it did not make; the broker's log reaching the channel's Log tab (it reaches the broker's own log).

**Tests.** `a_fetcher_has_no_network_of_its_own`, `the_updater_has_no_network_and_writes_only_its_staging_folder`, `the_keyboard_has_the_network_and_nothing_else` and `a_network_helper_reaches_no_local_socket` (`confine/tests/probe.rs`, Linux); `the_fetcher_has_no_network_of_its_own` and `the_updater_has_no_network_and_writes_only_its_staging_folder` (`confine/src/macos.rs`, macOS); the broker's side and the client together in `confine/src/broker/connect/server.rs` (refused and logged without the flag, connected with it, a name judged by what the broker resolves it to, a connected UDP socket for the one port, a broken request closing the channel) and the request's bounds in `connect.rs`; the rule in `fetcher/src/broker_rules.rs`.

