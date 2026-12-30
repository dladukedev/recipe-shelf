# Recipe Shelf visual tests

From this app's Cargo directory, install Node.js 20 or later and run the one-time browser setup.

```sh
npm --prefix visual ci
npm --prefix visual exec -- playwright-core install chromium
```

On Linux, add `--with-deps` to the browser install if system libraries are missing. You can use an existing full Chromium executable by setting `CHROMIUM_PATH`.

## Capture a run

```sh
cargo visual list
cargo visual
cargo visual capture --state home-empty --viewport phone --theme dark
cargo visual preview --state home-empty
cargo visual check --viewport all --theme all
```

`cargo visual` captures every listed state at desktop (1440×1000) and phone (390×844) widths in light and dark mode. Each run creates a gallery at `target/visual/<run>/index.html`, with PNGs and a manifest in the same directory. The app ignores `target/` in Git. Use `--out` to capture into a new directory elsewhere.

`preview` opens the live app at the chosen state. Close the browser or press Ctrl+C to stop it. Preview and check default to desktop and light. Check runs the same browser assertions without writing images. A test starts a loopback app server and uses temporary data. It checks the requested state, the main heading, horizontal overflow, and the app accent.

## Compare screenshots

```sh
cargo visual compare --against ../arm/rend/target/visual --state appearance
```

The report opens from `target/visual/comparisons/<run>/index.html`. It shows matched states side by side with a pixel difference view. It pairs screenshots by state, viewport, and theme. Use `--against-state` with `--state` to pair different names and `--open` to preview the HTML in Chromium.

`--against` accepts a capture root, a specific run directory, or a manifest. A root selects its newest recorded run. The first input defaults to this app's latest run. To review a change over time, use `--from /path/to/older-run --against /path/to/newer-run`. The two runs must still be available on disk when you open the report. Generated timestamps and IDs can show up in the pixel difference.

## Fixture coverage

An empty catalog, a catalog with three imported recipes, recipe detail, and a search with no matches. The fixture uses the normal folder and sync forms.

Shared states cover setup, sign-in, Account, Change password, Appearance, custom colors, User management with one or several users, and Add user. App-specific states and their checks live in [states.cjs](states.cjs). Add data setup in [fixtures.cjs](fixtures.cjs). The runner and report travel with this app, so a checkout can capture independently.

## Running from Codex

The same runner can be invoked by an approved local command:

```sh
sh /home/minima/Projects/recipe-shelf/visual/run.sh capture --state home-empty
```

The execution environment needs to allow Chromium startup and loopback connections. If local Codex requires a command rule, scope it to `["sh", "/home/minima/Projects/recipe-shelf/visual/run.sh", ["capture", "check", "preview", "compare"]]` and use the approval decision configured for your environment.
