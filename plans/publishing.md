# Publishing factorio-stats

## Goal

Release from CI on a version tag: the mod goes to the Factorio Mod Portal, and the mod zip, daemon binaries
(with the built dashboard) go to a GitHub release with build provenance.

## Decisions already made

- CI route, not manual uploads (user, 2026-12-17: "yes"). Never publish from a CLI (publishing skill).
- License: AGPL (user, 2026-12-18). Using `AGPL-3.0-or-later`.
- Planet pictures load from the server's Factorio install at runtime (user, 2026-12-18: "yes, load from
  factorio server at runtime"); none in the repo or release archives.
- First release is `0.1.0`, below 1.0 (user, 2026-12-27: "can we just publish with sub v1 versions?"). `1.0.0` comes
  after play tests. The 2024 RCON version was never released, so 2.0.0 would have implied a missing 1.x.
- One version for the whole repo: tag `vX.Y.Z` = `mod/info.json` = `package.json` = Cargo workspace =
  top of `mod/changelog.txt`.

## Findings

- The portal API can publish a brand-new mod: `POST https://mods.factorio.com/api/v2/mods/init_publish`
  (scope "ModPortal: Publish Mods"), then POST the zip plus `description`, `category`, `license`,
  `source_url` to the returned `upload_url`. New versions: `/api/v2/mods/releases/init_upload` (scope
  "ModPortal: Upload Mods"), then POST `file`. Auth `Authorization: Bearer <key>`, keys from
  https://factorio.com/profile. Source: https://wiki.factorio.com/Mod_publish_API, /Mod_upload_API.
- Portal licenses: `default_mit`, `default_gnugplv3`, `default_gnulgplv3`, `default_mozilla2`,
  `default_apache2`, `default_unlicense`, or `custom_<id>`. AGPL is not a preset, so it needs a custom license
  made on the portal first.
- `factorio-stats` is free on the portal (API 404, 2026-12-17).
- musl builds fail: "cannot find function `tgkill` in crate `nix::libc`" (process-wrap's
  thread-death guard; libc declares `tgkill` only for glibc). Linux builds use cargo-zigbuild against glibc
  2.31 instead; the x86_64 binary needs at most `GLIBC_2.30`.
- GitHub runners sometimes can't reach github.com ("Failed to connect to github.com port 443"); rerun.
- Factorio's terms (`data/eula.txt`): "Distribution of the original art assets such as models, fonts or
  textures is not permitted, unless it is necessary to create your own mods". The old
  `web/src/assets/planets/*.png` were the game's `starmap-planet-*.png`, downscaled.
- Portal custom license form (https://mods.factorio.com/licenses/add): Name, URL, Description, then
  checkboxes: Permissions (Commercial Use, Modification, Distribution, Patent Use, Private Use), Conditions
  (Disclose Source, License and Copyright Notice, Same License, State Changes), Limitations (Hold Liable,
  Trademark Use). The id is in the edit link on https://mods.factorio.com/licenses.
- Zip: `<name>_<version>.zip` with one folder inside (any name). `thumbnail.png` ideally 144×144.

- The wrapper (and process-wrap) is gone since the UDP transport, so musl would work now. Not needed: the glibc
  2.31 builds run on everything current.

## Steps

- [x] LICENSE (AGPL-3.0), license fields in package.json and Cargo.toml.
- [x] `mod/changelog.txt`, `mod/thumbnail.png` (from `docs/thumbnail.svg`), info.json description.
- [x] `scripts/package-mod.ts`, `scripts/package-daemon.ts`, `scripts/publish-mod.ts` (CI-only guard),
      `scripts/release.ts` (version agreement, release notes).
- [x] `.github/workflows/release.yml` (tag: release + portal; dispatch: build only); `ci.yml` callable and
      builds the mod zip.
- [x] Portal copy (`docs/mod-portal.md`), info.json description and thumbnail reviewed by Gemini 4 Neon;
      its edits applied (Oxford commas, "no in-game UI", measured ms range, axis and contrast on the thumbnail).
- [x] Local: mod zip and Windows daemon zip build; check, web tests, cargo lib tests, game tests pass.
- [x] Push master (always OK, per `CLAUDE.md`). Dry run 50379424364 green on `b4cb72e`: all four daemon
      builds, mod zip; Linux tarball keeps the executable bit.
- [x] Planet pictures: daemon `planets.rs` reads `starmap-*` pictures from the install's `data` dir (found
      beside `--factorio`/`--script-output`, or `--factorio-data`), scales to 96 px, serves `/api/planets`;
      repo copies deleted. Checked in headless Chrome against the real 2.1.24 install.
- [x] Custom AGPL license on the portal: `custom_6b2653bd11ff341772ba0aae`.
- [x] GitHub environment `mod-portal`, deployable only from `v*` tags; variable `FACTORIO_MOD_LICENSE` set.
- [x] factorio.com API key saved as `mod-portal` environment secret `FACTORIO_API_KEY` (2026-12-27). Publish
      Mods is proven by 0.1.0; Upload Mods is first used by the next version.
- [x] Version changed to `0.1.0` everywhere; changelog dated 2026-12-28 (redo if tagged on another day).
- [x] Tag `v0.1.0` pushed 2026-12-28 (user: "yes"). Run 52458649343 published the GitHub release and
      https://mods.factorio.com/mod/factorio-stats; license, description, changelog, and thumbnail are all there.
- [ ] Play tests with players connected, and a run on Linux, before `1.0.0`.

## Open questions

None.
