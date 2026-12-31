# Cross-Platform World of Warcraft Add-on Manager
## Architecture Draft

**Status:** Initial proposal  
**Purpose:** Working architecture document for iterative refinement  
**Target platforms:** Windows, macOS, Linux

---

## 1. Goals and design principles

Build a cross-platform desktop application for discovering, installing, updating, organizing, and removing World of Warcraft add-ons.

The architecture should:

- Share core business logic across supported operating systems.
- Isolate provider-specific APIs and download behavior.
- Treat installation and updates as safe, recoverable operations.
- Support multiple WoW installations and game flavors.
- Keep local state in a lightweight embedded database.
- Leave room for a CLI and alternative frontends.
- Avoid unnecessary distributed infrastructure.

### Recommended overall approach

Use a **modular monolith** with a reusable Rust core, a Tauri desktop shell, and a React/TypeScript frontend.

The domain and application layers should not depend on the operating system, UI framework, or specific add-on provider.

---

## 2. High-level architecture

```text
┌──────────────────────────────────────────────────────────┐
│                    Presentation Layer                    │
│                                                          │
│             Desktop UI / CLI / Future UI                 │
├──────────────────────────────────────────────────────────┤
│                    Application Layer                     │
│                                                          │
│  Add-on Management | Profiles | Game Setup | Dependencies │
│  Install / Update  | Backup   | Reconciliation            │
├──────────────────────────────────────────────────────────┤
│                       Domain Layer                       │
│                                                          │
│  Add-on | Version | Repository | Dependency | Profile     │
│  Game Installation | Package | Installation State         │
├──────────────────────────────────────────────────────────┤
│                   Infrastructure Layer                   │
│                                                          │
│  Provider Clients | HTTP | Archive | Filesystem           │
│  Database | Cache | Hashing | Logging                     │
├──────────────────────────────────────────────────────────┤
│                     Platform Layer                       │
│                                                          │
│       Windows             macOS              Linux        │
│       Paths               Paths              Paths        │
│       Detection           Detection          Detection    │
│       File operations     File operations    File ops     │
├──────────────────────────────────────────────────────────┤
│                       Local Storage                      │
│                                                          │
│              SQLite | Files | Download Cache             │
└──────────────────────────────────────────────────────────┘
```

### Layer responsibilities

**Presentation**
- Displays application state and gathers user intent.
- Does not directly manipulate game files.
- Communicates with the application layer through a defined command/API boundary.

**Application**
- Orchestrates user workflows.
- Coordinates provider lookup, dependency resolution, downloads, validation, and installation.
- Owns use cases such as install, update, remove, and switch profile.

**Domain**
- Defines core entities, value objects, and business rules.
- Does not depend on Tauri, React, SQLite, or operating-system APIs.

**Infrastructure**
- Implements persistence, networking, archive processing, checksums, and provider clients.

**Platform**
- Handles operating-system-specific discovery and filesystem behavior.
- Exposes a consistent interface to the rest of the application.

**Storage**
- Stores metadata and application state in SQLite.
- Stores downloaded archives, temporary files, and backups in managed directories.

---

## 3. Suggested technology stack

| Area | Suggested technology | Rationale |
|---|---|---|
| Desktop framework | Tauri 2 | Lightweight cross-platform shell |
| Frontend | React + TypeScript | Mature UI ecosystem |
| Backend | Rust | Safe filesystem and archive handling |
| Async runtime | Tokio | Concurrent I/O and background work |
| Database | SQLite | Embedded persistence |
| Serialization | Serde | JSON and configuration handling |
| HTTP | reqwest | Provider APIs and downloads |
| Archive handling | Rust ZIP/TAR libraries | Package extraction |
| Logging | tracing | Structured diagnostics |
| Backend tests | cargo test | Rust unit and integration tests |
| Frontend tests | Vitest | UI and frontend logic tests |

An alternative worth evaluating is **C# with Avalonia**. It may be preferable if the project team is more experienced with .NET.

### Technology decisions to validate

- Tauri 2 versus Avalonia.
- Whether a separate CLI is needed in the first release.
- Which archive formats need support.
- Whether SQLite access should use SQLx, rusqlite, or another library.

---

## 4. Core domain model

Do not model an add-on as merely a downloaded ZIP file. An add-on is a domain entity with provider identity, metadata, versions, compatibility information, and installation state.

### GameInstallation

Suggested fields:

- `id`
- `name`
- `game_flavor`
- `installation_path`
- `addon_directory`
- `detected_version`
- `platform`
- `created_at`
- `last_scanned_at`

Support multiple installations and flavors, for example:

- Retail
- Classic Era
- Classic progression
- PTR
- Beta

Do not assume all installations use the same path or directory layout.

### Addon

Suggested fields:

- `id` — internal stable identifier
- `name`
- `description`
- `author`
- `homepage_url`
- `provider_references`
- `created_at`
- `updated_at`

Provider-specific IDs should be stored separately from the internal ID. This allows multiple providers to refer to the same project where appropriate.

### AddonVersion

Suggested fields:

- `id`
- `addon_id`
- `version`
- `release_date`
- `download_url`
- `checksum`
- `game_compatibility`
- `dependencies`
- `release_notes`

### InstalledAddon

Suggested fields:

- `id`
- `addon_id`
- `game_installation_id`
- `version`
- `install_path`
- `enabled`
- `installed_at`
- `last_verified_at`

An installed add-on must also have an ownership manifest. The manifest must record:

- Package identity and installed version.
- The target game installation.
- Provider identity.
- Owned top-level folders.
- Owned files and hashes.
- Shared or embedded folders.
- Operation state.
- Last reconciliation timestamp.

Removal and updates must operate from the manifest rather than infer ownership from an add-on name or directory name. A package that owns multiple folders must record each folder explicitly.

Adopting a manually installed add-on requires an explicit user-approved ownership decision. Until adoption is confirmed, the add-on may be discovered and reported but must not be updated or removed.

### Repository

Suggested fields:

- `id`
- `name`
- `provider_type`
- `api_endpoint`
- `authentication_reference`
- `configuration`
- `enabled`

Secrets should not be stored as plaintext in the database. Use the operating system's credential store where appropriate.

### Profile

Suggested fields:

- `id`
- `name`
- `game_installation_id`
- `description`
- `created_at`
- `updated_at`

A profile should describe desired add-on state, rather than being only a copied directory.

---

## 5. Add-on provider architecture

Different sources have different APIs, metadata formats, release models, authentication requirements, and download mechanisms.

Keep these differences behind a provider interface. Provider-specific code should not leak into the package installation workflow.

### Provider interface

Illustrative Rust interface:

```rust
#[async_trait]
pub trait AddonProvider: Send + Sync {
    async fn search(
        &self,
        query: &str
    ) -> Result<Vec<AddonMetadata>>;

    async fn get_addon(
        &self,
        id: &str
    ) -> Result<AddonMetadata>;

    async fn get_versions(
        &self,
        id: &str
    ) -> Result<Vec<AddonVersion>>;

    async fn download(
        &self,
        version: &AddonVersion
    ) -> Result<DownloadArtifact>;
}
```

The exact interface should be refined once provider capabilities are understood. Some providers may not support every operation, so capability discovery or explicit unsupported-operation errors may be needed.

### Candidate providers

- **CurseForge:** project metadata, releases, and downloads subject to API and access requirements.
- **Wago:** Wago-hosted add-ons and associated metadata.
- **GitHub:** repository releases and release assets.
- **Generic/manual:** user-supplied ZIP files and custom sources.

Verify current API terms, authentication requirements, rate limits, and redistribution restrictions before committing to a provider.

### Provider registry

```rust
pub struct ProviderRegistry {
    providers: HashMap<String, Arc<dyn AddonProvider>>,
}
```

The registry should support registering providers and looking them up by provider type or identifier.

### Provider normalization

Normalize provider responses into internal types:

```text
Provider response
       |
       v
Provider adapter
       |
       v
Normalized AddonMetadata / AddonVersion
       |
       v
Application and domain services
```

Do not force provider-specific fields into the core model unless they have clear cross-provider meaning. Preserve useful provider metadata in a structured extension field where needed.

---

## 6. Installation and update pipeline

Treat installation as a transaction-like workflow, not a direct download-and-extract operation.

### Suggested workflow

```mermaid
flowchart TD
    A["User requests installation"] --> B["Resolve provider and version"]
    B --> C["Resolve dependencies"]
    C --> D["Download archive"]
    D --> E["Validate checksum and archive"]
    E --> F["Extract to temporary directory"]
    F --> G["Validate add-on structure"]
    G --> H["Back up existing installation"]
    H --> I["Replace installed files"]
    I --> J["Update database"]
    J --> K["Report success"]
    K --> L["Clean temporary files"]
    E -->|Invalid| X["Abort and report error"]
    G -->|Invalid| X
    I -->|Failure| R["Attempt rollback"]
```

### Installation requirements

**Download**
- Download into an application-managed temporary/cache directory.
- Support cancellation and progress reporting.
- Apply provider rate limits and sensible retry policies.
- Avoid loading large archives entirely into memory.

**Validation**
- Verify checksums when provided by a trusted source.
- Validate archive entries before extraction.
- Reject path traversal and paths escaping the extraction root.
- Consider limits for expanded size, file count, and compression ratio.
- Validate the expected add-on folder structure.

**Replacement**
- Extract outside the live AddOns directory.
- Preserve the previous installation until the replacement is ready.
- Use rename-based replacement where supported.
- Account for platform-specific rename semantics and cross-volume moves.
- Keep a rollback path if replacement or database updates fail.

**Database consistency**
- Record operation state and outcome.
- Maintain an operation journal so interrupted installs can be detected and recovered on next launch.
- Avoid a state where the database reports a successful version that was not actually installed.
- Treat the live filesystem and ownership manifest as authoritative for whether a package is installed. SQLite is authoritative for package metadata and operation history, but not for the only record of live files.
- Use staged replacement with the following commit order:
  1. Download and validate the archive.
  2. Extract and validate it in an isolated staging directory.
  3. Create a complete backup of the existing owned folders.
  4. Rename the staged package into the live add-ons directory.
  5. Write the operation journal as `Committing`.
  6. Atomically update the ownership manifest and version metadata.
  7. Mark the operation `Completed`.
  8. Delete staging and old backup data only after commit.
- On failure, restore the live folders from the backup, reconcile the database against the filesystem, and preserve the operation journal for inspection or retry.
- Never mark a database version successful unless the live ownership manifest matches that version.

Startup recovery must derive a state from the operation journal and live ownership checksums:

- Pending or downloading: clean up incomplete staging data.
- Committing: compare live files with the ownership manifest, then complete or roll back.
- RollingBack: retry rollback or present a manual recovery action.
- Completed: clean stale staging data and preserve the completed journal entry.

**Game-running behavior**
- Detect whether the game is running where feasible.
- Do not silently overwrite files while the game is running.
- Initially, warn the user and defer installation until the game is closed.

---

## 7. Filesystem and game detection abstraction

Game directory discovery should be a dedicated subsystem.

Illustrative interface:

```rust
pub trait GameFilesystem {
    fn detect_installations(
        &self
    ) -> Result<Vec<GameInstallation>>;

    fn get_addon_directory(
        &self,
        installation: &GameInstallation
    ) -> Result<PathBuf>;

    fn install_addon(
        &self,
        package: &AddonPackage
    ) -> Result<()>;

    fn remove_addon(
        &self,
        addon: &InstalledAddon
    ) -> Result<()>;
}
```

The interface may be split further into discovery, path resolution, and file operations if that makes testing and permissions easier.

### Platform considerations

| Platform | Considerations |
|---|---|
| Windows | Battle.net installation data, registry where useful, drive letters, custom paths |
| macOS | Application bundles, user directories, custom paths |
| Linux | Wine, Lutris, Bottles, Battle.net compatibility setups, custom paths |

Manual path selection must always be supported. Do not assume WoW was installed through Battle.net or that the launcher is present.

### Keep paths distinct

- Game installation directory.
- Add-on installation directory.
- Application configuration directory.
- Download/cache directory.
- Backup directory.

These should be separate concepts in configuration and code.

---

### Add-on scanning

The initial local scanner must detect immediately supported folder layouts and should not guess ownership when metadata is ambiguous.

Scanning rules:

- Scan only immediate child directories of the selected AddOns directory for `.toc` files.
- Parse UTF-8 and UTF-8-with-BOM `.toc` files.
- Read only the metadata fields required for the local model:
  - Title and title-localisation variants.
  - Interface or flavour compatibility.
  - Author.
  - Version.
  - Notes.
  - Dependencies.
  - Optional dependencies.
- Preserve unrecognised `.toc` fields in a structured extension or diagnostics record.
- Represent malformed metadata as a partial record with explicit scan warnings, not as silently missing metadata.
- Use file modification timestamps and hashes to avoid reparsing unchanged files when practical.
- Compare the complete live folder set against the ownership manifest on every scan.
- Report folders without `.toc` metadata as unclassified rather than matching them to an add-on.

Multi-module add-ons:

- A folder may contain one or more `.toc` files.
- Each `.toc` module belongs to the same add-on identity only when the package manifest, provider metadata, or explicit user adoption proves that relationship.
- Before the initial provider integration, expose modules as a folder group with separate module metadata and an unknown package identity.
- Never merge two folders solely because their names or titles resemble each other.

Scanned state must distinguish:

- `Managed` — installed and owned by the application.
- `Adopted` — ownership approved by the user.
- `Unmanaged` — discovered locally but not adopted.
- `Missing` — recorded by SQLite but absent from the live AddOns directory.
- `Unexpected` — present on disk but absent from the ownership manifest.

The initial version must remain read-only with respect to enablement. It may scan and display enablement metadata from future WoW configuration where that contract is implemented, but must not infer or write `.toc`, account, or character enablement state.

---

## 8. Database design

SQLite should be sufficient for the initial product. Use schema migrations from the beginning.

Suggested tables:

```text
game_installations
------------------
id
name
flavor
path
addon_path
platform
created_at
last_scanned_at

addons
------
id
name
description
author
homepage_url
created_at
updated_at

addon_provider_refs
-------------------
id
addon_id
provider_id
provider_addon_id

installed_addons
----------------
id
addon_id
game_installation_id
version
install_path
enabled
installed_at
last_verified_at

addon_versions
--------------
id
addon_id
version
download_url
checksum
release_date
compatibility_data

repositories
------------
id
name
provider_type
configuration
enabled

profiles
--------
id
name
game_installation_id
description
created_at
updated_at

profile_addons
--------------
profile_id
addon_id
policy
pinned_version

package_ownership
-----------------
id
installed_addon_id
package_identity
provider_identity
owned_path
file_hash
is_shared
operation_state
last_reconciled_at

operations
----------
id
operation_type
status
started_at
completed_at
error_code
error_message
details
```

Additional tables may be needed for dependency edges, backups, provider capabilities, and operation steps.

### Database considerations

- Use migrations and test upgrades from previous schema versions.
- Store an application schema version and a migration journal in SQLite.
- Apply migrations transactionally whenever the database engine supports it.
- Before the first write, create a backup copy of the SQLite database.
- If migration fails, start in recovery mode and expose a log and rollback option rather than partially rewriting application metadata.
- Never place the live database in a cache directory.
- Maintain separate identifiers for the application installation and the local SQLite database, so replacing an AppImage does not create a new database identity.
- Add foreign keys and useful indexes.
- Use transactions for related metadata changes.
- Avoid storing secrets in ordinary database fields.
- Keep the database as application metadata, not as the only record of what is actually on disk. Reconciliation should detect discrepancies.

---

## 9. Frontend architecture

Organize the UI around user workflows rather than backend implementation details.

### Visual and interaction direction

The desktop application should feel familiar to users of the Battle.net launcher: calm, polished, dense but readable, and organised around a selected game and its management tasks.

Use an original implementation that is inspired by the launcher’s general desktop patterns, not a visual copy or use of Blizzard trademarks, logos, artwork, fonts, or proprietary interface assets.

Apply these UX principles:

- Use a persistent dark application frame.
- Keep primary navigation in a left sidebar.
- Make the selected game installation a clear, persistent context.
- Use high-contrast dark surfaces with restrained blue accents.
- Use large, readable add-on cards or rows for discovery and installed add-ons.
- Show status, source, version, and update state clearly.
- Use progress indicators and inline status messages for downloads and installations.
- Use confirmation dialogs for destructive or shared-library operations.
- Keep secondary settings and provider configuration in a dedicated settings area.
- Prefer familiar desktop conventions over custom gestures or navigation.
- Use restrained motion and avoid decorative animation.

Do not assume that an exact Battle.net visual style is appropriate for every operating-system theme or accessibility mode. The interface must remain readable, keyboard accessible, and usable at common desktop scaling levels.

### Suggested navigation

**Dashboard**
- Selected game installation.
- Installed add-on count.
- Available updates.
- Recent activity.

**Discover**
- Search across configured providers.
- Browse add-on details.
- Select versions and compatible game flavors.
- Install add-ons.

**My Add-ons**
- Installed add-ons.
- Enable/disable controls.
- Update and remove actions.
- Version and source information.

**Profiles**
- Create and edit profiles.
- Compare desired and current state.
- Switch profiles.

**Activity**
- Download, installation, update, and removal history.
- Errors and recovery details.

**Settings**
- Game paths.
- Providers and credentials.
- Update preferences.
- Cache and backup settings.

### Suggested frontend structure

```text
src/
├── app/
│   ├── router/
│   ├── providers/
│   └── layout/
├── features/
│   ├── dashboard/
│   ├── discovery/
│   ├── addons/
│   ├── profiles/
│   ├── installations/
│   ├── activity/
│   └── settings/
├── components/
├── hooks/
├── services/
│   └── tauri/
├── stores/
└── types/
```

Suggested state management:
- TanStack Query for asynchronous backend operations and cached server/application data.
- Zustand for transient UI state.

The frontend should call typed backend commands. Avoid duplicating business rules in TypeScript.

### Backend command boundary

Define a small, explicit command API for the frontend, such as:

```text
list_game_installations
scan_installation
list_installed_addons
search_addons
get_addon_details
install_addon
update_addon
remove_addon
set_addon_enabled
list_profiles
apply_profile
get_operation_status
cancel_operation
```

The command layer should validate input and delegate to application services. It should not contain the underlying business logic.

---

## 10. Dependency management

Dependencies should be handled by a dedicated subsystem.

Example:

```text
MyAddon
 ├── LibShared
 ├── LibCommon
 └── LibWidgets
      └── LibShared
```

### Resolver responsibilities

1. Build a dependency graph.
2. Identify missing dependencies.
3. Detect circular dependencies.
4. Resolve compatible versions.
5. Distinguish required and optional dependencies.
6. Identify embedded libraries.
7. Produce an installation plan.
8. Install dependencies before dependent packages.

### Dependency types

- Required dependencies.
- Optional dependencies.
- Embedded libraries.
- External dependencies.

Embedded libraries should not automatically be treated as separately installable add-ons. The resolver needs to understand the metadata and packaging conventions used by WoW add-ons.

The dependency resolver should produce a plan without performing filesystem changes. The package manager can then execute that plan.

The plan must be explicit enough to execute safely and contain, for each step:

- Package to install or update.
- Target game installation.
- Required and optional dependencies.
- Existing package owners.
- Target folders and files.
- Embedded library conflict outcomes.
- Expected installed version.
- Rollback steps.

Before execution, the plan must detect conflicting owners for every folder and file, circular dependencies, incompatible versions, and shared-library conflicts. Where a shared library has multiple compatible candidates, the resolver must select one deterministically and record the selection.

An embedded library may satisfy a dependency only when its packaging metadata identifies it clearly. It must not be inferred solely from a folder name.

Removing a package must not remove a shared folder unless the ownership manifest proves that no other package owns it. If the plan changes an existing package or removes shared ownership, it must require explicit user approval.

---

## 11. Profiles and backups

Profiles are a potential differentiating feature.

Example profiles:
- Raid
- Mythic+
- PvP
- Leveling
- Minimal UI

A profile should express desired state:

```json
{
  "name": "Raid",
  "addons": {
    "WeakAuras": {
      "policy": "enabled"
    },
    "Details": {
      "policy": "enabled"
    },
    "Auctionator": {
      "policy": "disabled"
    }
  }
}
```

### Profile application

Implement profile switching as a reconciliation operation:

1. Read the selected profile.
2. Read current installed add-on state.
3. Compare current and desired state.
4. Produce a change plan.
5. Show the plan to the user where appropriate.
6. Apply changes.
7. Record the operation and outcome.

Profiles must clarify whether they manage enabled state, installation, removal, or pinned versions. The initial profile contract should manage enabled/disabled state, optional pinned versions, and optional “must be installed” add-ons. It must not automatically uninstall add-ons that are not described by the profile.

Profile entries must use explicit policies:

- `enabled`
- `disabled`
- `not_managed`
- `absent`

`enabled` means that the add-on should be enabled for the target game installation. `disabled` means that it should be disabled. `not_managed` means that profile reconciliation must leave current state unchanged. `absent` means that the add-on should be uninstalled if the profile owns or has otherwise adopted it.

Enabled state is stored separately for each game installation. It is application state that may require reconciliation with WoW or launcher configuration. The UI must not claim that the state is guaranteed until reconciliation confirms it. External changes must be detected and reported during scans.

### Backups

Support backups of:
- Owned add-on directories.
- Application-owned add-on configuration.
- SavedVariables, only when explicitly included by the user.

The initial backup contract:

- Every destructive managed operation creates an ownership-based rollback backup before live replacement.
- A user backup may include owned add-on directories and can optionally include configuration under the selected game installation's `WTF/` directory.
- The initial release must not include `SavedVariables` unless the user selects it explicitly for that backup.
- Default user backups must be ownership-based. Full-directory backups may be offered later with clear impact and storage estimates.
- A backup manifest must record the operation, backup timestamp, application schema version, target installation, owned paths, file hashes, and included data categories.
- Restore must operate only from the manifest and must not restore a file whose owner or destination is ambiguous.
- Before restore, compare live hashes with the backup manifest and with the package currently recorded in SQLite.
- If live files changed after the backup, stop and present a three-way decision: keep changes, replace from backup, or cancel.
- Never restore `WTF/` or `SavedVariables` when the selected game installation or account is ambiguous.
- Retain at least the latest successful rollback backup per managed package and expose retention settings and storage usage.
- Delete old backups only through an explicit retention action or a confirmed cleanup operation.

Provide restore operations and document what is and is not included in each backup.

---

## 12. Logging, diagnostics, and recovery

Treat observability as a core feature, especially because filesystem and provider failures can be difficult for users to diagnose.

Recommended capabilities:
- Structured logs with `tracing`.
- User-readable operation history.
- Download and extraction progress.
- Clear error categories.
- Exportable diagnostic bundle.
- Recovery of interrupted operations on startup.

Do not log credentials, access tokens, or sensitive user data.

Potential operation states:

```text
Pending
Resolving
Downloading
Validating
Extracting
BackingUp
Installing
Committing
Completed
Failed
Cancelled
RollingBack
RolledBack
NeedsRecovery
```

The operation state machine is defined as follows:

- Allowed transitions:
  - `Pending -> Resolving | Cancelled`
  - `Resolving -> Downloading | Failed | Cancelled`
  - `Downloading -> Validating | Failed | Cancelled`
  - `Validating -> Extracting | Failed | Cancelled`
  - `Extracting -> BackingUp | Failed | Cancelled`
  - `BackingUp -> Installing | Failed | Cancelled | RollingBack`
  - `Installing -> Committing | Failed | Cancelled | RollingBack`
  - `Committing -> Completed | Failed | NeedsRecovery | RollingBack`
  - `Failed -> RollingBack | NeedsRecovery | Pending`
  - `Cancelled -> RollingBack | RolledBack | NeedsRecovery`
  - `RollingBack -> RolledBack | NeedsRecovery`
- `Completed`, `RolledBack`, and `NeedsRecovery` are terminal workflow outcomes. A user retry creates a new operation rather than mutating a terminal operation.
- A failure before live filesystem replacement must clean staging data and leave ownership unchanged.
- A failure after live replacement begins must enter `RollingBack` and restore the previous ownership manifest and folders.
- `Cancelled` is terminal only after cancellation has been propagated or confirmed. Cancellation has no guaranteed rollback semantics; the operation journal determines recovery.
- `NeedsRecovery` means the system could not determine a safe result. It must never be retried automatically without confirming live folders and ownership hashes.

The state machine must be persisted with timestamps and a monotonic step identifier. Every filesystem or database commit must record the operation step before changing state.

On startup:

- `Pending`, `Resolving`, `Downloading`, `Validating`, and `Extracting` may clean staging data and remain failed with no live changes.
- `BackingUp`, `Installing`, `Committing`, and `RollingBack` must reconcile live ownership hashes before choosing complete or rollback.
- `Failed` and `Cancelled` must determine whether a rollback is required before presenting them as resolved.

---

## 13. Security and reliability

The application processes archives from external sources and writes into user-selected directories. Treat both operations as security-sensitive.

### Archive safety
- Prevent ZIP path traversal.
- Reject absolute paths and paths escaping the destination.
- Apply limits to file count and expanded size.
- Reject symbolic links, hard links, Windows junctions, and reparse points.
- Reject Windows reserved names and invalid or ambiguous filename encodings.
- Reject duplicate canonical paths.
- Avoid blindly trusting archive directory names.
- Never execute downloaded files.

The same validation policy must apply to ZIP and TAR archives. Extraction must use an allowlist of regular files and directories, canonicalize paths before writing, and reject entries that escape or overwrite the staging root.

The application must define default limits for:

- Expanded size.
- File count.
- Compression ratio.
- Single-file size.
- Package root depth.

Provider responses must not be allowed to change these limits. Conservative application settings may expose them to an administrator or advanced user, but provider metadata must remain untrusted.

### Network safety
- Use HTTPS where supported.
- Validate provider responses.
- Apply timeouts and retry limits.
- Respect provider rate limits and terms.
- Avoid logging authentication data.

### Filesystem safety
- Require explicit user selection or confirmation for ambiguous paths.
- Avoid deleting files not owned by the manager.
- Preserve backups before destructive operations.
- Detect unexpected files and directory changes.
- Make cancellation and rollback behavior explicit.

### Reliability
- Test interrupted downloads and installs.
- Test disk-full and permission-denied scenarios.
- Test corrupted archives.
- Test concurrent operations targeting the same installation.
- Serialize or coordinate conflicting writes to a given game installation.

The initial implementation must use an installation-specific process-wide lock. A lock must include the target installation and operation identifier and must be held while staged replacement and database commit are in progress.

The application should also use an operating-system-backed lock while committing changes when supporting multiple application instances. Lock acquisition, ownership, and expiry must be explicit and machine-readable.

Before commit, recheck the live filesystem and abort if it contains unexpected changes or ownership can no longer be proved. A stale lock must not block startup recovery indefinitely.

Concurrent modification by WoW or another add-on manager is not supported unless it can be detected and reconciled. The application must not silently overwrite files in that case.

---

## 14. Suggested repository structure

```text
wow-addon-manager/
│
├── apps/
│   ├── desktop/
│   │   ├── src/
│   │   └── src-tauri/
│   │
│   └── cli/
│
├── crates/
│   ├── domain/
│   │   ├── addon/
│   │   ├── game/
│   │   ├── repository/
│   │   ├── profile/
│   │   └── dependency/
│   │
│   ├── application/
│   │   ├── install/
│   │   ├── update/
│   │   ├── remove/
│   │   ├── profile/
│   │   └── dependency/
│   │
│   ├── infrastructure/
│   │   ├── database/
│   │   ├── archive/
│   │   ├── download/
│   │   ├── filesystem/
│   │   └── logging/
│   │
│   ├── providers/
│   │   ├── curseforge/
│   │   ├── wago/
│   │   ├── github/
│   │   └── generic/
│   │
│   └── platform/
│       ├── windows/
│       ├── macos/
│       └── linux/
│
├── migrations/
├── docs/
└── tests/
```

This is a logical structure, not a requirement to create every crate immediately. Start with a manageable workspace and split crates when the boundaries are clear.

The CLI can be added later while reusing the same application and domain layers.

---

## 15. Development roadmap

### Phase 1 — Foundation
- Set up the Rust workspace and Tauri application.
- Build the basic frontend shell.
- Implement SQLite and migrations.
- Support manual game path configuration.
- Detect and scan local add-ons.
- Support multiple game installations in the data model.

**Milestone:** The app can identify a WoW installation and display locally installed add-ons.

### Phase 2 — Local add-on management
- Install from a local ZIP.
- Remove add-ons safely.
- Enable/disable add-ons.
- Add backup and rollback foundations.
- Implement operation history and logs.

**Milestone:** Users can manage local add-ons without a remote provider.

### Phase 3 — Remote providers
- Implement the first provider.
- Add search and discovery.
- Fetch version and compatibility metadata.
- Download and install remote releases.
- Add the provider registry and normalized metadata.

**Milestone:** Users can discover and install add-ons from a supported provider.

### Phase 4 — Advanced management
- Add update checks.
- Add dependency resolution.
- Add profiles.
- Improve multi-installation workflows.
- Add background checks and notifications.

**Milestone:** The app can manage a user's add-on setup across installations and profiles.

### Phase 5 — Distribution and polish
- Produce an AppImage for Linux as the first release package.
- Add Windows and macOS packages after the Linux release flow is stable.
- Add Linux `.deb` and `.rpm` packages if native package distribution is required later.
- Add application update support.
- Improve diagnostics and recovery.
- Add accessibility and localization.
- Test platform-specific installation and upgrade paths.

**Milestone:** A stable cross-platform release.

### Linux/AppImage release

AppImage is the first end-user distribution format. It is appropriate for an initial Linux release because it requires no administrator installation and can run on multiple distributions.

The Linux release process must:

- Build with Tauri and bundle the application runtime in a single AppImage.
- Sign the AppImage and publish a checksum for verification.
- Publish a desktop entry and application icon through AppImage integration where supported.
- Do not require elevated permissions.
- Follow XDG application locations:
  - Configuration: `$XDG_CONFIG_HOME/wow-addon-manager/`, with `~/.config/wow-addon-manager/` as the fallback.
  - Persistent data and SQLite: `$XDG_DATA_HOME/wow-addon-manager/`, with `~/.local/share/wow-addon-manager/` as the fallback.
  - Cache downloads and staging: `$XDG_CACHE_HOME/wow-addon-manager/`, with `~/.cache/wow-addon-manager/` as the fallback.
  - Backups: under the persistent data directory, in `backups/`, so cache cleanup cannot remove restore points.
  - Logs: under the persistent data directory, in `logs/`, unless the operating system provides a managed application log location.
- Create all application-owned directories with owner-only permissions where supported.
- Use resolved absolute paths consistently. Never infer application directories from the AppImage mount location.
- Preserve configuration, database, logs, and backups across AppImage replacement or removal; AppImage updates must not migrate or delete application data.
- Treat an XDG variable that is empty or not absolute as invalid and fall back to the standard XDG location.
- Store credentials in the operating system credential store, not in configuration or SQLite.
- Use the operating system credential store for provider credentials.
- Support both AppImageLauncher integration and direct execution of the downloaded file.
- Make desktop integration optional; the application must remain usable when launched directly.
- Document that AppImage updates are application replacement steps and must not affect game add-ons or application backups.

End-user Linux installation:

1. Download the AppImage.
2. Optionally verify its checksum.
3. Mark the file executable or launch it through a file manager that supports AppImage.
4. Launch the application directly or through optional desktop integration.
5. Complete first-run setup and select the WoW installation manually or through supported launcher environments.
6. Select or confirm the AddOns directory.
7. Run an initial local scan before configuring remote providers.

First launch must not write into the game directory or external configuration until the user confirms a game installation and explicitly starts an operation.

---

## 16. Key architectural decisions

| Decision | Initial recommendation |
|---|---|
| Architecture | Modular monolith |
| Backend | Rust |
| Desktop UI | Tauri 2 + React |
| Persistence | SQLite |
| Provider integration | Adapter interface and registry |
| Installation | Transactional, recoverable pipeline |
| Game detection | Platform-specific adapters |
| Add-on identity | Internal ID plus provider references |
| Updates | Background checks, user-controlled installation |
| Profiles | Desired-state configuration |
| Distribution | Native packages per OS |
| Initial Linux distribution | AppImage |
| CLI | Future client of shared core |

---

## 17. Highest-priority design questions

The initial implementation baseline resolves the following decisions. Items not marked as an initial decision remain deferred until their enabling feature is implemented.

### Product scope
1. The first release is primarily a local manager. Remote discovery is not in Phase 1.
2. The scanner initially supports Retail, Classic Era, and Classic progression folders using interface compatibility metadata. PTR and Beta are treated as compatible if the installation can be selected and scanned.
3. The CLI is deferred. The Rust core must remain reusable for a later CLI.

### Provider support
4. No remote provider is used by the initial implementation. Provider selection occurs after local scanning is stable.
5. Provider research must characterize API terms, authentication, rate limits, redistribution, and API stability before provider implementation.
6. Arbitrary repositories are deferred.

### Installation behavior
7. The initial release discovers and adopts manually installed add-ons only through explicit approval.
8. Multi-module folders remain an explicit module group until a provider or user adoption supplies a package ownership relationship.
9. Managed installation and update operations are deferred while the game is running. The initial local scanner remains read-only and may run while the game is open.
10. Duplicate providers and folder conflicts are not resolved automatically. The initial implementation reports ambiguity and requires a package identity decision.

### Profiles and state
11. Profiles are deferred. The initial profile contract may manage enabled state, pinned versions, and explicitly required add-ons, but must not automatically remove unrelated add-ons.
12. SavedVariables are excluded from default backups and included only through explicit opt-in.
13. Every profile is scoped to one game installation.

### Platform support
14. Linux support initially covers native Wine, Lutris, and Bottles installations that expose an accessible Windows-style AddOns directory. The exact launcher integration is detected only through explicit path validation.
15. Automatic detection is a convenience; manual path selection is always available and is the primary contract.

---

## 18. Core recommendations

The most important boundaries to preserve are:

1. **Provider system:** Knows where add-ons come from and how their metadata and releases are retrieved.
2. **Package manager:** Knows how to download, validate, install, update, and remove packages safely.
3. **Game integration:** Knows where game installations and add-on directories are located.
4. **Application layer:** Coordinates user workflows without owning provider or filesystem implementation details.
5. **Domain layer:** Defines the concepts and rules independently of the UI and infrastructure.

Build these as independently testable modules.

Avoid microservices. A desktop add-on manager does not need distributed infrastructure for its core responsibilities.

Design the backend as a reusable library so a CLI or alternative frontend can be added without rewriting add-on management logic.

---

## 19. Initial implementation slice

A practical first vertical slice:

1. Launch the desktop app.
2. Let the user select a WoW installation directory.
3. Detect and validate its AddOns directory.
4. Scan installed add-on folders and `.toc` metadata.
5. Display managed, adopted, unmanaged, missing, and unexpected add-ons.
6. Persist the installation and scan metadata in SQLite.
7. Rescan and reconcile changes on demand.
8. Export a redacted diagnostic log.

This slice validates the frontend/backend boundary, platform path handling, domain model, and persistence before remote providers or complex installation workflows are introduced.

Acceptance criteria:

- The AppImage launches without elevated privileges on a supported Linux distribution.
- First launch creates the configuration, database, cache, backup, and log directories using the XDG rules.
- A manually selected directory is accepted only after it contains an accessible AddOns directory.
- Selecting no directory or an invalid directory produces a clear error and leaves application data and game files unchanged.
- The scanner finds no add-ons and reports an empty state without error for a valid empty AddOns directory.
- Each discovered folder is classified or reported as unclassified; the UI never silently adopts or removes it.
- Valid, BOM-prefixed, and malformed `.toc` files are handled predictably.
- A repeated scan produces stable add-on identities and no duplicate records.
- Added, removed, modified, and missing folders are reflected by reconciliation.
- SQLite persistence survives application restart and AppImage replacement.
- AppImage replacement does not modify a selected game installation or application backup.
- An exported diagnostic bundle excludes credentials, access tokens, absolute user names where not operationally necessary, environment secrets, and provider configuration secrets.
- The UI supports keyboard navigation, visible focus, and standard desktop text scaling.
