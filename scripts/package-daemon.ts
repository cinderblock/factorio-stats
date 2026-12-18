// Packs a release build of the daemon with the built dashboard:
//   bun scripts/package-daemon.ts <rust target triple>
// Expects target/<triple>/release/factorio-stats[.exe] and web/dist. Writes
// dist/factorio-stats-<version>-<triple>.zip on Windows targets and .tar.gz elsewhere.
import { zipSync, type Zippable } from 'fflate';
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { releaseInfo } from './release.ts';

const [triple] = process.argv.slice(2);
if (!triple) throw new Error('Usage: bun scripts/package-daemon.ts <rust target triple>');

const { version } = releaseInfo();
const root = join(import.meta.dir, '..');
const windows = triple.includes('windows');
const exe = `factorio-stats${windows ? '.exe' : ''}`;
const binary = join(root, 'target', triple, 'release', exe);
const web = join(root, 'web', 'dist');
for (const path of [binary, join(web, 'index.html')]) {
  if (!existsSync(path)) throw new Error(`${relative(root, path)} is missing; build it first`);
}

const name = `factorio-stats-${version}-${triple}`;
const stage = join(root, 'dist', 'stage', name);
rmSync(join(root, 'dist', 'stage'), { recursive: true, force: true });
mkdirSync(stage, { recursive: true });
cpSync(binary, join(stage, exe));
cpSync(web, join(stage, 'web'), { recursive: true });
cpSync(join(root, 'README.md'), join(stage, 'README.md'));
cpSync(join(root, 'LICENSE'), join(stage, 'LICENSE'));

let out: string;
if (windows) {
  const files: Zippable = {};
  for (const entry of readdirSync(stage, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue;
    const path = join(entry.parentPath, entry.name);
    files[`${name}/${relative(stage, path).split(sep).join('/')}`] = readFileSync(path);
  }
  out = join(root, 'dist', `${name}.zip`);
  writeFileSync(out, zipSync(files, { level: 9 }));
} else {
  // tar keeps the binary's executable bit.
  out = join(root, 'dist', `${name}.tar.gz`);
  const tar = Bun.spawnSync(['tar', '-czf', out, '-C', join(root, 'dist', 'stage'), name], {
    stdio: ['ignore', 'inherit', 'inherit'],
  });
  if (tar.exitCode !== 0) throw new Error(`tar exited with ${tar.exitCode}`);
}
rmSync(join(root, 'dist', 'stage'), { recursive: true, force: true });
console.log(relative(root, out));
