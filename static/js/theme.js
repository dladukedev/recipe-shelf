(() => {
  const root = document.documentElement;
  const preferenceKey = root.dataset.themeKey;
  if (!preferenceKey) return;

  const paletteKey = `${preferenceKey}-custom`;
  const system = matchMedia('(prefers-color-scheme: dark)');
  const modes = ['light', 'dark'];
  const colors = ['foreground', 'background', 'accent', 'danger'];
  const validColor = value => typeof value === 'string' && /^#[0-9a-f]{6}$/i.test(value);
  const readChoice = value => modes.includes(value) ? value : 'system';
  const readStorage = key => {
    try { return localStorage.getItem(key); } catch { return null; }
  };
  const writeStorage = (key, value) => {
    try { localStorage.setItem(key, value); } catch {}
  };
  const emptyPalette = () => ({enabled: false, light: {}, dark: {}});
  const readPalette = value => {
    const palette = emptyPalette();
    try {
      const saved = JSON.parse(value);
      palette.enabled = saved?.enabled === true;
      for (const mode of modes) {
        for (const color of colors) {
          const entry = saved?.[mode]?.[color];
          if (validColor(entry)) palette[mode][color] = entry.toLowerCase();
        }
      }
    } catch {}
    return palette;
  };

  if (readStorage(paletteKey) === null) {
    const legacy = readStorage('recipe-shelf-custom-theme');
    if (legacy !== null) writeStorage(paletteKey, JSON.stringify(readPalette(legacy)));
  }

  let choice = readChoice(readStorage(preferenceKey));
  let palette = readPalette(readStorage(paletteKey));
  const savePalette = () => writeStorage(paletteKey, JSON.stringify(palette));
  const fields = () => document.querySelectorAll('input[data-custom-theme-mode][data-custom-theme-color]');

  function applyTheme() {
    const mode = choice === 'system' ? (system.matches ? 'dark' : 'light') : choice;
    root.dataset.theme = mode;
    root.dataset.themeChoice = choice;

    for (const color of colors) {
      const value = palette.enabled && palette[mode][color];
      if (value) root.style.setProperty(`--${color}`, value);
      else root.style.removeProperty(`--${color}`);
    }

    const accent = palette.enabled && palette[mode].accent;
    if (accent) {
      // Choose black or white by the relative luminance of the filled accent.
      const [red, green, blue] = accent.slice(1).match(/../g).map(hex => {
        const channel = Number.parseInt(hex, 16) / 255;
        return channel <= .04045 ? channel / 12.92 : ((channel + .055) / 1.055) ** 2.4;
      });
      const luminance = .2126 * red + .7152 * green + .0722 * blue;
      root.style.setProperty('--accent-ink', luminance > .179 ? '#000' : '#fff');
    } else {
      root.style.removeProperty('--accent-ink');
    }

    document.querySelectorAll('button[data-theme-choice]').forEach(button => {
      button.setAttribute('aria-pressed', String(button.dataset.themeChoice === choice));
    });
    const toggle = document.querySelector('[data-custom-theme-toggle]');
    const editor = document.querySelector('[data-custom-theme-editor]');
    if (toggle) toggle.checked = palette.enabled;
    if (editor) editor.hidden = !palette.enabled;
  }

  function syncFields(edited) {
    for (const input of fields()) {
      const {customThemeMode: mode, customThemeColor: color} = input.dataset;
      if (!modes.includes(mode) || !colors.includes(color) || input === edited) continue;
      if (edited && (edited.dataset.customThemeMode !== mode || edited.dataset.customThemeColor !== color)) continue;
      input.value = palette[mode][color] || input.defaultValue;
      input.setCustomValidity('');
      input.removeAttribute('aria-invalid');
    }
  }

  applyTheme();
  document.addEventListener('DOMContentLoaded', () => {
    applyTheme();
    syncFields();
    document.querySelectorAll('[data-theme-controls]').forEach(controls => { controls.hidden = false; });
  });
  system.addEventListener('change', applyTheme);
  window.addEventListener('storage', event => {
    if (event.key !== null && event.key !== preferenceKey && event.key !== paletteKey) return;
    choice = readChoice(readStorage(preferenceKey));
    palette = readPalette(readStorage(paletteKey));
    applyTheme();
    syncFields();
  });

  document.addEventListener('click', event => {
    const button = event.target.closest('button[data-theme-choice]');
    if (button) {
      choice = readChoice(button.dataset.themeChoice);
      writeStorage(preferenceKey, choice);
      applyTheme();
    } else if (event.target.closest('[data-custom-theme-reset]')) {
      palette = {...emptyPalette(), enabled: palette.enabled};
      savePalette();
      applyTheme();
      syncFields();
    }
  });

  document.addEventListener('change', event => {
    if (!event.target.matches('[data-custom-theme-toggle]')) return;
    palette.enabled = event.target.checked;
    savePalette();
    applyTheme();
    syncFields();
  });

  document.addEventListener('input', event => {
    const input = event.target;
    const {customThemeMode: mode, customThemeColor: color} = input.dataset;
    if (!modes.includes(mode) || !colors.includes(color)) return;
    if (!validColor(input.value)) {
      input.setCustomValidity('Enter a six-digit hex color, such as #2563eb.');
      input.setAttribute('aria-invalid', 'true');
      return;
    }
    input.setCustomValidity('');
    input.removeAttribute('aria-invalid');
    palette[mode][color] = input.value.toLowerCase();
    savePalette();
    applyTheme();
    syncFields(input);
  });
})();
