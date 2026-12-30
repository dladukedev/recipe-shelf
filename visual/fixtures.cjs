const admin = {name: 'review-admin', password: 'Visual fixture password 123'};

async function setup({page, go}) {
  await go('/setup');
  await page.locator('input[name=username]').fill(admin.name);
  await page.locator('input[name=password]').fill(admin.password);
  await Promise.all([
    page.waitForURL(url => url.pathname === '/'),
    page.getByRole('button', {name: 'Create administrator'}).click(),
  ]);
}

const {mkdir, writeFile} = require('node:fs/promises');
const {join} = require('node:path');

async function recipes({page, go, data, expect}) {
  const folder = join(data, 'recipes');
  await mkdir(folder);
  const rows = [
    ['lemon-soup', 'Lemon and chickpea soup', 'A quick soup with herbs and lemon.', 'Soup'],
    ['rye-toast', 'Rye toast with mushrooms', 'Pan-roasted mushrooms on seeded rye.', 'Lunch'],
    ['citrus-salad', 'Citrus and fennel salad', 'Thinly sliced fennel, oranges, and dill.', 'Salad'],
  ];
  for (const [file, title, description, category] of rows) {
    await writeFile(join(folder, file + '.toml'), [
      `title = "${title}"`,
      `description = "${description}"`,
      `categories = ["${category}"]`,
      `ingredients = ${JSON.stringify('Sea salt\nOlive oil\nFresh parsley')}`,
      'instructions = ["Prepare and season the ingredients.", "Taste, adjust the seasoning, and serve."]',
      'total_time = 25',
      '',
    ].join('\n'));
  }
  await go('/settings/folders');
  await page.locator('#folder-path').fill(folder);
  await Promise.all([
    page.waitForURL(url => url.searchParams.get('saved') === 'folder-added'),
    page.getByRole('button', {name: 'Add folder', exact: true}).click(),
  ]);
  await Promise.all([
    page.waitForURL(url => url.searchParams.get('synced') === '1'),
    page.getByRole('button', {name: 'Sync recipes'}).click(),
  ]);
  await go('/');
  await expect(page.locator('.catalog-item')).toHaveCount(rows.length);
}

module.exports = {setup, recipes};
