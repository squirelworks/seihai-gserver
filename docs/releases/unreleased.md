Notes for the next seihai-gserver release.

- Regression in progress: cover explicit RC server-flag retries after a failed file save, for changed and empty lists. Baseline execution pending; not ready for merge.

- Fix: create a missing parent directory before saving server flags, so a new world without an optional config directory retains accepted flags after reload. Keep the existing live-update, temporary-file and error-reporting behavior; cover delivery, replacement, deletion and fresh-world replay.

- Docs: add a native-world configuration reference for parser syntax, defaults, command-line precedence and existing operational settings. Complete the default-off operational sample, including the blank HQ-password setting; distinguish specialized diagnostics and rule-derived defaults. No runtime behavior or release/migration criterion changes.

- Docs: `docs/GRAAL3D-SETUP.md`, a step-by-step guide to running the server as a 3D server (download, `config/server.txt`, the world file, regions and portals, staff editing, checking with a 5.12, troubleshooting and limits). Docs only.
