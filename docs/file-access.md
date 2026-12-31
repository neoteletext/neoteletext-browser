# File access

How NeoTeletext keeps pages, scripts, channels and its own processes away from the files on this computer, except where file access is allowed.

The rules come from the owner's decisions in rdm:
- DEC-7471: file access only where allowed;
- DEC-7465: in every security choice, the more secure outcome;
- DEC-1549 and DEC-1551: local files, as Chrome opens them, under the sandbox;
- DEC-981: the broker reads only teletext for the trusted core.

The requirements and the work are the rdm records tagged `file-access`.

Every measure below is built, as of 31 December 2026; what is not yet shown on a platform is said where it applies.

## For users

**Nothing to do.** No setting, prompt or flag is involved.

**What can be read, and by what:**
- **Channels and their scripts can never read or write your files.**
- **The browser reads a file of yours only when you choose it:** with Open File, by dropping it on the window, by typing its path, or by opening it with NeoTeletext from your system. It reads only the formats it opens (T42 recordings, TTI page files, and folders of page files).
- **What it keeps of its own** (settings, history, bookmarks, cookies, tab thumbnails, and traffic recordings made while the developer console is open) lives in its own data folder. That data is readable only by you, and some of it is sealed with a key held in your system's secret store.

## Where file access is allowed

| Who | What | How it is allowed |
|---|---|---|
| The viewer's chosen files | Read, for the trusted core | By the broker, only after you chose the file (section 2) |
| The trusted core | Its settings and data folder, read and written | The one folder its sandbox allows |
| The updater | Its staging folder | The one folder its sandbox allows |
| The window (interface) | System fonts, themes, input method, display; your font and theme settings | Read only, by a fixed list |
| The sound helper | Sound devices and sound configuration | By a fixed list |
| The network processes | The system resolver's configuration | Read only, by a fixed list |
| The script host and the decoder | Nothing | — |

## Every way file access is prevented

### 1. Operating-system sandboxes for every process

*Built.* Every process but the broker runs confined, and the operating system enforces the table above:
- **Linux:** Landlock, a hard requirement. The browser won't start a process on a kernel that can't enforce Landlock fully (kernel 6.10 or later). On top of that come a user and mount namespace, with the window and sound helper given a private `/run` and `/tmp`, and a seccomp filter.
- **macOS:** a sandbox profile per process.
- **Windows:** an AppContainer per process. It can read only what is granted to application packages, so your own folders stay out of reach.

Every layer is required. A machine that can't provide one gets an error and no process, never a process with less (decision 58).

### 2. The broker reads chosen files, and only those

*Built.* The broker is the program you start, and the one process that isn't sandboxed. It reads a file for the trusted core only when:
- the window process declared the file a moment ago, for a drop or a file dialog choice; or
- the file is in the broker's own list of grants, which the core can't write.

So a compromised core can't give itself a file.

**The broker also refuses:**
- dot-folders;
- other applications' data;
- the browser's own folders;
- anything that isn't a format the browser opens.

### 3. Scripts have no file interface

*Built.* The script engine has none of its file or operating-system modules loaded. A script reaches nothing outside its page except through the browser's own interfaces, and none of them touches files.

### 4. One gateway for files, enforced by the compiler

*Built* (DEC-7471 item 1, commit 486030ca). The compiler (Clippy) refuses every direct way to open, create, read, write, list, rename, link or delete a file or folder, in every crate. That includes `std::fs`, `tokio::fs`, the `Path` methods that touch the disk (such as `exists` and `is_dir`), and the C library's `open`, `openat`, `unlink`, `rename` and `mkdir`.

**The exceptions** are named modules, each with an allowance whose reason begins "file access:". The commit gate checks those modules against a reviewed list (`FILE_ALLOWANCES` in `scripts/check.sh`), and `sandboxing.md` section 11.4 tables every site with its reason. They are:
- the broker's reader;
- the trusted core's writers for its kept files;
- recordings and snapshots;
- the updater's staging;
- the installer and launcher;
- tests.

The list of exceptions is the complete audit of file access in the browser, and the compiler keeps it true.

**How it was checked:** adding a file read to the window process is refused by the compiler, and an allowance missing from the list is refused by the commit gate.

**Not yet checked on Windows:** the compiler can't be run for Windows here, so the Windows-only allowances were placed by reading the code.

### 5. A race-free open in the broker

*Built* (DEC-7471 item 2, commit ba961709).

**The suspected read race wasn't real.** A test swapped a folder in a granted file's path for a link to a dot-folder while the broker read the file 10,000 times. On the old code, none of those reads returned the refused file, because the broker already compared the opened file's path with the path it had judged. The test stays as a guard.

**The real gaps were these, and are fixed:**
- **Hard links:** a hard link inside a chosen folder could bring the broker a file from elsewhere. Every read now refuses a file with more than one name.
- **Saving a converted page was open to a swapped link.** The broker now keeps the chosen folder open, reopens it without following links, and creates the file inside it.
- **Type and size** of pictures, fonts and scripts were read from the path before opening. They now come from the opened file.

**How the broker opens a file now:** it opens without following any link (`openat2` with links refused on Linux, `O_NOFOLLOW_ANY` on macOS, the reparse-point flag on Windows), then judges the grant, the refused places and the file's identity on the file actually opened. On Linux that's read from `/proc/self/fd`, on macOS with `F_GETPATH`, and on Windows with `GetFinalPathNameByHandle`.

**Tests:** the hard-link read, and a save through a swapped link and through a hard link, each failed on the old code. The Windows code hasn't been compiled or run yet.

### 6. Escape tests for every process

*Built for Linux and macOS* (DEC-7471 item 3, commits a96a97c7 and fe38b36c); *not yet on Windows*. Each confined process, under its real sandbox, tries three things, and each must fail:
- reading a test file in your home folder and outside its allowed paths;
- writing one;
- listing the home folder.

Each allowed path must still work.

**Where it runs:** the push gate's tests on Linux (`confine/tests/probe.rs`) and macOS (`confine/tests/escape_macos.rs`, with each process's real sandbox profile). It covers all 7 kinds of process, and passes on chunko, on foundintelquiet4060 and on the Mac. With the sandbox deliberately widened, it fails. A new kind of process won't compile in these tests until it has a case. The Windows form is still to be written and run by hand.

### 7. A log of every file the broker reads or writes

*Built* (DEC-7471 item 4, commit a93eb113). One line for each read or write the broker makes for the trusted core, and one for each refusal. **Each line records:**
- the time;
- the path, cut at 1,024 bytes;
- which process asked, given as "the trusted core", because the broker isn't told which tab a read is for;
- what the file was for;
- the grant or declaration that allowed it, or the refusal and its reason.

**Limits:** at most 50 lines every 10 seconds, then a count of the lines not logged. It goes to the browser's own log. The trusted core is still told only the one refusal sentence.

### 8. Bounded grants

*Built* (DEC-7471 item 5, commit 84a552a7). A grant unused for 90 days expires, and each use renews it, so a file you opened once doesn't stay readable for ever. The grants list holds a fixed maximum of grants, and a list over it is read without error, keeping the newest. The grants file is now version 2; an old file is read with every grant dated from that first read.

### 9. Narrower reads for the window and the sound helper

*Built* (DEC-7471 item 6, confirmed by the owner; commits b7b0a0bc and 8df79472).

**The gap, as measured:** on Linux both processes could read the command line, `stat` and `status` of every other program of yours, and list about 790 of them. Other programs' environment variables were already refused. On macOS, every sandboxed process could read every other process's command line, environment, task information and program path.

**Now on Linux:**
- **Each runs in a process namespace of its own,** with its own `/proc`, so no other program is visible.
- **Their read lists are narrowed** to what was shown to be needed by tracing the real sandboxed programs:
  - the window: fonts, X data, cursor themes and the libraries;
  - the sound helper: ALSA, PipeWire and PulseAudio configuration, the libraries and the sound devices.
- **Gone:** the whole of `/opt`, `/etc`, `/usr`, `/var/lib`, `/dev` and `/sys`.
- **A few paths never seen opened are kept,** each marked as unsure in the code, rather than risk missing fonts or no sound.

**Now on macOS:** every process's sandbox denies information about other processes, and a process can still read its own.

**Shown working on chunko:**
- the sandboxed window drew a page file and the home channel in their fonts, with typing and pasting;
- the sound helper played a tone into a private PipeWire sink.

**Not yet done** (TODO-7533 and TODO-7534):
- narrowing the macOS file reads;
- the window and the tone on the Mac;
- Wayland with a keyboard and pointer;
- direct ALSA output end to end;
- a PulseAudio output fault that was there before this work.

## The layers

1. The compiler's gateway (section 4): no new file access without a named, reasoned exception.
2. The broker's two-party check, race-free, logged and bounded (sections 2, 5, 7 and 8).
3. The operating system's sandboxes (sections 1 and 9).
4. The escape tests, proving the sandboxes on every platform (section 6).

## What stays open

- **The broker isn't sandboxed.** It must read any file you choose, and a Landlock ruleset can't be widened once it is enforced. It is kept small: it reads only what was granted, in the formats the browser opens, and hands the bytes on unparsed.
- **macOS file reads** for the window and the sound helper aren't narrowed yet (section 9).
- **Windows:** the new open, the save and the escape tests are written but not yet compiled or run there.

## Where to find more

- The rdm records tagged `file-access`, and DEC-7471.
- `sandboxing.md` for each process's confinement on each platform.
- `security-analysis.md` for the threats.
- `local-network-access.md` for the network.
