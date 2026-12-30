const {join} = require('node:path');
const shared = require('./shared-states.cjs');
const {recipes} = require('./fixtures.cjs');

const app = {
  id: 'recipe-shelf', title: 'Recipe Shelf',
  binary: 'recipe-shelf',
  env: data => ({HOST: '127.0.0.1', PORT: '0', COOKIE_SECURE: 'false', DATABASE_PATH: join(data, 'recipes.sqlite')}),
  accent: ['#2563eb', '#85adff'],
};

const states = {
  ...shared,
  home: {show: recipes},
  'home-empty': {async show({page, go, expect}) {
    await go('/');
    await expect(page.getByRole('heading', {name: 'No recipes yet'})).toBeVisible();
  }},
  recipe: {async show(ctx) {
    await recipes(ctx);
    await ctx.page.getByRole('link', {name: /Lemon and chickpea soup/}).click();
    await ctx.expect(ctx.page.getByRole('heading', {name: 'Lemon and chickpea soup'})).toBeVisible();
  }},
  'no-results': {async show(ctx) {
    await recipes(ctx);
    await ctx.go('/?q=not-in-this-catalog');
    await ctx.expect(ctx.page.getByRole('heading', {name: 'No recipes found'})).toBeVisible();
  }},
};

module.exports = {app, states};
