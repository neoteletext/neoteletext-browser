# Local network access

How NeoTeletext keeps pages, scripts and channels off this computer and the local network, and how a developer turns local access on.

"This computer" means the loopback addresses: `127.0.0.0/8`, `::1`, and the unspecified addresses `0.0.0.0` and `::`. "The local network" means the private and other non-public ranges: `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `169.254.0.0/16` (link-local), `100.64.0.0/10` (carrier-grade NAT), `0.0.0.0/8`, `fc00::/7` (unique local), `fe80::/10` (link-local), `fec0::/10` (old site-local), and the documentation ranges `2001:db8::/32` and `3fff::/20`. On top of these, the engine's own wider list of blocked ranges counts as local. Everything else is the public internet. The list is `protocol/src/local_access.rs` (DEC-7315 item 5).

The rules come from the owner's decisions in rdm: DEC-7315 (follow Chrome, except that a page file opened from disk counts as public), DEC-7465 (in every security choice, the more secure outcome), DEC-7466 (no local access without `--allow-local-ips`), DEC-7467 (DNS), DEC-7469 (the broker makes every connection), DEC-7470 (one gateway) and DEC-637 (a proxy is no exception). The requirements and the work are the rdm records tagged `local-access`.

Every measure below is built, as of 31 December 2026; what is not yet shown on a platform is said where it applies.

## For users: how to turn local access on

By default nothing in NeoTeletext reaches this computer or the local network. No setting and no environment variable turns it on, and no page can.

Local access is for developers: someone running a channel on their own machine, or testing against a device on their own network. It is turned on only when the browser is started from the command line:

```
neoteletext --allow-local-ips=LIST
```

LIST is one or more of these, separated by commas:

| Item | Allows | Example |
|---|---|---|
| `localhost` | This computer only | `--allow-local-ips=localhost` |
| one address | That address only, IPv4 or IPv6 | `--allow-local-ips=192.168.1.10` |
| a range | Every address in it, in CIDR form | `--allow-local-ips=192.168.1.0/24` |
| `all` | Every address on this computer and the local network | `--allow-local-ips=all` |

**Combining items.** Items can be combined (`--allow-local-ips=localhost,192.168.1.0/24`). The flag can be given more than once, and its items add up.

**The browser refuses to start, with a message naming the problem,** on any of these:
- a host name;
- a port;
- an empty item;
- a public address;
- a range that includes any public address, such as `0.0.0.0/0`;
- a range that covers no local address;
- a range whose address isn't the start of the range, such as `192.168.1.5/24`. The message names the correct form, `192.168.1.0/24`.

Nothing is silently ignored.

**While the flag is on**, the browser's own strip says so in every tab, for example "Local network access on: this computer" or "on: 2 addresses, 1 range". The strip is drawn by the browser, so a page can neither hide nor imitate it. To turn local access off, start the browser without the flag.

**The flag opens a gate; it does not hand out a pass.** An allowed address can still be refused, because the page asking must also qualify under Chrome's local network rules:
- a page loaded from this computer or the local network may reach an allowed address;
- a public page over `https`, or a page file opened from disk, needs the viewer's permission. That prompt isn't built yet, so for now these are refused;
- a public page over plain `http` is always refused.

**Current limits:**
- **Local names don't work.** `nas.lan`, `printer.local` and other names that aren't IP addresses are refused even with the flag. Use the IP address instead.
- **A channel at a local name counts as public.** A channel served from a name rather than an IP address or `localhost` is treated as public, so its scripts' requests back to its own server need permission.

**Example: developing a channel on your own machine.**

```
neoteletext --allow-local-ips=localhost http://127.0.0.1:8080/
```

## Every way local access is prevented

### 1. A ban on every local request without the flag

*Built* (commit 19c5d36c). The rule decides in one order: a public address is reached; otherwise the flag, then its list, then the page rules of section 2. Page loads use the flag and its list only. Without `--allow-local-ips`, every request whose connected address is on this computer or the local network is refused, whatever asked for it:
- a page load or channel load;
- a script's `fetch`;
- an event stream;
- a WebSocket;
- a page file opened from disk;
- the browser's own fetching of a channel's files.

A script sees an ordinary network error.

**The flag replaces two older ways of allowing local addresses.** It replaces the old `--allow-local` switch and the settings panel's list of allowed local addresses. A setting is kept between runs, and the interface process a page shares could change it, so it is removed. A settings file that still holds the old list is read without error, the browser says once that the list is no longer used, and the file is written back without it.

### 2. Chrome's local network rules, on top

*Built.* Where the flag allows an address, the page asking must also qualify. The rules are those of Chrome's Local Network Access, checked against Chrome 158 (DEC-7315):
- **Reaching this computer and reaching the local network are separate permissions.**
- **A page file opened from disk counts as a public page** for this purpose. That's stricter than Chrome, under DEC-7465.

### 3. The address actually connected is checked

*Built.* Names are resolved, and each address tried is checked before connecting. The check is repeated on every attempt of a connection race, and on every redirect. So a name that resolves to a public address when it's looked up, then to a local one when it's connected (DNS rebinding), is still refused.

### 4. Local names refused before any lookup

*Built* (DEC-7467, commit edb7e9bb, by the engine's shared rule). Without the flag, these are refused before any lookup is made:
- `localhost` and names under `.localhost`, `.local`, `.lan`, `.home.arpa` and `.internal`;
- names of a single label.

So a page can never make the browser send multicast DNS, LLMNR or NetBIOS lookups across the local network, or learn from one whether a device exists.

**A proxy is no exception** (DEC-637 version 3, the owner's ruling of 23 November 2026).
- **The browser resolves the name itself,** applies every rule above, and asks the proxy for the address it checked (commit edb7e9bb). The name is kept for TLS and the `Host` header. So a public name that resolves to a local address, such as `10.0.0.1.nip.io`, can't reach it through a proxy.
- **The proxy's own address is allowed explicitly.** Setting a proxy allows its exact address and port, wherever it is, with no flag needed. A proxy given by name is resolved by the broker when it is set and when the browser starts, and the settings panel shows the address allowed. The allowance covers only the browser's own connections to the proxy. A page or script that asks for that address as a destination is refused without the flag, like any local address.
- **What it costs:**
  - names only the proxy can resolve, such as some office networks' names, fail;
  - the system resolver sees every name visited, even with a proxy set.

### 5. Disguised local addresses unwrapped

*Built in the engine and used by the browser* (DEC-7467). An answer holding any refused address is refused whole; the other addresses aren't tried. An address that carries an IPv4 address inside it is judged by the address inside:
- IPv4-mapped IPv6 (`::ffff:0:0/96`);
- IPv4-compatible IPv6;
- NAT64 (`64:ff9b::/96`, `64:ff9b:1::/48`);
- 6to4 (`2002::/16`);
- Teredo (`2001::/32`).

### 6. One error for scripts

*Built* (DEC-7467, commit edb7e9bb). A script gets the same network error in each of these cases:
- the name doesn't exist;
- it resolved to a local address;
- it was refused before lookup;
- the connection failed for any other reason.

So a script can't map which local devices exist. The real reason goes only to the logs (section 7).

### 7. Every local access request is logged

*Built* (DEC-7466 item 4, commit 19c5d36c). Every request to this computer or the local network is logged, allowed or refused.

**What each entry records:**
- the time;
- the tab and channel, or "file opened from disk";
- the address and port;
- the kind of request;
- the outcome and the reason.

**Where it goes:** the channel's Log tab, for the developer, and the browser's own log.

**Limits:** each tab holds its 32 newest entries. Each channel logs at most 50 entries every 10 seconds, and says how many it didn't log. Nothing of a request's body or headers is logged.

### 8. DNS lookups are bounded

*Built* (DEC-7467, commit edb7e9bb). The lookups a page causes are limited to 32 new names every 10 seconds, a figure still to be checked against real channels.

**What remains:** as in every browser, a page can still make the browser look up names in an attacker's domain, carrying a little data out through the system's resolver. The rate limit bounds how much.

DNS itself uses the system's own resolver, as the machine is set up, with nothing asked of the user. That resolver is the one local address the browser's network processes may reach.

### 9. One gateway for every connection

*Built* (DEC-7470, commits f6f57351 and bb85cdfb). The gateway is the module `native/fetcher/src/gateway.rs`. It makes the only resolver call in the network processes and passes only checked addresses to the step that connects. The broker resolves the proxy's name at the trusted core's request, and the settings panel shows the address the broker resolved, which is the address the broker's proxy connections use. The updater is held to the same rule. The phone keyboard takes `--allow-local-ips` only with a test relay. The compiler's network ban allows only the reviewed files listed in `NETWORK_ALLOWANCES`, each with a reason beginning "network:".

- **One module is the only code that resolves a name or opens an outgoing socket,** and every connection goes through it, the updater's included.
- **The compiler refuses the bypass.** Clippy forbids every direct way to resolve or connect in every crate. The only exceptions are the gateway and the test servers and developer tools that listen on `127.0.0.1`, each named with its reason.
- **New dependencies are checked.** The gate refuses one that opens sockets itself.

### 10. One rule, checked independently

*Built in the engine* (DEC-7470, engine commits 4399f924 to 4badd6dc). The engine's page loads take the whole `--allow-local-ips` list. Through a proxy, the address the engine checks as reached is the checked destination, never the proxy's. The engine opens no connection itself: every one goes through a connector the program using it supplies, and the compiler refuses any other. The browser's rule and the engine's are one.

A second, deliberately simple implementation of the same rule is used only in tests. A fuzz target gives both implementations the same addresses and names, and fails on any disagreement. That catches a fault in the rule itself.

### 11. Operating-system confinement

**Processes that never touch the network** (*built*): the script host, the decoder, the trusted core, the window and the sound helper.
- **Linux:** each runs in an empty network namespace, and its seccomp filter refuses network sockets.
- **macOS:** its sandbox profile denies the network.
- **Windows:** its AppContainer has no network capability.

**Scripts** can't reach the network except by asking the browser, through the rules above.

**The network processes, the fetcher and the web clients,** now have no network of their own either (section 12).

### 12. The broker makes every connection

*Built; on Windows compiled, and not yet shown there* (DEC-7469, DEC-7502, commits ef842518 to bfb26460). The broker makes every lookup and connection for the fetcher, the web clients, the phone keyboard and the updater, and judges each against its own copy of the `--allow-local-ips` list. On Linux those processes are also refused `sendto` with an address, `sendmsg` and `sendmmsg`, so a handed UDP socket can't be pointed elsewhere. Measured cost: about 0.05 ms per new connection (chunko 12.7 µs direct against about 60 µs through the broker; the Mac 23 to 28 µs against 50 to 73 µs; neither machine quiet). The operating system now enforces the rule on Linux and macOS, even against a compromised network process.

**How it works:**
- **The network processes get no network of their own:** an empty namespace on Linux, a sandbox that denies the network on macOS, and an AppContainer with no network capability on Windows.
- **For each connection they ask the broker,** the one process that isn't sandboxed. The broker resolves the name, applies the same rule, connects, checks the peer and logs the attempt, all outside the process being watched.
- **The broker hands over the connected socket,** by file-descriptor passing on Linux and macOS, and by socket duplication on Windows.
- **UDP for HTTP/3 works the same way.**
- **The network processes never resolve names.**
- **The broker never reads anything a server sends.** TLS and HTTP stay in the sandboxed processes.
- **The Windows loopback exemption is no longer needed.**

**The layers:**
1. the gateway inside each network process (section 9);
2. the broker outside it (this section);
3. the operating system's confinement (section 11);
4. the independent checker in tests (section 10).

## What stays open

- **Windows:** the broker's connections and the no-network confinement are compiled but not yet run there (section 12).
- **Through a proxy,** what a network process asks the proxy for is held only by that process's own check (section 12, a residual recorded in DEC-7502).
- **DNS can carry a little data out** to an attacker's name server, within the rate limit (section 8).
- **Timing is an accepted residual** (DEC-7531). A refusal isn't padded to the time of a failed lookup, so a script that times its errors can often guess the cause. Nothing local is reached in any case, and what timing reveals is public or otherwise learnable (section 6).
- **The permission prompt for public secure pages and file pages isn't built.** Until it is, those requests are refused (section 2).

## Where to find more

- The rdm records tagged `local-access`, and DEC-7315, DEC-7465, DEC-7466, DEC-7467, DEC-7469 and DEC-7470.
- `sandboxing.md` section 9.3 for the network processes' confinement.
- `security-analysis.md` for the fetcher's threats.
- `settings-home-console-proxy.md` section 4 for the proxy.
