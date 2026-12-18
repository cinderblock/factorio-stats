// The Control tab, driven in a real browser against the real daemon and a headless Factorio server running the
// factorio-stats-tests `server` scenario. One page walks through the steps in order, like a person would.

import { expect, test, type Locator, type Page } from '@playwright/test';

function required(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is not set: run this through \`cargo test --test factorio web_dashboard\``);
  return value;
}

const base = required('FACTORIO_E2E_BASE');
const opsToken = required('FACTORIO_E2E_OPS_TOKEN');
const webToken = required('FACTORIO_E2E_WEB_TOKEN');

test.describe.configure({ mode: 'serial' });

let page: Page;
const problems: string[] = [];

test.beforeAll(async ({ browser }) => {
  page = await browser.newPage({ baseURL: base, viewport: { width: 1400, height: 1000 } });
  page.on('pageerror', e => problems.push(`pageerror: ${e.message}`));
  page.on('console', m => {
    if (m.type() === 'error') problems.push(`console: ${m.text()}`);
  });
});

const action = (name: string): Locator =>
  page
    .locator('.action')
    .filter({ has: page.locator('.action-name', { hasText: new RegExp(`^${name.replace('.', '\\.')}$`) }) });

async function open(name: string): Promise<Locator> {
  const a = action(name);
  if ((await a.getAttribute('data-expanded')) === null) await a.locator('.action-trigger').click();
  return a;
}

test('the stats view links to Control', async () => {
  await page.goto('/');
  await page.getByRole('link', { name: 'Control' }).click();
  await expect(page.getByRole('heading', { name: 'Sign in' })).toBeVisible();
});

test('a bad token is refused inline', async () => {
  await page.getByLabel('Access token').fill('nope');
  await page.getByRole('button', { name: 'Sign in' }).click();
  await expect(page.locator('.field-error')).toContainText(/isn't valid/);
});

test('an admin signs in and sees the game running', async () => {
  await page.getByLabel('Access token').fill(opsToken);
  await page.getByRole('button', { name: 'Sign in' }).click();
  await expect(page.locator('.status')).toContainText(/Running/, { timeout: 30_000 });
  await expect(page.locator('.facts')).toContainText(/ops/);
  await expect(page.locator('.dot.on')).toBeVisible();
});

test('actions are grouped by mod', async () => {
  for (const g of ['fctl', 'fctl-chaos', 'fctl-test']) {
    await expect(page.locator('.action-group h3', { hasText: new RegExp(`^${g}$`) })).toBeVisible();
  }
  for (const n of ['fctl.chat', 'fctl.ping', 'fctl-chaos.meteor', 'fctl-test.place']) {
    await expect(action(n)).toBeVisible();
  }
});

test('required fields are checked before sending', async () => {
  const a = await open('fctl.chat');
  await a.getByRole('button', { name: 'Run' }).click();
  await expect(a.locator('.field-error')).toContainText(/required/);
});

test('fctl.chat runs', async () => {
  const a = await open('fctl.chat');
  await a.getByLabel(/Text/).fill('Hello from the panel');
  await a.getByRole('button', { name: 'Run' }).click();
  await expect(a.locator('.outcome .pill')).toHaveText(/^done$/);
});

test('fctl.ping returns the tick', async () => {
  const a = await open('fctl.ping');
  await a.getByRole('button', { name: 'Run' }).click();
  await expect(a.locator('.outcome')).toContainText(/tick/);
  await expect(page.locator('.activity-list li', { hasText: 'fctl.chat' }).locator('.pill').first()).toHaveText(
    /^done$/,
  );
  await expect(page.locator('.activity-list code', { hasText: /^null$/ })).toHaveCount(0);
});

test('fctl-test.place places a chest', async () => {
  const a = await open('fctl-test.place');
  await a.getByRole('textbox', { name: 'x', exact: true }).fill('3');
  await a.getByRole('textbox', { name: 'y', exact: true }).fill('-4');
  await a.getByRole('button', { name: 'Run' }).click();
  await expect(a.locator('.outcome')).toContainText(/placed.*true/);
});

test('the chaos meteor is refused until allowed in game', async () => {
  const a = await open('fctl-chaos.meteor');
  await a.getByRole('textbox', { name: 'x', exact: true }).fill('0');
  await a.getByRole('textbox', { name: 'y', exact: true }).fill('0');
  await a.getByRole('button', { name: 'Run' }).click();
  await expect(a.locator('.outcome .pill')).toContainText(/disabled_in_game/);
});

test('enum chips select, and a defaulted enum stays set', async () => {
  const a = await open('fctl-chaos.attack');
  const chip = a.locator('.chip').last();
  await chip.click();
  await expect(chip).toHaveAttribute('data-selected');
  await chip.click();
  await expect(chip).toHaveAttribute('data-selected');
});

test("a channel shows the game's inputs", async () => {
  const ch = page.locator('.channel').filter({ hasText: 'desync' });
  await expect(ch.locator('table.signals').first()).toContainText(/iron-plate/);
});

test('channel outputs can be edited', async () => {
  const ch = page.locator('.channel').filter({ hasText: 'desync' });
  await ch.getByRole('button', { name: 'Edit outputs' }).click();
  const remove = ch.getByRole('button', { name: /^Remove/ });
  while ((await remove.count()) > 0) await remove.first().click();
  await ch.getByRole('button', { name: 'Add signal' }).click();
  const row = ch.locator('fieldset.signal-row').last();
  await row.getByRole('combobox', { name: 'Type' }).fill('virtual');
  await page.getByRole('option', { name: 'virtual', exact: true }).click();
  await row.getByRole('textbox', { name: 'Name' }).fill('signal-A');
  await row.getByRole('textbox', { name: 'Count' }).fill('42');
  await ch.getByRole('button', { name: 'Save outputs' }).click();
  await expect(ch.getByRole('button', { name: 'Edit outputs' })).toBeVisible();
  await expect(ch.locator('table.signals').last()).toContainText(/signal-A\s*42/);
});

test('activity lists the requests', async () => {
  const list = page.locator('.activity-list li');
  await expect(list.filter({ hasText: /fctl\.signals\.set/ }).first()).toBeVisible();
  await expect(list.filter({ hasText: /fctl\.chat/ }).first()).toBeVisible();
});

test('the phone layout does not scroll sideways', async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
  expect(overflow, 'sideways scroll in px').toBe(0);
  await page.setViewportSize({ width: 1400, height: 1000 });
});

test('an interact token does not see admin actions until asked', async () => {
  await page.getByRole('button', { name: 'Sign out' }).click();
  await page.getByLabel('Access token').fill(webToken);
  await page.getByRole('button', { name: 'Sign in' }).click();
  await expect(page.locator('.facts')).toContainText(/web/);
  await expect(action('fctl-chaos.meteor')).toHaveCount(0);
  await page.getByRole('button', { name: /more you can't run/ }).click();
  await expect(action('fctl-chaos.meteor').locator('.tag')).toContainText(/not for you/);
});

test('the token survives a reload', async () => {
  await page.reload();
  await expect(page.locator('.facts')).toContainText(/web/);
});

test('back to stats', async () => {
  await page.getByRole('link', { name: 'Stats' }).click();
  await expect(page.getByRole('heading', { name: 'Factorio Stats' })).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
  expect(overflow, 'sideways scroll in px').toBe(0);
});

test('the only browser errors are the two refusals the steps asked for', () => {
  // The bad token (401) and the meteor the game refused (422).
  expect(problems).toHaveLength(2);
  expect(problems[0]).toMatch(/status of 401/);
  expect(problems[1]).toMatch(/status of 422/);
});
