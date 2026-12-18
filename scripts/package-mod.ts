// Builds the Mod Portal zip, dist/<name>_<version>.zip, from mod/.
import { zipSync, type Zippable } from 'fflate';
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { releaseInfo } from './release.ts';

const { name, version } = releaseInfo();
const folder = `${name}_${version}`;
const root = join(import.meta.dir, '..');
const modDir = join(root, 'mod');

// Same bytes for the same commit: every entry gets the commit's time.
const commitTime = Bun.spawnSync(['git', 'log', '-1', '--format=%cI'], { cwd: root }).stdout.toString().trim();
const mtime = new Date(commitTime);
if (Number.isNaN(mtime.getTime())) throw new Error(`Could not read the commit time from git (got "${commitTime}")`);

const files: Zippable = {};
for (const entry of readdirSync(modDir, { recursive: true, withFileTypes: true }).sort((a, b) =>
  join(a.parentPath, a.name).localeCompare(join(b.parentPath, b.name)),
)) {
  if (!entry.isFile()) continue;
  const path = join(entry.parentPath, entry.name);
  files[`${folder}/${relative(modDir, path).split(sep).join('/')}`] = [readFileSync(path), { mtime }];
}
for (const required of ['info.json', 'changelog.txt', 'thumbnail.png']) {
  if (!files[`${folder}/${required}`]) throw new Error(`mod/${required} is missing`);
}

const out = join(root, 'dist', `${folder}.zip`);
mkdirSync(join(root, 'dist'), { recursive: true });
writeFileSync(out, zipSync(files, { level: 9 }));
console.log(relative(root, out));
