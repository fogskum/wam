# WoW Add-on Manager

Cross-platform desktop add-on manager for World of Warcraft. Phase 1 is a local-only Linux AppImage that can select an AddOns directory, scan local `.toc` metadata, persist installations, reconcile rescans, adopt discovered folders explicitly, and export redacted diagnostics.

## Development

Frontend tests require Node.js 20.19+, 22.12+, or 24+.

```sh
npm install
npm run dev
npm run build
```

The Rust core and desktop commands run with:

```sh
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
```

## Linux AppImage

Install the Fedora Tauri development dependencies:

```sh
sudo dnf install gtk3-devel webkit2gtk4.1-devel libappindicator-gtk3-devel librsvg2-devel patchelf
```

Build the AppImage:

```sh
npm run tauri -- build --bundles appimage
```

The bundle is written to `apps/desktop/src-tauri/target/release/bundle/appimage/`.

## Phase 1 scope

- Local AddOns directory selection with custom installation names and renaming
- Immediate-child folder and `.toc` scanning
- SQLite persistence
- Adoption and reconciliation
- Grid and list add-on layouts with independent scrolling
- Redacted diagnostic export

Remote providers, installation, removal, enablement writes, profiles, dependencies, archives, and backups are intentionally not implemented in this phase.

## Phase 2 scope

- Local ZIP installation with staged extraction and archive safety checks
- Managed package ownership and explicit folder associations
- Enable and disable operations for managed folders
- Safe removal with retained backups
- Operation history and rollback
