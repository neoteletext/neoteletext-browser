//! What each role may read, and the socket families it may open.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "file access: the confinement's own rules: which allowed paths exist (DEC-7471 item 1)"
)]

use std::path::PathBuf;

use crate::Role;

/// The C library, the loader and every shared library a helper loads,
/// at its start or later (`dlopen`): under `/usr/lib` (with the
/// multiarch folder, `x86_64-linux-gnu` and the like, and the C library's
/// `locale-archive` and `gconv` modules), `/usr/lib64` where a
/// distribution keeps 64-bit libraries apart, and `/lib` and `/lib64`
/// where they are not links into `/usr`; and the loader's cache of where
/// each library is, `/etc/ld.so.cache` (`ld.so(8)`). Traced on 23 November
/// 2026 (DEC-7471 item 6): the interface loads the X and Wayland client
/// libraries, `xkbcommon`, `fontconfig` and `freetype` after it is
/// confined; the sound helper `libasound`, its plug-ins in `alsa-lib`, and
/// `PipeWire`'s and SPA's modules.
const LIBRARIES: &[&str] = &["/usr/lib", "/usr/lib64", "/lib", "/lib64", "/etc/ld.so.cache"];

/// What the interface reads of the system, besides [`LIBRARIES`], each
/// seen opened by the confined interface drawing a window with its text,
/// its cursor and typed and pasted input on X11 (a private Xvfb), and
/// drawing its window on Wayland (a private headless GNOME Shell, which
/// gave it no keyboard or pointer), traced (`strace -f`) on Ubuntu 26.04
/// on 23 November 2026 (DEC-7471 item 6, REQ-7508):
/// - `/etc/fonts`, `/usr/share/fontconfig`, `/usr/share/fonts`,
///   `/usr/local/share/fonts` and `/var/cache/fontconfig`: fontconfig's
///   configuration, the folders it names (`<dir>` and `<cachedir>` in
///   `/etc/fonts/fonts.conf`), and its caches;
/// - `/usr/share/poppler`: font files under `/usr/share/fonts` are links
///   into it (Debian's `poppler-data`), found by following every link in
///   the folders above;
/// - `/usr/share/X11`: the X locale's compose tables and `locale.alias`
///   (libX11's input method), and the keyboard data (`xkb`), with
///   `/usr/share/xkeyboard-config-2`, where Ubuntu's `xkb` link leads, and
///   `/etc/X11/rgb.txt`, where its `rgb.txt` link leads;
/// - `/var/cache/libx11`: libX11's cache of compose tables, looked for;
/// - `/usr/share/icons` and `/usr/share/pixmaps`: the cursor theme
///   (libXcursor's search path);
/// - `/dev/null` and `/dev/urandom`: kept, as any library may open them,
///   though neither was seen opened (unsure);
/// - `/sys/devices/system/cpu`: the processors online, read by the C
///   library's `sysconf` and the standard library's
///   `available_parallelism`; not seen read (unsure);
/// - `/run` and `/tmp`: its own, holding only its display's sockets
///   (decision 86, `runtime`);
/// - `/proc`: its own process namespace's, which shows only itself
///   (`processes`); `/proc/self/exe` was the one file seen read.
///
/// No longer allowed (each was the whole folder before): `/opt`,
/// `/var/lib`, the rest of `/etc`, `/usr` and `/dev`, and the rest of
/// `/sys`; none was opened.
const INTERFACE_PATHS: &[&str] = &[
    "/etc/fonts",
    "/usr/share/fontconfig",
    "/usr/share/fonts",
    "/usr/local/share/fonts",
    "/var/cache/fontconfig",
    "/usr/share/poppler",
    "/usr/share/X11",
    "/usr/share/xkeyboard-config-2",
    "/etc/X11/rgb.txt",
    "/var/cache/libx11",
    "/usr/share/icons",
    "/usr/share/pixmaps",
    "/dev/null",
    "/dev/urandom",
    "/sys/devices/system/cpu",
    "/run",
    "/tmp",
    "/proc",
];
/// What the interface may read under the user's home: fonts and their
/// configuration, and the display's authority file.
const INTERFACE_HOME_PATHS: &[&str] = &[".fonts", ".local/share/fonts", ".config/fontconfig", ".cache/fontconfig", ".Xauthority", ".config/gtk-3.0", ".icons"];
/// The sound devices, for ALSA's direct output.
pub(super) const SOUND_DEVICES: &str = "/dev/snd";
/// What the sound helper reads of the system, besides [`LIBRARIES`], each
/// seen opened by the confined sound helper (`strace -f`, 23 November
/// 2026, DEC-7471 item 6, REQ-7508): playing a tone through ALSA's
/// `PipeWire` plug-in into a `PipeWire` of its own with a null sink on
/// Ubuntu 26.04; through ALSA's `PulseAudio` plug-in into a `PulseAudio` of
/// its own on the Linux test host; and asked to write straight to an ALSA
/// device there, traced as far as the device's own permissions refused
/// that user:
/// - `/etc/alsa`, `/etc/asound.conf`, `/usr/etc/alsa`,
///   `/usr/etc/asound.conf`, `/usr/share/alsa` and `/var/lib/alsa`: ALSA's
///   configuration, every place `libasound` looks;
/// - `/etc/pipewire` and `/usr/share/pipewire`: `PipeWire`'s client
///   configuration;
/// - `/etc/pulse`: `PulseAudio`'s client configuration;
/// - `/etc/machine-id` and `/var/lib/dbus/machine-id`: named in
///   `PulseAudio`'s client library, which reads the machine's identity to
///   find its server; not seen read (unsure);
/// - `/etc/passwd`, `/etc/group` and `/etc/nsswitch.conf`: `PipeWire`'s
///   client names its user (`getpwuid`), read through the name service;
///   `/etc/group` was not seen read (unsure);
/// - `/etc/selinux/config`: looked for by `libselinux`, which `PipeWire`'s
///   libraries load;
/// - `/sys/class/dmi/id`: the machine's maker and model, which `PipeWire`'s
///   and `PulseAudio`'s clients read for their quirks;
/// - `/sys/devices/system/cpu`: the processors online; not seen read
///   (unsure, as for the interface);
/// - `/dev/snd`: the sound devices, for ALSA's direct output (written too,
///   [`SOUND_DEVICES`]); `/dev/shm` and `/dev/urandom`, opened by
///   `PulseAudio`'s client; `/dev/null`, kept though not seen (unsure);
/// - `/run`: its own, holding only the sound server's sockets (decision
///   86, `runtime`);
/// - `/proc`: its own process namespace's (`processes`): `libselinux`
///   reads `/proc/filesystems`, `PipeWire` names its threads in
///   `/proc/self/task`, and `libasound` names `/proc/asound` and
///   `/proc/cpuinfo`.
///
/// No longer allowed (each was the whole folder before): `/opt`, the rest
/// of `/var/lib`, `/etc`, `/usr` and `/dev`, and the rest of `/sys`; none
/// was opened. `libasound` names `/sys` only for its use-case manager,
/// which the sound helper does not call (it calls `snd_pcm_*` alone).
const SOUND_PATHS: &[&str] = &[
    "/etc/alsa",
    "/etc/asound.conf",
    "/usr/etc/alsa",
    "/usr/etc/asound.conf",
    "/usr/share/alsa",
    "/var/lib/alsa",
    "/etc/pipewire",
    "/usr/share/pipewire",
    "/etc/pulse",
    "/etc/machine-id",
    "/var/lib/dbus/machine-id",
    "/etc/passwd",
    "/etc/group",
    "/etc/nsswitch.conf",
    "/etc/selinux/config",
    "/sys/class/dmi/id",
    "/sys/devices/system/cpu",
    "/dev/snd",
    "/dev/null",
    "/dev/urandom",
    "/dev/shm",
    "/run",
    "/proc",
];
/// What the sound helper may read under the user's home: ALSA's and the
/// sound server's configuration.
const SOUND_HOME_PATHS: &[&str] = &[".asoundrc", ".config/pulse", ".config/pipewire"];

/// The socket families a role may open.
pub(super) fn families(role: Role) -> &'static [u64] {
    match role {
        // The fetcher program and the updater open no socket: the broker
        // hands them each one, connected (DEC-7502 item 8).
        Role::Decoder | Role::Script | Role::Core | Role::Network | Role::Updater => &[],
        // The display, the sound server and the input method are
        // local-domain sockets, reached in the helper's own `/run` and
        // `/tmp`, which hold only them (`runtime`).
        Role::Interface | Role::Sound => &[libc::AF_UNIX as u64],
    }
}

/// The paths a role may read, of those that exist.
pub(super) fn readable(role: Role) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = match role {
        Role::Decoder | Role::Script | Role::Core | Role::Network | Role::Updater => Vec::new(),
        Role::Sound => {
            let mut paths: Vec<PathBuf> = LIBRARIES.iter().chain(SOUND_PATHS).map(PathBuf::from).collect();
            if let Some(home) = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute()) {
                paths.extend(SOUND_HOME_PATHS.iter().map(|path| home.join(path)));
            }
            if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|path| path.is_absolute()) {
                paths.push(runtime);
            }
            paths
        }
        Role::Interface => {
            let mut paths: Vec<PathBuf> = LIBRARIES.iter().chain(INTERFACE_PATHS).map(PathBuf::from).collect();
            if let Some(home) = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute()) {
                paths.extend(INTERFACE_HOME_PATHS.iter().map(|path| home.join(path)));
            }
            if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|path| path.is_absolute()) {
                paths.push(runtime);
            }
            if let Some(authority) = std::env::var_os("XAUTHORITY").map(PathBuf::from).filter(|path| path.is_absolute()) {
                paths.push(authority);
            }
            paths
        }
    };
    paths.retain(|path| path.exists());
    paths
}
