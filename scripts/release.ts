// The release version, checked to agree everywhere it is written down. Run directly to print the changelog
// section for the current version (the GitHub release notes): `bun scripts/release.ts notes`.
import { readFileSync } from 'node:fs';

export const REPO_URL = 'https://github.com/cinderblock/factorio-stats';

function read(path: string): string {
  return readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
}

/** The mod's changelog sections, newest first, keyed by version. */
function changelog(): Map<string, string> {
  const sections = new Map<string, string>();
  for (const section of read('mod/changelog.txt')
    .split(/^-{99}\r?\n/m)
    .slice(1)) {
    const version = section.match(/^Version: (\S+)/)?.[1];
    if (!version) throw new Error(`mod/changelog.txt: a section does not start with "Version: ":\n${section}`);
    sections.set(version, section.trimEnd());
  }
  return sections;
}

export function releaseInfo(): { name: string; version: string } {
  const info = JSON.parse(read('mod/info.json')) as { name: string; version: string };
  const versions: Record<string, string | undefined> = {
    'mod/info.json': info.version,
    'package.json': (JSON.parse(read('package.json')) as { version: string }).version,
    'Cargo.toml': read('Cargo.toml').match(/^\[workspace\.package\][^[]*?^version = "([^"]+)"/ms)?.[1],
    'mod/changelog.txt (newest section)': changelog().keys().next().value,
  };
  if (process.env.GITHUB_REF_TYPE === 'tag') versions['git tag'] = process.env.GITHUB_REF_NAME?.replace(/^v/, '');
  const differing = Object.entries(versions).filter(([, v]) => v !== info.version);
  if (differing.length) {
    const list = Object.entries(versions).map(([where, v]) => `  ${where}: ${v ?? '(missing)'}`);
    throw new Error(`Release versions disagree:\n${list.join('\n')}`);
  }
  return { name: info.name, version: info.version };
}

if (import.meta.main) {
  const [command] = process.argv.slice(2);
  if (command !== 'notes') throw new Error('Usage: bun scripts/release.ts notes');
  const { version } = releaseInfo();
  const body = changelog().get(version)!.split(/\r?\n/).slice(1);
  // Factorio's changelog format, as Markdown: "  Category:" headings and "    - entry" bullets.
  const notes = body
    .filter(line => !line.startsWith('Date: '))
    .map(line =>
      line
        .replace(/^ {2}(\S.*):$/, '### $1')
        .replace(/^ {4}- /, '- ')
        .replace(/^ {6}/, '  '),
    );
  console.log(notes.join('\n').trim());
}
