# Publishing factorio-stats

## Goal

Release from CI on a version tag: the mod goes to the Factorio Mod Portal, and the mod zip, daemon binaries
(with the built dashboard) go to a GitHub release with build provenance.

## Decisions already made

- CI route, not manual uploads (user, 2026-12-17: "yes"). Never publish from a CLI (publishing skill).
- License: AGPL (user, 2026-12-18). Using `AGPL-3.0-or-later`.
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
- musl builds fail: `error[E0425]: cannot find function `tgkill`in crate`nix::libc`` (process-wrap's
  thread-death guard; libc declares `tgkill` only for glibc). Linux builds use cargo-zigbuild against glibc
  2.31 instead; the x86_64 binary needs at most `GLIBC_2.30`.
- GitHub runners sometimes can't reach github.com ("Failed to connect to github.com port 443"); rerun.
- Zip: `<name>_<version>.zip` with one folder inside (any name). `thumbnail.png` ideally 144×144.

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
- [ ] User: custom AGPL license on the portal → `custom_<id>`.
- [ ] User: factorio.com API key (Publish Mods + Upload Mods) → `mod-portal` environment secret
      `FACTORIO_API_KEY`; license id → environment variable `FACTORIO_MOD_LICENSE`.
- [ ] User: push tag `v2.0.0`.

## Open questions

1. **Planet images.** `web/src/assets/planets/*.png` are the game's `starmap-planet-*.png`, downscaled.
   Factorio's terms (`data/eula.txt`) allow game art inside mods, but say "Distribution of the original art
   assets such as models, fonts or textures is not permitted, unless it is necessary to create your own mods"
   and "You are not allowed to extract assets from our content and distribute those separately". So they
   must not ship in the daemon archives (and shouldn't be in the repo). User offered an extraction script.
   Recommendation: the daemon serves them at runtime straight from the server's Factorio install
   (`data/base/graphics/icons/starmap-planet-nauvis.png`, `data/space-age/graphics/icons/starmap-*.png`),
   found from `--factorio`, or a `--factorio-data` flag in file mode; nothing copied anywhere. Hold the
   `v2.0.0` tag until this lands. Awaiting the user's go.
