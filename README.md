# WoW Add-on Manager

Cross-platform desktop add-on manager for World of Warcraft. The initial Linux AppImage supports local add-on management and CurseForge discovery.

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

Install the Fedora Tauri and credential-store development dependencies:

```sh
sudo dnf install gtk3-devel webkit2gtk4.1-devel libappindicator-gtk3-devel librsvg2-devel patchelf dbus-devel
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

Phase 1 does not include remote providers or package management.

## Phase 2 scope

- Local ZIP installation with staged extraction and archive safety checks
- Managed package ownership and explicit folder associations
- Enable and disable operations for managed folders
- Safe removal with retained backups
- Operation history and rollback

## Phase 3 — discovery in progress

- Add a CurseForge API key in Discover; the key is stored in the operating system credential store. On Linux, an accessible D-Bus Secret Service is required.
- Search uses the first implemented provider with results. CurseForge is currently the only provider; Wago is not yet implemented. Provider errors are reported rather than treated as empty results.
- View provider-reported release and game-version metadata. Search returns at most 50 results; projects with more than 500 releases cannot currently be listed.

Remote downloads and installation are not yet implemented. The existing local installer needs a recovery-safe installation boundary before it can safely be used for remote packages. Automatic compatibility checks, updates, and dependency resolution are also not implemented.
