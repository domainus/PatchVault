# PatchVault

Cross-platform **Decky Loader** (SteamOS / Steam Deck) and **Millennium v3** (Desktop Steam on Linux, macOS and Windows) plugins for installing, updating, and cleanly rolling back 18+ patches for owned Steam games—covering **Shiravune / Johren**, **Kagura Games**, **JAST USA**, **NekoNyan**, **Denpasoft**, **MangaGamer**, subscribable JSON patch feeds, and your own public **GitHub** patch repositories.

## Install

Download a package from [Releases](https://github.com/domainus/PatchVault/releases). For Steam Deck, enable developer mode in Decky Loader and install the Decky ZIP from a local file. For desktop Steam, install the Millennium v3 `.star` package through Millennium. Use the package for the UI you run. No game or publisher patch files are included.

In Decky v0.1.12 and later, open **Quick Access → Decky → PatchVault → Plugin updates** to check for new releases, read release notes or select a previous version. PatchVault checks at startup and every six hours. Confirm the installation in Decky. Downgrading below v0.1.12 removes this feature.

On SteamOS, desktop Linux and macOS, PatchVault reads UniFiDeck v3’s `games.map` and `shortcuts_registry.json` for local Windows games. It requires matching shortcut IDs and an executable under the registered working directory. PatchVault uses the executable folder. Launch a game through Steam first to create its compatibility prefix. Linux uses UniFiDeck’s compatdata link. On macOS, select NotProton in Steam’s Compatibility settings before running Windows installers. Shortcut matches require review because a different store edition can have different files.

## One-click discovery

Right-click an installed Steam game or open its gear menu. For games without a receipt, PatchVault searches as the menu opens and combines results with cached catalog entries. Select **Install** for a single eligible match. **Review patches** opens the game dialog for alternatives, append installers, or uncertain results. **Refresh matches** also refreshes configured feeds, GitHub subscriptions and signed-in JAST accounts.

The lookup sends the selected title to Internet Archive and the AppID to the Steam Store. It also sends the AppID to VNDB when enabled. It does not upload the library. To identify existing patches it may fetch up to 256 KiB per ZIP, including the entire file for smaller ZIPs. Results are cached separately from subscriptions for six hours, or five minutes for empty or incomplete results.

PatchVault downloads [NekoNyan’s Steam patch list](https://patches.nekonyansoft.com/) and matches the exact Steam AppID locally. It lists direct ZIP, 7z and RAR downloads from the publisher’s CDN. It skips external download pages and standalone updates. For a loose `adult.dat` with text instructions, PatchVault requires a single Unity `_Data` folder. Run `python3 tests/live_nekonyan.py` after a release build to test Aokana in a temporary library (about 259 MB to download).

Archive.org one-click installation requires matching game and patch names on the item and archive, plus a filename-specific SHA-256 sidecar. The mirror checksum checks file integrity. It does not authenticate the uploader. PatchVault rejects executable and script payloads, unexpected file types, and collisions with existing files in this flow. Updates recheck the selected mirror. New mirror URLs require review.

Steam publisher metadata and VNDB can independently identify Shiravune titles. PatchVault requires a unique matching title and a single ZIP on the publisher’s site. Check language and save compatibility first. A publisher download has no independent checksum.

### Publisher browser checks

**Kagura Games.** Decky and Millennium use the English Steam title and publisher to check for releases when you open a game. New titles can match without a bundled entry. The 222 English downloads in `core/src/kagura.tsv` provide known filename patterns and an offline fallback. The index contains AppIDs, byte counts and publisher paths. No installers are bundled. Check the filename, size and edition before you choose **Download and run installer**. The combined Curse of Kubel release requires confirmation that you installed the expansion. For an unlisted title, PatchVault tries the publisher page and standard English filenames. **Check for updates** checks the index, the publisher page and likely next revisions when the page is unavailable. A DLC with a Steam parent links to the installed base game separately.

PatchVault checks the downloaded size against the index. Ambrosia v1.07.0, Summer Memories v3, Demons Roots v1.03 and Yoru ga Kuru! v1.05 also have recorded SHA-256 hashes and can reuse matching files in Downloads. A size or header check alone cannot authenticate an installer. To check publisher file headers and sizes, run `python3 tests/live_kagura.py 1078350 1227890` or omit the IDs to check the whole index.

**Local installers.** PatchVault lists completed English installers with matching filenames in Downloads. Only choose **Run local installer** if you trust the file and have checked the edition. Filename matching cannot verify authenticity. Use **Import** for other names or locations.

**Browser fallback.** Direct installation never opens Firefox automatically. For an unlisted game, choose **Verify in Firefox and install** on Decky if you want to complete publisher verification. Millennium offers a publisher link and manual import. Install missing Firefox or Protontricks tools from Quick Access under **Patch tools**. Decky shows recognized English Firefox first-run terms in Steam and waits for your choice. Other browser controls may require a mouse or keyboard. Decky temporarily enables desktop accessibility to read the official product tab and restores its previous setting. It accepts one game-specific English installer from the publisher’s download server. Check the edition and back up your saves before running any installer. Review the license in Steam when prompted.

**Installer cleanup.** Enable **Delete installers after setup** in Library to remove PatchVault’s staged copies after a successful background installation with verified output files. Use **Delete installer** to do this once for a verified patch. Original downloads, installed files and update receipts remain. Temporary archives are already cleaned up automatically.

**Background setup.** PatchVault recognizes Inno Setup and NSIS by their file signatures and requests silent setup in the Steam game directory. On Linux it uses Protontricks with the game’s app ID unless an exception is listed below. Custom installers may show windows or ignore switches. Use **Open wizard** for manual setup. Check the game before retrying an unverified install.

**Dead of the Brain.** PatchVault finds the Windows patch on the [official site](https://deadofthebrain.com/). With 7-Zip installed it extracts the data directly, checks the game identity, Steam app ID and publisher hash prefix, and installs `patches/uncut.rpa`. This also works with the native Linux game without a Proton prefix.

**Yoru ga Kuru! EN v1.05 on Decky.** Install Proton 9.0 and Steam Linux Runtime 3.0 (sniper) from Steam’s Tools library. Review the license in Steam. Choose **Agree and install** to proceed or **Decline** to cancel. Keep the dialog open and the Deck awake. This installer runs in a temporary prefix because its wizard stalls under Proton Experimental. The game keeps its own prefix. PatchVault checks the installed script, patch archive and version file before showing **Installation verified**.

**Demons Roots EN v1.03 on Decky.** After reviewing and accepting Kagura’s license, you can opt into background setup for the exact installer tested here. Save its SHA-256 digest in `demons-roots-eula.sha256` in PatchVault’s Decky settings directory. Remove the file to revoke consent. Saved consent applies only to Steam app 1933660 and the official English file with digest `ef78cac8e459f08943860097cb06f266f211798d36d550c8dd59fab5ee4cc379`. It checks that the wizard points to the same directory as Steam. Other versions require a separate review. The installer still creates windows under Proton, so keep Steam awake until setup finishes.

For Kagura Games, Denpasoft, JAST USA, MangaGamer and Johren, a publisher link can lead to a product, search, or account page. A site link alone does not confirm that a patch exists. Use **Open browser** on the publisher row or paste an HTTPS link under **Import** and select **Open browser**. Complete the browser check or sign in there, then save the patch to Downloads. Your browser uses its own cookies. PatchVault does not read them.

Return to **Import** and check the filename, size, game and edition before choosing **Import**. While this view is open PatchVault checks for new archives and Windows installers for ten minutes. **Recent downloads** lists up to twelve matching files from the past hour. Files can come from any application. If you use a different folder or Gaming Mode cannot launch a browser, download in Desktop Mode and use the local path. Windows installers still require a separate launch. Browser imports track the local file for updates.

Run `python3 tests/live_sources.py` after a release build to check Steam publisher discovery with VNDB disabled. This test uses a temporary library and does not install patches.

### Patches installed outside PatchVault

Open an installed game's patch menu to check for an existing installation. For a game without a receipt, PatchVault checks matching public ZIPs from the catalog, GitHub release links, Internet Archive, or Shiravune. Local ZIP entries also work. Shiravune detection uses Steam or VNDB and queries the publisher index. No background scan sends your whole library to these services.

Detection compares paths, sizes, and ZIP CRCs for every file, then records local SHA-256 hashes in a receipt. This identifies a matching layout and does not authenticate the source. A partial match needs review. ZIP64, large central directories, and custom layouts need a catalog fingerprint or a selected package. An older release whose files differ from the available ZIP cannot be identified reliably.

The game dialog checks detected patches for updates when opened. Select Update to apply a new version. Updates check for local edits and back up the manual version before replacement. PatchVault cannot restore unpatched files it never had. After the first update, rollback restores the previous manual files.

### Windows installers and archives

Open **Manage Patches** and select a local file or a publisher link. PatchVault reads ZIP, 7z, TAR and TAR.GZ directly. CAB, self-extracting archives and TAR compressed with XZ, Bzip2 or Zstandard use a compatible 7-Zip CLI on PATH. RAR uses UnRAR or a RAR-capable 7-Zip. Encrypted archives need manual extraction.

PatchVault can compare a local catalog archive with the game folder. For remote formats without a readable ZIP index, comparison happens after you select the download. If all files already match, PatchVault tracks the existing copy. An ordinary data overlay supports backup and rollback.

PatchVault stages interactive EXEs and bundled companion files together. Standalone Visual Patch installers run beside the game executable so they can find their target. Choose **Run installer** only for trusted files. Windows launches the program directly. Linux requires Protontricks (native or Flatpak), an existing game prefix and an unprivileged Steam session. Launch the game once to initialize the prefix. PatchVault passes the selected game’s Steam AppID to `protontricks-launch` so setup can read the game’s Windows registry and virtual C: drive. If multiple Steam libraries have prefixes for that AppID, Protontricks can select the most recently modified one. Custom launch-option prefixes may require manual setup. After downloading an installer update, run the new installer to apply it. Removing an installer only removes the staged files. Use the publisher’s uninstaller for external changes.

To recognize installer output automatically, add an `installed_sha256` object under `install_rules` in the catalog. Map each relative game file path to its expected 64-character SHA-256 digest for this release. All listed files must match. Without these hashes PatchVault tracks the installer version and labels the installation unverified.

### Test discovery locally

Run `python3 tests/installer_formats.py` with the release core built, MinGW, tar, its compression tools, RAR and 7-Zip installed. This offline test uses its own temporary library and a recording launcher.


After building the Linux core and copying it to `plugins/decky/bin/`, run `python3 tests/live_discovery.py` from the repository root. The test uses the Decky adapter with a temporary Steam library. It downloads the Baldr Sky patch twice (about 201 MiB total) to check both a file conflict and a clean installation. It checks the receipt, mirror update status, and rollback. It requires Internet Archive access and leaves the real Steam library untouched.

## Architecture

- **`core/` (`patchvault-core`)** — Shared Rust CLI & JSON-RPC engine (zero external dynamic libraries beyond libc/libm):
  - Auto-discovers all Steam libraries (`libraryfolders.vdf`, including Steam Deck SD cards) and installed games (`appmanifest_*.acf`).
  - **Hybrid Patch Sources**:
    - Subscribable GitHub/HTTPS JSON catalog feeds (`catalog/schema.json`).
    - Auto-discovery of your public GitHub repos (by username + `patchvault` topic or explicit `owner/repo` list, reading `patchvault.json` and/or latest GitHub Release assets).
    - Direct URL resolver with publisher-aware defaults (Kagura Games, Shiravune/Johren/patch.moe, JAST USA, NekoNyan, Denpasoft, MangaGamer, GitHub).
    - **Paid Storefront Sign-In**:
      - **JAST USA**: Native email + password sign-in against `app.jaststore.com/api/v2/shop/customers/token` (stores only JWT + refresh token in `credentials.json` with `0600` permissions; never stores plaintext passwords), syncs your owned JAST patch library, matches titles to owned Steam games, and generates signed download links on demand.
      - **Johren / Shiravune, Denpasoft, MangaGamer, Custom & GitHub PAT**: Secure `0600` session cookie / bearer token storage attached automatically when downloading from matching storefront domains.
    - **VNDB API v2 Lookup**: Queries `api.vndb.org/kana/release` by Steam AppID to surface known 18+ / uncensor releases and producers.
    - **Local Archive Import**: Import an archive, Windows installer, loose file or folder with the same backup & rollback tracking.
  - **Non-Destructive Install, Rollback & Updates (All Methods)**:
    - Preserves game root subdirectories (`www/`, `game/`, `data/`, `BepInEx/`, etc.) while smart-stripping single wrapper folders.
    - Backs up any overwritten or deleted original files into `<game_dir>/.patchvault/backups/<patch_id>/` and tracks SHA-256 hashes + Steam `buildid` + source provenance in `<game_dir>/.patchvault/receipts/<patch_id>.json`.
    - Detects proxy DLLs (`version.dll`, `d3d11.dll`, `winmm.dll`, etc.) and surfaces `WINEDLLOVERRIDES` launch option hints for Proton/SteamOS.
    - **Check & Update Across All Methods** (`check_updates`, `update_patch`, `update_all_patches`): checks refreshed catalog feeds, live GitHub Release tags/assets, JAST USA account revisions, Direct URL HTTP `HEAD` (`ETag` / `Last-Modified` / `Content-Length`), and local archive SHA-256 changes. Updating cleanly restores the original unpatched Steam backups first, removes stale files from the old patch version, and applies the new version so rollback always returns to pristine Steam files.
- **`packages/shared/`** — Shared TypeScript contracts, Steam `LibraryContextMenu` hook (injects **"18+ Patch"** directly into every game's right-click & Gear Cog menu), native Steam `ModalRoot` per-game dialog, and native `PanelSection` settings view (zero custom CSS overrides, so it inherits native Steam, CSS Loader, and Millennium themes automatically).
- **`plugins/decky/`** — Decky Loader plugin (`@decky/api`, `@decky/ui`, thin `main.py` calling `bin/patchvault-core`): right-click/Gear Cog per-game menu + native Steam modal + QAM settings.
- **`plugins/millennium/`** — Millennium v3 Starlight plugin (`millennium.toml`, `backend/*.lua` using `@ffi`, native `millennium` UI + `LibraryContextMenu` hook + Steam Store webview badge preload), bundling `patchvault-core` inside `resources/bin/` and unpacking it automatically at runtime.

## Local Build

```bash
# 1. Build & test the shared Rust core
cargo test
cargo build --release

# 2. Stage binary & build Decky Loader plugin
mkdir -p plugins/decky/bin
cp target/release/patchvault-core plugins/decky/bin/patchvault-core
x86_64-w64-mingw32-gcc -Os -Wall -s -municode core/helpers/installer.c -o plugins/decky/bin/installer.exe
(cd plugins/decky && pnpm install && pnpm run typecheck && pnpm run build)

# 3. Stage binary & build Millennium v3 (.star) plugin
mkdir -p plugins/millennium/resources/bin
cp target/release/patchvault-core plugins/millennium/resources/bin/patchvault-core
cd plugins/millennium && mkdir -p dist && bun install && bun run build --release
```

### macOS builds

The release workflow combines Apple Silicon and Intel binaries with `lipo` and stages the signed result as `plugins/millennium/resources/bin/patchvault-core-macos` before packing the plugin on Linux. The Mac core also works standalone. Run `cargo build --locked` and `python3 tests/macos_unifideck.py target/debug/patchvault-core` on macOS to exercise discovery, installation and rollback in a temporary library.

PatchVault looks for 7-Zip on PATH and in the standard Homebrew directories. Python installers require Apple’s Command Line Tools and `sandbox-exec`. They run against a disposable copy, with read-only access during verification. Windows installers run through the selected NotProton tool in the game’s existing prefix. Decky-specific wizard automation remains Linux-only.

## Publishing Your Own Public GitHub Patches

When you open a game, PatchVault checks public projects from the PatchVault repository owner and subscribed GitHub users. It matches titles locally, including UniFiDeck shortcuts. Public release metadata is cached for an hour. Refresh the game to check sooner. A repository named `my-game-enhancement-patch` with a unique release archive can appear under **My Game** without a manifest. For one-click installation without a manifest, publish one ZIP as the only installable release asset. Use the same repository for updates. Put files at their game-relative paths inside the ZIP, for example `Data/Scripts.rvdata2` and `tr_scaler.dll`. GitHub supplies the SHA-256 digest. PatchVault checks it before installation. A matching game can use **Install** or **Update**, including when the previous version used Python. Multiple installable assets require an explicit asset pattern. Other title-only matches show **View release** unless they use a compatible Python installer.

GitHub API limits apply separately to signed-in and anonymous requests. During a cooldown, PatchVault checks public GitHub pages for releases and their asset checksums. Private releases may need to wait until the API resets. If PatchVault cannot verify the release, it leaves the installed patch in place and reports the failed check.

### Python setup on Linux and SteamOS

Include a command like `python3 setup_game.py /path/to/game` in the release notes or set `"install_rules": {"python_installer": "setup_game.py"}` in the manifest. Publish a SHA-256 in the manifest or use a release asset with a GitHub SHA-256 digest. Local ZIP imports detect a single `apply_patch.py` or `install.py` at the archive root or inside up to two wrapper folders. Only import packages you trust. A checksum identifies a download and does not establish its safety.

After you select Install or import a ZIP, PatchVault runs the entry point with the staged game folder as its sole argument. It uses system Python 3, bubblewrap and GNU timeout. The script has no network access and must run unattended within two minutes using the standard library or bundled modules. Allow disk space for a temporary copy of the loose game files. Scripts declaring a quoted `--verify` argument also run against the result in read-only mode. PatchVault tracks added and modified files for rollback. The patched game can load these files outside the sandbox when you launch it.

Windows, interactive installers, protected archives and scripts that delete game files need manual setup.

### Standard archive setup

For direct installation, give the archive a supported layout and map it to the game’s Steam AppID.

1. Create a public GitHub repository containing your patch and attach your archive (`.zip`, `.7z`, `.tar.gz`, or proxy `.dll`) to a **GitHub Release**.
2. Drop a `patchvault.json` in the repo root (see `catalog/example-repo-patchvault.json`):
   ```json
   {
     "schema_version": 1,
     "steam_appid": 1234560,
     "game_title": "My Visual Novel",
     "patch_name": "18+ Restoration Patch",
     "version": "1.0.0",
     "asset_pattern": ".zip",
     "install_rules": {
       "dll_overrides": ["version=n,b"]
     }
   }
   ```
3. If multiple assets are available, set `asset_pattern` to a string unique to your intended file. Add the GitHub repo topic **`patchvault`** (or add `owner/repo` directly inside PatchVault's **Feeds & GitHub** tab).
4. Whenever you publish a new GitHub Release tag, clicking **Check for Patch Updates** in Decky or Millennium automatically detects the new tag and updates the game cleanly.
