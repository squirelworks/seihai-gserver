Notes for the next seihai-gserver release.

- Tests: cover two classic project clients across a controlled save/runtime restart and reconnect, preserving independent account state and one current peer entry. No production or executable signal-handler change.

- Tests: cover cached level retention after a missing or invalid backing file, then recovery at the failed reload's timestamp without disturbing another cached level. No production reload-policy change.
- CI: run formatting and Clippy on drafts, add full tests when ready and on subsequent ready-PR pushes, and cancel only superseded runs of the same PR. Main-push checks and existing check names remain unchanged.

- Tests: cover failed NC class/weapon saves retaining live assets and saved backups, then identical retry and fresh reload at the original file paths. No production or durability-policy change.

- Tests: cover RC options and folder-config save failures, retained files and explicit retry/readback using the project RC producer and reader. No production behavior or durability guarantee changes.

- Fix: refuse an RC directory listing when an entry cannot fit its existing one-byte record length, instead of emitting a malformed listing. Keep the previously selected folder and permit recovery after the oversized entry is removed; preserve file names, data and rights policies.

- Fix: answer zero-CRC uncached requests for accepted empty class files with the existing name-only class reply. Keep nonzero matching-cache suppression and profile gates; cover real class save/reload and the production world handler without claiming legacy client execution or join completion.

- Fix: an explicit RC server-flags set retries file persistence even when the requested list already matches live state. After a failed save, changed or empty lists can be saved by retrying without duplicate client/NPC notifications; changed-request ordering and error reporting remain unchanged.

- Fix: create a missing parent directory before saving server flags, so a new world without an optional config directory retains accepted flags after reload. Keep the existing live-update, temporary-file and error-reporting behavior; cover delivery, replacement, deletion and fresh-world replay.

- Docs: add a native-world configuration reference for parser syntax, defaults, command-line precedence and existing operational settings. Complete the default-off operational sample, including the blank HQ-password setting; distinguish specialized diagnostics and rule-derived defaults. No runtime behavior or release/migration criterion changes.

- Docs: `docs/GRAAL3D-SETUP.md`, a step-by-step guide to running the server as a 3D server (download, `config/server.txt`, the world file, regions and portals, staff editing, checking with a 5.12, troubleshooting and limits). Docs only.
