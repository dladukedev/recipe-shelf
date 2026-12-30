async function addUser(page, expect, username) {
  await page.getByRole('link', {name: 'Add user', exact: true}).click();
  const dialog = page.locator('#user-dialog:modal');
  const field = dialog.locator('[name=username]');
  await expect(field).toBeFocused();
  await field.fill(username);
  await dialog.locator('[name=password]').fill('Visual fixture member password');
  await dialog.getByRole('button', {name: 'Add user', exact: true}).click();
  await expect(page.locator('.user-list')).toContainText(username);
}

module.exports = {
  setup: {fresh: true, show: ({go}) => go('/setup')},
  'sign-in': {async show({page, go}) {
    await go('/settings');
    await page.locator('summary[aria-label="Account options"]').click();
    await Promise.all([
      page.waitForURL(url => url.pathname === '/login'),
      page.getByRole('button', {name: 'Sign out'}).click(),
    ]);
    await page.getByRole('heading', {name: 'Sign in'}).waitFor();
  }},
  account: {show: ({go}) => go('/settings')},
  'change-password': {async show({page, go, expect}) {
    await go('/settings');
    const trigger = page.getByRole('link', {name: 'Change password'});
    await trigger.click();
    const dialog = page.locator('#password-dialog:modal');
    await expect(dialog).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(trigger).toBeFocused();
    await trigger.click();
    await expect(dialog).toBeVisible();
  }},
  appearance: {show: ({go}) => go('/settings/appearance')},
  'appearance-custom-colors': {async show({page, go, expect}) {
    await go('/settings/appearance');
    await page.getByRole('checkbox', {name: 'Use custom colors'}).check();
    await expect(page.locator('[data-custom-theme-editor]')).toBeVisible();
  }},
  'user-management': {show: ({go}) => go('/settings/users')},
  'user-management-populated': {async show({page, go, expect}) {
    await go('/settings/users');
    for (const username of ['morgan', 'samira']) await addUser(page, expect, username);
    await go('/settings/users');
    await expect(page.locator('.user-list > li')).toHaveCount(3);
  }},
  'delete-user': {async show({page, go, expect}) {
    await go('/settings/users');
    await addUser(page, expect, 'morgan');
    const trigger = page.getByRole('link', {name: 'Delete morgan', exact: true});
    const dialog = page.locator('#delete-user-dialog:modal');
    await trigger.click();
    await expect(dialog.getByRole('link', {name: 'Cancel', exact: true})).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(trigger).toBeFocused();
    await trigger.click();
    await expect(dialog).toContainText('morgan will lose access');
  }},
  'add-user': {async show({page, go, expect}) {
    await go('/settings/users');
    await page.getByRole('link', {name: 'Add user', exact: true}).click();
    await expect(page.locator('#user-dialog:modal')).toBeVisible();
  }},
};

