// Publishes dist/<name>_<version>.zip to the Factorio Mod Portal. CI only: the release workflow runs this.
//
// FACTORIO_API_KEY: a factorio.com API key (https://factorio.com/profile) with the scopes
//   "ModPortal: Publish Mods" (the first release) and "ModPortal: Upload Mods" (every later one).
// FACTORIO_MOD_LICENSE: the portal's license id, e.g. custom_<id>; needed only for the first release.
//
// API: https://wiki.factorio.com/Mod_publish_API and https://wiki.factorio.com/Mod_upload_API
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { REPO_URL, releaseInfo } from './release.ts';

if (!process.env.CI) throw new Error('Releases are published by the release workflow only, never from a workstation.');

const API = 'https://mods.factorio.com/api';

function required(variable: string): string {
  const value = process.env[variable];
  if (!value) throw new Error(`${variable} is not set`);
  return value;
}

const key = required('FACTORIO_API_KEY');
const { name, version } = releaseInfo();
const root = join(import.meta.dir, '..');
const zipName = `${name}_${version}.zip`;
const zip = new File([readFileSync(join(root, 'dist', zipName))], zipName, { type: 'application/zip' });

/** POSTs a form and returns the JSON reply. Only the init calls carry the key; upload URLs are pre-signed. */
async function post(
  url: string,
  fields: Record<string, string | File>,
  auth: boolean,
): Promise<Record<string, unknown>> {
  const body = new FormData();
  for (const [field, value] of Object.entries(fields)) body.append(field, value);
  const response = await fetch(url, { method: 'POST', body, headers: auth ? { Authorization: `Bearer ${key}` } : {} });
  const text = await response.text();
  let reply: Record<string, unknown>;
  try {
    reply = JSON.parse(text) as Record<string, unknown>;
  } catch {
    throw new Error(`${new URL(url).pathname}: HTTP ${response.status}, not JSON: ${text.slice(0, 500)}`);
  }
  if (!response.ok || reply.error) {
    throw new Error(`${new URL(url).pathname}: HTTP ${response.status} ${reply.error}: ${reply.message}`);
  }
  return reply;
}

function uploadUrl(reply: Record<string, unknown>): string {
  if (typeof reply.upload_url !== 'string') throw new Error(`No upload_url in ${JSON.stringify(reply)}`);
  return reply.upload_url;
}

const existing = await fetch(`${API}/mods/${name}`);
if (existing.status === 404) {
  console.log(`${name} is not on the portal yet; publishing it with ${version}`);
  const init = await post(`${API}/v2/mods/init_publish`, { mod: name }, true);
  await post(
    uploadUrl(init),
    {
      file: zip,
      description: readFileSync(join(root, 'docs', 'mod-portal.md'), 'utf8'),
      category: 'utilities',
      license: required('FACTORIO_MOD_LICENSE'),
      source_url: REPO_URL,
    },
    false,
  );
} else if (existing.ok) {
  const mod = (await existing.json()) as { releases: { version: string }[] };
  if (mod.releases.some(release => release.version === version)) {
    throw new Error(`${name} ${version} is already on the portal`);
  }
  console.log(`Uploading ${name} ${version}`);
  const init = await post(`${API}/v2/mods/releases/init_upload`, { mod: name }, true);
  await post(uploadUrl(init), { file: zip }, false);
} else {
  throw new Error(`${API}/mods/${name}: HTTP ${existing.status} ${await existing.text()}`);
}
console.log(`Published: https://mods.factorio.com/mod/${name}`);
