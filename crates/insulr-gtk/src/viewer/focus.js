// Runs in the "insulr-view" script world of each viewer's page, once its
// document is there and before it has loaded.
(() => {
  // Puts the focus on the page's own part of the document, as a screen
  // reader reads a page from where the focus is, and WebKit doesn't tell it
  // of a page where nothing has it.
  function focusPage() {
    const page = document.querySelector('article.markdown-body, main.insulr-media');
    if (!page) return;
    page.tabIndex = -1;
    page.focus({ preventScroll: true });
  }

  // WebKit doesn't tell a screen reader either as the pane gets the focus
  // back, so what had it in the page gets it again. That would drop a
  // selection.
  addEventListener('focus', (event) => {
    if (event.target !== window || !getSelection().isCollapsed) return;
    const at = document.activeElement;
    if (!at || at === document.body) return focusPage();
    at.blur();
    at.focus({ preventScroll: true });
  });

  if (document.hasFocus()) {
    focusPage();
    // Orca reads a page through as it stops being busy, if the focus is in
    // it by then. WebKit tells of the focus only after that, so this has it
    // tell once more that the page isn't busy.
    document.documentElement.setAttribute('aria-busy', 'false');
  }
  window.focusPage = focusPage;
})();
