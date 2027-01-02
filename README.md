# WoW Add-on Manager

Cross-platform desktop add-on manager for World of Warcraft. The Linux AppImage supports local add-on management, GitHub and CurseForge discovery, and provider release checks.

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

- Local AddOns directory selection with custom installation names, assigned game flavours, and renaming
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
- Open **Providers** to reorder GitHub and CurseForge. The order is saved in SQLite and is used for discovery and matching unmatched local add-ons. GitHub is first by default and uses the public API without a token; anonymous API rate limits apply.
- Search uses the first provider with results. GitHub combines public repository results with a Lua search unless a language is specified. It ranks WoW topics, WoW mentions and Lua, then checks up to three leading repositories for .toc files and uploaded ZIP releases. Repositories without any WoW, Lua or .toc signal are omitted. Optional checks may be skipped if GitHub limits requests. Ranking does not guarantee compatibility. Provider errors are reported rather than treated as empty results.
- View provider-reported release and game-version metadata. Search returns at most 50 results. GitHub lists the newest 50 releases; CurseForge projects with more than 500 releases cannot currently be fully listed.

### Local matching and release checks

At launch, WAM refreshes each installation’s local inventory and checks provider releases in the background. Add-ons with newer comparable releases appear first in both grid and list views. **View update** opens the matched project’s releases in Discover. Rescan saves the local inventory first, then checks provider metadata. Use **Enabled for scans** under **Providers** to exclude a provider from matching and pause checks for its saved matches without affecting Discover. Each unmatched folder tries enabled providers in priority order, stopping at its first verified match. Matching uses explicit top-level TOC headers, not folder or title guesses:

- GitHub: `## X-GitHub: owner/repository` (or an HTTPS GitHub repository URL), or `## X-Repository: https://github.com/owner/repository`.
- CurseForge: `## X-Curse-Project-ID: 12345`.

Folders without these references remain unmatched. Conflicting or malformed references are reported and do not fall through to a lower-priority provider. A missing project or absence of a published stable release allows fallback; authentication, network and rate-limit errors do not. GitHub repository redirects are not followed.

The matched provider and project ID are saved in SQLite. Later rescans check only that provider, regardless of changes to the priority order. Matches survive restarts and managed enable/disable operations. **Clear provider match** on an add-on allows its next scan to match using the current priority. If its declared project changes, the saved match must be cleared explicitly.

Add-on cards show the latest reported stable release and retain the last successful metadata if a check fails. CurseForge checks page through the newest files until they find a published stable release; reaching the ten-page safety limit is reported as an error, not a missing project. Release checks select the latest stable file for the assigned game flavour where metadata identifies it. Local scan results and successful matches remain saved when other provider checks fail. Requests for folders sharing a project are reused within a scan; provider-wide credential, network and rate-limit failures stop further calls to that provider for that scan. Changing add-ons or provider settings during a check discards its pending metadata; rescan to retry.

### Provider updates

In Discover, open a GitHub or CurseForge result’s releases with a WoW installation selected. WAM uses declared GitHub references when available. It can also suggest a local match when an installed folder has the exact repository name, including companion folders identified by `X-Part-Of` or matching folder prefixes and required dependencies. Name-based matches require confirmation of the GitHub project before updating. WAM compares published stable GitHub tags with installed numeric TOC versions (for example `v1.2.3` and `1.2.4`). Current and older releases are identified. Newer releases show an **Update** action for each uploaded ZIP asset. GitHub ZIP labels and CurseForge game versions identify compatible releases and assets. Unknown compatibility is shown explicitly and can be reviewed manually. Downloaded ZIP TOC interface metadata is checked before a provider update replaces files for a known live client flavour.

CurseForge updates use the installed add-on’s `X-Curse-Project-ID` or saved CurseForge match and compare stable file versions from the release name or ZIP filename with the installed TOC version. The **Update** action appears when the provider permits distribution and supplies a downloadable ZIP.

Updates require a ZIP with exactly the matched installed add-on folders and matching release TOC versions. WAM validates the download, stages the new files, saves backups, and replaces the existing folders. Successful updates appear in Activity and can be rolled back. Managed enable/disable state and unmanaged folder ownership are preserved. Unrecognized or incomparable versions require a manual ZIP update. New remote installations, exact game-build compatibility checks, and dependency resolution are not implemented.

### Game flavours

Each installation has a persisted flavour. When adding an installation, WAM suggests a flavour from its standard WoW directory name and allows it to be changed before saving. Existing installations are migrated using the same directory conventions, with Retail as the fallback for custom paths. The selected installation's **Game flavour** control allows correcting the assignment and triggers a new release check.

Retail, Classic Era, Classic Progression, specific Classic expansions, Forever, PTR, and Beta are supported. Compatibility is determined at the flavour level, using provider metadata and common ZIP labels. Unknown compatibility is shown for manual review.
