document.addEventListener('click', event => {
  for (const menu of document.querySelectorAll('details[data-menu][open]')) {
    if (!menu.contains(event.target) || event.target.closest('.menu-options a')) {
      menu.open = false;
    }
  }
});

document.addEventListener('keydown', event => {
  if (event.key !== 'Escape' || event.defaultPrevented || event.target.closest('dialog[open]')) return;
  const menu = event.target.closest('details[data-menu][open]') ||
    document.querySelector('details[data-menu][open]');
  if (!menu) return;
  menu.open = false;
  menu.querySelector('summary').focus();
  event.preventDefault();
});

function openInlineDialog(dialog, opener) {
  dialog.removeAttribute('open');
  dialog.showModal();
  dialog.addEventListener('close', () => {
    const destination = dialog.querySelector('[data-inline-dialog-close]').href;
    if (destination !== location.href) history.replaceState(history.state, '', destination);
    opener.focus();
  }, {once: true});
}

for (const dialog of document.querySelectorAll('dialog[data-inline-dialog-opener][open]')) {
  if (typeof dialog.showModal === 'function') {
    openInlineDialog(dialog, document.getElementById(dialog.dataset.inlineDialogOpener));
  }
}

document.addEventListener('click', event => {
  if (event.defaultPrevented || event.button !== 0 ||
      event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
  const close = event.target.closest('[data-inline-dialog-close]');
  if (close?.closest('dialog')?.matches(':modal')) {
    event.preventDefault();
    close.closest('dialog').close();
    return;
  }
  const opener = event.target.closest('[data-inline-dialog]');
  const dialog = opener && document.getElementById(opener.dataset.inlineDialog);
  if (typeof dialog?.showModal === 'function') {
    event.preventDefault();
    openInlineDialog(dialog, opener);
  }
});

let pendingRouteDialog;

document.addEventListener('click', async event => {
  if (event.defaultPrevented || event.button !== 0 ||
      event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
  const link = event.target.closest('[data-route-dialog]');
  if (!link || typeof HTMLDialogElement.prototype.showModal !== 'function') return;
  event.preventDefault();
  pendingRouteDialog?.abort();
  const request = new AbortController();
  pendingRouteDialog = request;
  try {
    const response = await fetch(link.href, {signal: request.signal});
    const page = new DOMParser().parseFromString(await response.text(), 'text/html');
    if (request.signal.aborted) return;
    const dialog = page.getElementById(link.dataset.routeDialog);
    if (!response.ok || !dialog?.open) {
      location.assign(response.url || link.href);
      return;
    }
    document.getElementById(dialog.id)?.remove();
    document.getElementById('main').append(dialog);
    openInlineDialog(dialog, link);
  } catch {
    if (!request.signal.aborted) location.assign(link.href);
  } finally {
    if (pendingRouteDialog === request) pendingRouteDialog = undefined;
  }
});

for (const tabs of document.querySelectorAll('.settings-tabs')) {
  if (!(tabs.scrollWidth > tabs.clientWidth)) continue;
  const current = tabs.querySelector('[aria-current="page"]');
  if (current) {
    tabs.scrollLeft += Math.max(0, current.getBoundingClientRect().right - tabs.getBoundingClientRect().right);
  }
}
