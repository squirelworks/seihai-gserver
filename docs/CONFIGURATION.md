# Native world and server settings

This is the ordinary configuration reference for the Rust server. It describes
the current project implementation, not the GPL reference fork's option names
or a promise of native-client parity. The parser is
[`Config::load/apply/set`](../src/config.rs); defaults are in `Config::defaults`.
The [sample settings](../world/config/server.txt) keep the operational defaults.
Specialized 3D setup is in [GRAAL3D-SETUP.md](GRAAL3D-SETUP.md) and
[GRAAL3D.md](GRAAL3D.md). Release and migration criteria remain in issue #166.

## World folder

Pass `--world DIR` to select a world; without it, the current directory is used.
The folder paths in the table below are inside that world. A configured
NPC-server executable is an exception, described in its setting below.

| Path | Purpose |
|---|---|
| `config/server.txt` | This server's settings, described below. |
| `config/allowedversions.txt` | Version allow-list; see [CLIENT-PROFILES.md](CLIENT-PROFILES.md). |
| `accounts/<name>.txt` | Native account files; [accounts.rs](../src/accounts.rs) documents the fields and serialization. |
| `levels/` | Level and gmap files. A missing start-level file uses the generated board. |
| `files/` | Served assets, including nested folders; package files are served here too. |
| `scripts/`, `weapons/` | Classes and weapons; see [PARITY.md](PARITY.md) for supported delivery paths. |
| `config/boardrules.txt`, `config/wordfilter.txt` | Optional board-check rules and project word-filter rules. |
| `config/bans.txt` | Ban records; managed by the `ban` and `unban` commands. |
| `config/gpakkeys.txt` | Package keys; this configuration file is not served as an asset. |
| `config/listserver.pin` | First-contact listserver key pin when no explicit key is configured. |

The importer's source-world layout is different:
[GSERVER-V2-WORLD.md](GSERVER-V2-WORLD.md) documents `import-v2`.
It does not define the native settings below. See the
[README command table](../README.md#command-line) for account, ban, relay,
fingerprint and import commands. This page does not establish a migration policy.

## File syntax and precedence

Every line is optional. A missing `config/server.txt` uses the defaults.
Use `key = value`; surrounding whitespace is removed. `#` starts a comment
anywhere on a line. There is no quoting or escaping that protects a `#`
inside a value. Empty values are meaningful for string/path settings.

Keys are case-sensitive. A malformed line or invalid value produces a warning;
the loader continues with the remaining lines. Repeated valid assignments use
the last one. Most boolean settings accept `true/yes/on/1` and
`false/no/off/0`, without case. Enum settings list their own spellings.
Seconds accept non-negative finite fractional values; a zero value means
“disabled” only where the setting's consumer explicitly defines it.

The command-line `--bind` and `--port` override their file settings;
`--create-accounts` enables account creation. Other file values are not
implicitly reloaded just because the file was edited. Restart requirements and
RC operations should be considered separately.

## Identity, listening and new accounts

| Key | Default | Meaning |
|---|---|---|
| `name` | `Seihai Lab` | Name registered in the server list. |
| `description` | empty | Text below that name. |
| `bind` | `127.0.0.1` | TCP bind IP. |
| `port` | `14802` | Game TCP port, parsed as a `u16`. |
| `max_players` | `256` | Configured player limit. |
| `start_level` | `onlinestartlocal.nw` | New account's start level. |
| `start_x` | `30` | New account's x coordinate, in tiles. |
| `start_y` | `30.5` | New account's y coordinate, in tiles. |
| `status_list` | `Online,Away,DND` | Player-list status names. |
| `start_message` | empty | Login message; empty sends none. |
| `create_accounts` | `false` | Create an account at its first login; intended for a lab. |
| `revive_dead` | `false` | Keep saved zero health; true restores health at login. |
| `board_tile` | `511` | Generated-board tile, masked to 12 bits by the parser. |
| `newworld_beta` | `1` | Serve the shared NewWorld token as beta `1` or `2`. |

## Timeouts and game rules

| Key | Default | Meaning |
|---|---|---|
| `heartbeat` | `5` seconds | World-time heartbeat; zero disables it. |
| `ping` | `30` seconds | Ping interval for eligible builds; zero disables it. |
| `ping_misses` | `0` | Unanswered-ping threshold; zero never drops for missed pings. |
| `idle_timeout` | `0` seconds | Silent-connection timeout; zero disables it. |
| `login_timeout` | `10` seconds | Login deadline. |
| `password_checks` | `0` | Concurrent password checks; zero resolves to CPU count. |
| `login_rate` | `30` | Per-address login rate per minute; zero disables the cap. |
| `login_rate_loopback` | `false` | Apply that rate cap to loopback too. |
| `rules` | `v2` | `v2` or `1999`; see [ORIGINAL-SERVERS.md](ORIGINAL-SERVERS.md). |
| `respawn_time` | unset | Base bush-regrowth time: 15 seconds for v2 or 10 for 1999 when unset. An explicit value overrides the base; 1999 still applies its regrowth randomization. |
| `horse_lifetime` | `10` seconds | Horse lifetime. |
| `baddy_respawn_time` | `60` seconds | Dead-baddy respawn delay. |
| `alignment_time` | `1200` seconds | Time per alignment point; zero disables gains. |
| `put_npcs` | unset | Derived from rules: enabled for 1999, disabled for v2. Explicit boolean overrides it. |
| `gpaks` | empty | Comma-separated login package names; empty entries are ignored. |

The sample leaves `respawn_time` and `put_npcs` commented so changing only
`rules` retains those derived defaults.

## Server links and lobby

| Key | Default | Meaning |
|---|---|---|
| `npcserver` | `off` | `off/no/false`, `auto` or `external`. Auto starts the companion; external waits for it. |
| `npcserver_bind` | `127.0.0.1` | NPC-link bind IP. |
| `npcserver_port` | `14810` | NPC-link port. |
| `npcserver_token` | empty | External-link token; required constraints are checked by the link setup. |
| `npcserver_path` | empty | Auto-mode executable; empty chooses the companion next to gserver. A non-empty command path is passed as supplied, not joined to the world folder. |
| `lobby_port` | `0` | Separate login lobby; zero disables it. |
| `lobby_host` | `127.0.0.1` | Host in the lobby's game-server warp. |
| `listserver` | empty | Listserver endpoint; empty registers nowhere. |
| `listserver_secure` | `true` | Use the existing encrypted project link. |
| `listserver_key` | empty | Explicit listserver key; empty uses first-contact pinning. |
| `listserver_accounts` | `false` | Check passwords through the listserver instead of local hashes. |
| `listserver_ip` | empty | Advertised address; empty uses AUTO. |
| `listserver_hq_password` | empty | Password for a listserver allow-list row. It cannot contain `#`: this parser provides no quoting or escape for the comment marker. |
| `secure_login_key` | `config/seihai-login.key` | World-relative secure-login key path; empty disables secure login. |
| `require_secure_login` | `false` | Require the project secure login; original Graal clients cannot use it. |

No actual password or key belongs in the sample. The existing
[secure-login guide](../README.md#secure-login-sei00001) describes operational key handling.

## Operational Torque 3D settings

These configure the already implemented 3D mode; this reference adds no new
protocol behavior or client-support claim. Keep `graal3d = false` for a
2D-only server.

| Key | Default | Meaning |
|---|---|---|
| `graal3d` | `false` | Enable the optional 3D side. |
| `graal3d_port` | `0` | UDP port; zero selects the TCP port plus one using the existing `u16` wrapping behavior. Choose an explicit port when using TCP 65535. |
| `graal3d_shapecheck` | `skip` | `skip`, `warn` or `off`; see the existing start-up asset-check guide. |
| `graal3d_edit` | `off` | `off` or `staff`; enables existing staff world editing. |
| `graal3d_pushterrain` | `false` | Existing terrain-file push behavior. |
| `graal3d_scope` | `off` | `off`, `on` or `auto` distance scoping. |
| `graal3d_scoperadius` | `1100` | Positive finite world-unit radius. |
| `graal3d_scopehysteresis` | `200` | Non-negative finite world-unit margin. |
| `graal3d_scopeauto` | `2000` | Object threshold for auto scoping. |
| `graal3d_sendms` | `50` | Packet spacing in milliseconds; parser accepts 10–1000. |

The specialized guide also records existing diagnostic-only
`graal3d_terrainall`, `graal3d_stringprefix`, `graal3d_trace`,
`graal3d_route` and `graal3d_mutate` switches. This maintenance change does
not change, enable or add examples for those diagnostic paths; their defaults
remain in [Config::defaults](../src/config.rs).

## Optional anti-cheat

`anticheat` defaults to `off`; `anticheat_log` defaults to
`logs/anticheat.log`, and `anticheat_rate` to 200 messages/second.
The global switch accepts `on/yes/true` or `off/no/false`.
The message rate must be positive.

The existing checks are `anticheat.speed`, `anticheat.teleport`,
`anticheat.warp`, `anticheat.rate`, `anticheat.items`,
`anticheat.hurt` and `anticheat.board`. They default to log actions when
the global switch is enabled. This reference does not change enforcement,
staff exemptions or escalation policy; see [anticheat.rs](../src/anticheat.rs)
and the existing sample's commented check examples.
