Notes for the next seihai-gserver release.

- Regression in progress: cover first server-flag persistence when a new world's optional config directory is absent, plus live delivery and reload controls. Baseline execution pending; not ready for merge.

- Docs: add a native-world configuration reference for parser syntax, defaults, command-line precedence and existing operational settings. Complete the default-off operational sample, including the blank HQ-password setting; distinguish specialized diagnostics and rule-derived defaults. No runtime behavior or release/migration criterion changes.

- Docs: `docs/GRAAL3D-SETUP.md`, a step-by-step guide to running the server as a 3D server (download, `config/server.txt`, the world file, regions and portals, staff editing, checking with a 5.12, troubleshooting and limits). Docs only.
