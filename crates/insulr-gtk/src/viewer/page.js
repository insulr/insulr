// Runs in the "insulr-view" script world beside a viewer's page, which runs
// no scripts of its own. On a Markdown page it adds what GitHub adds in the
// browser: heading links, alert icons, copy buttons, Mermaid diagrams and
// math. On an image, video or audio page (see media.rs) it zooms images,
// adds sizes and lengths to the caption, and gives keys to the player and
// the links to the folder's other files. Rust runs this after each load; its
// value, like `insulr.replace`'s, names the libraries the page needs that
// aren't loaded yet. Rust loads them into this world and then calls
// `insulr.extras()`.
/* global insulrWords, mermaid, MathJax, focusPage */
(() => {
  // Octicons 19.44.0 (MIT, GitHub Inc.).
  const ICONS = {
    info: '<path d="M0 8a8 8 0 1 1 16 0A8 8 0 0 1 0 8Zm8-6.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13ZM6.5 7.75A.75.75 0 0 1 7.25 7h1a.75.75 0 0 1 .75.75v2.75h.25a.75.75 0 0 1 0 1.5h-2a.75.75 0 0 1 0-1.5h.25v-2h-.25a.75.75 0 0 1-.75-.75ZM8 6a1 1 0 1 1 0-2 1 1 0 0 1 0 2Z"/>',
    'light-bulb': '<path d="M8 1.5c-2.363 0-4 1.69-4 3.75 0 .984.424 1.625.984 2.304l.214.253c.223.264.47.556.673.848.284.411.537.896.621 1.49a.75.75 0 0 1-1.484.211c-.04-.282-.163-.547-.37-.847a8.456 8.456 0 0 0-.542-.68c-.084-.1-.173-.205-.268-.32C3.201 7.75 2.5 6.766 2.5 5.25 2.5 2.31 4.863 0 8 0s5.5 2.31 5.5 5.25c0 1.516-.701 2.5-1.328 3.259-.095.115-.184.22-.268.319-.207.245-.383.453-.541.681-.208.3-.33.565-.37.847a.751.751 0 0 1-1.485-.212c.084-.593.337-1.078.621-1.489.203-.292.45-.584.673-.848.075-.088.147-.173.213-.253.561-.679.985-1.32.985-2.304 0-2.06-1.637-3.75-4-3.75ZM5.75 12h4.5a.75.75 0 0 1 0 1.5h-4.5a.75.75 0 0 1 0-1.5ZM6 15.25a.75.75 0 0 1 .75-.75h2.5a.75.75 0 0 1 0 1.5h-2.5a.75.75 0 0 1-.75-.75Z"/>',
    report: '<path d="M0 1.75C0 .784.784 0 1.75 0h12.5C15.216 0 16 .784 16 1.75v9.5A1.75 1.75 0 0 1 14.25 13H8.06l-2.573 2.573A1.458 1.458 0 0 1 3 14.543V13H1.75A1.75 1.75 0 0 1 0 11.25Zm1.75-.25a.25.25 0 0 0-.25.25v9.5c0 .138.112.25.25.25h2a.75.75 0 0 1 .75.75v2.19l2.72-2.72a.749.749 0 0 1 .53-.22h6.5a.25.25 0 0 0 .25-.25v-9.5a.25.25 0 0 0-.25-.25Zm7 2.25v2.5a.75.75 0 0 1-1.5 0v-2.5a.75.75 0 0 1 1.5 0ZM9 9a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z"/>',
    alert: '<path d="M6.457 1.047c.659-1.234 2.427-1.234 3.086 0l6.082 11.378A1.75 1.75 0 0 1 14.082 15H1.918a1.75 1.75 0 0 1-1.543-2.575Zm1.763.707a.25.25 0 0 0-.44 0L1.698 13.132a.25.25 0 0 0 .22.368h12.164a.25.25 0 0 0 .22-.368Zm.53 3.996v2.5a.75.75 0 0 1-1.5 0v-2.5a.75.75 0 0 1 1.5 0ZM9 11a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z"/>',
    stop: '<path d="M4.47.22A.749.749 0 0 1 5 0h6c.199 0 .389.079.53.22l4.25 4.25c.141.14.22.331.22.53v6a.749.749 0 0 1-.22.53l-4.25 4.25A.749.749 0 0 1 11 16H5a.749.749 0 0 1-.53-.22L.22 11.53A.749.749 0 0 1 0 11V5c0-.199.079-.389.22-.53Zm.84 1.28L1.5 5.31v5.38l3.81 3.81h5.38l3.81-3.81V5.31L10.69 1.5ZM8 4a.75.75 0 0 1 .75.75v3.5a.75.75 0 0 1-1.5 0v-3.5A.75.75 0 0 1 8 4Zm0 8a1 1 0 1 1 0-2 1 1 0 0 1 0 2Z"/>',
    copy: '<path d="M0 6.75C0 5.784.784 5 1.75 5h1.5a.75.75 0 0 1 0 1.5h-1.5a.25.25 0 0 0-.25.25v7.5c0 .138.112.25.25.25h7.5a.25.25 0 0 0 .25-.25v-1.5a.75.75 0 0 1 1.5 0v1.5A1.75 1.75 0 0 1 9.25 16h-7.5A1.75 1.75 0 0 1 0 14.25Z"/><path d="M5 1.75C5 .784 5.784 0 6.75 0h7.5C15.216 0 16 .784 16 1.75v7.5A1.75 1.75 0 0 1 14.25 11h-7.5A1.75 1.75 0 0 1 5 9.25Zm1.75-.25a.25.25 0 0 0-.25.25v7.5c0 .138.112.25.25.25h7.5a.25.25 0 0 0 .25-.25v-7.5a.25.25 0 0 0-.25-.25Z"/>',
    check: '<path d="M13.78 4.22a.75.75 0 0 1 0 1.06l-7.25 7.25a.75.75 0 0 1-1.06 0L2.22 9.28a.751.751 0 0 1 .018-1.042.751.751 0 0 1 1.042-.018L6 10.94l6.72-6.72a.75.75 0 0 1 1.06 0Z"/>',
  };
  const ALERT_ICONS = { note: 'info', tip: 'light-bulb', important: 'report', warning: 'alert', caution: 'stop' };
  const MERMAID = 'pre[lang="mermaid"], .highlight-source-mermaid > pre';
  const MATH = '[data-math-style], math-renderer';

  const icon = (name, classes = '') =>
    `<svg class="octicon octicon-${name} ${classes}" viewBox="0 0 16 16" width="16" height="16" aria-hidden="true">${ICONS[name]}</svg>`;
  // A text of `insulrWords`, which Rust gives in the user's language, with
  // `about` in its place.
  const word = (name, about) => insulrWords[name].replace('\u0001', () => about);
  const article = () => document.querySelector('article.markdown-body');
  const media = () => document.querySelector('main.insulr-media');
  const dark = () => document.documentElement.dataset.colorMode === 'dark';

  // GitHub's ids for headings (github-slugger), for GitHub's own rendering,
  // which has none.
  function slug(text, seen) {
    const base = text.trim().toLowerCase().replace(/[^\p{L}\p{M}\p{N}\p{Pc} -]/gu, '').replace(/ /g, '-');
    let id = base;
    for (let n = 1; seen.has(id); n++) id = `${base}-${n}`;
    seen.add(id);
    return id;
  }

  function headings(root) {
    const seen = new Set([...root.querySelectorAll('[id]')].map((e) => e.id));
    for (const heading of root.querySelectorAll('h1, h2, h3, h4, h5, h6')) {
      if (heading.classList.contains('sr-only')) continue;
      let anchor = heading.querySelector(':scope > a.anchor');
      if (!anchor) {
        if (!heading.id) heading.id = slug(heading.textContent, seen);
        anchor = document.createElement('a');
        anchor.className = 'anchor';
        anchor.href = `#${heading.id}`;
        anchor.setAttribute('aria-label', word('permalink', heading.textContent.trim()));
      }
      // It's drawn before the heading. After it in the document, WebKit has
      // a screen reader read no further than the heading.
      heading.prepend(anchor);
      if (!anchor.querySelector('.octicon-link')) {
        const link = document.createElement('span');
        link.className = 'octicon octicon-link';
        anchor.append(link);
      }
    }
  }

  function alerts(root) {
    for (const title of root.querySelectorAll('.markdown-alert-title')) {
      if (title.querySelector('svg')) continue;
      const kind = [...title.parentElement.classList].map((c) => c.replace('markdown-alert-', '')).find((k) => ALERT_ICONS[k]);
      if (kind) title.insertAdjacentHTML('afterbegin', icon(ALERT_ICONS[kind], 'mr-2'));
    }
  }

  function copyButtons(root) {
    for (const pre of root.querySelectorAll('pre')) {
      if (pre.matches(MERMAID) || pre.matches(MATH)) continue;
      let box = pre.parentElement;
      if (!box.classList.contains('highlight') && !box.classList.contains('insulr-code')) {
        box = document.createElement('div');
        pre.replaceWith(box);
        box.append(pre);
      }
      box.classList.add('insulr-code');
      if (box.querySelector(':scope > .insulr-copy')) continue;
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'insulr-copy';
      button.title = word('copy');
      button.innerHTML = icon('copy');
      button.addEventListener('click', () => {
        window.webkit.messageHandlers.copy.postMessage(pre.textContent);
        button.innerHTML = icon('check');
        button.classList.add('copied');
        setTimeout(() => {
          button.innerHTML = icon('copy');
          button.classList.remove('copied');
        }, 2000);
      });
      box.append(button);
    }
  }

  // Gives `to`, which replaces `from`, the lines of the source `from` comes
  // from, for : to go to.
  function sourced(to, from) {
    if (from.dataset.sourcepos) to.dataset.sourcepos = from.dataset.sourcepos;
  }

  let diagrams = 0;

  async function mermaids(root) {
    const blocks = [...root.querySelectorAll(MERMAID)];
    if (!blocks.length || typeof mermaid === 'undefined') return;
    mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', theme: dark() ? 'dark' : 'default' });
    for (const pre of blocks) {
      const box = pre.parentElement.classList.contains('highlight') ? pre.parentElement : pre;
      const id = `insulr-mermaid-${++diagrams}`;
      try {
        const { svg } = await mermaid.render(id, pre.textContent);
        const figure = document.createElement('div');
        figure.className = 'insulr-mermaid';
        figure.innerHTML = svg;
        sourced(figure, pre);
        box.replaceWith(figure);
      } catch (error) {
        document.getElementById(`d${id}`)?.remove();
        const note = document.createElement('p');
        note.className = 'insulr-error';
        note.textContent = word('undrawn', error?.message ?? error);
        box.after(note);
      }
    }
  }

  async function math(root) {
    const items = [...root.querySelectorAll(MATH)];
    if (!items.length || !window.MathJax?.startup?.promise) return;
    await MathJax.startup.promise;
    // Typesetting the document would add MathJax's styles, which hide the
    // MathML each formula carries for screen readers; tex2svg doesn't.
    if (!document.getElementById('MJX-SVG-styles')) document.head.append(MathJax.svgStylesheet());
    for (const item of items) {
      const display = item.dataset.mathStyle === 'display' || item.classList.contains('js-display-math');
      let tex = item.textContent;
      // GitHub's API keeps the delimiters: $x$, $$x$$ and $`x`$.
      if (item.localName === 'math-renderer') tex = tex.trim().replace(/^\$\$?`?/, '').replace(/`?\$\$?$/, '');
      const holder = document.createElement(display ? 'div' : 'span');
      holder.className = display ? 'insulr-math-display' : 'insulr-math';
      sourced(holder, item);
      try {
        holder.append(MathJax.tex2svg(tex, { display }));
      } catch (error) {
        holder.textContent = tex;
      }
      item.replaceWith(holder);
    }
  }

  function needs() {
    const root = article();
    const wanted = [];
    if (root?.querySelector(MERMAID) && typeof mermaid === 'undefined') wanted.push('mermaid');
    if (root?.querySelector(MATH) && !window.MathJax?.version) {
      window.MathJax = { startup: { typeset: false }, svg: { fontCache: 'local' } };
      wanted.push('mathjax');
    }
    return wanted.join(' ');
  }

  const time = (seconds) => {
    const s = Math.round(seconds);
    const [h, m, rest] = [Math.floor(s / 3600), Math.floor((s % 3600) / 60), String(s % 60).padStart(2, '0')];
    return h ? `${h}:${String(m).padStart(2, '0')}:${rest}` : `${m}:${rest}`;
  };

  // Whether an image is larger than the pane, so a click can show it at its
  // own size.
  function fit(stage, image) {
    stage.classList.toggle('zoomable', image.naturalWidth > stage.clientWidth || image.naturalHeight > stage.clientHeight);
  }

  function zoom(stage, image, event) {
    if (!stage.classList.contains('zoomable') && !stage.classList.contains('actual')) return;
    const box = image.getBoundingClientRect();
    const [x, y] = [(event.clientX - box.left) / box.width, (event.clientY - box.top) / box.height];
    if (!stage.classList.toggle('actual')) return;
    // Keep the point clicked under the pointer.
    const view = stage.getBoundingClientRect();
    stage.scrollLeft = x * image.offsetWidth - (event.clientX - view.left);
    stage.scrollTop = y * image.offsetHeight - (event.clientY - view.top);
  }

  function mediaPage(page) {
    const stage = page.querySelector('.insulr-stage');
    const facts = page.querySelector('.insulr-facts');
    // Each fact is a span of its own, before the file's size.
    const fact = (...texts) => {
      if (!facts || facts.dataset.more) return;
      const given = texts.filter(Boolean);
      if (!given.length) return;
      facts.dataset.more = given.join(' ');
      facts.prepend(...given.map((text) => {
        const span = document.createElement('span');
        span.textContent = text;
        return span;
      }));
    };
    const image = stage?.querySelector('img');
    if (image) {
      const sized = () => {
        if (image.naturalWidth) fact(`${image.naturalWidth} × ${image.naturalHeight}`);
        fit(stage, image);
      };
      if (image.complete) sized();
      else image.addEventListener('load', sized, { once: true });
      image.addEventListener('click', (event) => zoom(stage, image, event));
    }
    const player = stage?.querySelector('video, audio');
    if (player) {
      const known = () => {
        const size = player.videoWidth ? `${player.videoWidth} × ${player.videoHeight}` : '';
        fact(size, Number.isFinite(player.duration) ? time(player.duration) : '');
      };
      const failed = () => {
        const note = document.createElement('p');
        note.className = 'insulr-notice';
        note.textContent = word('unplayable');
        stage.replaceChildren(note);
      };
      if (player.error) failed();
      else player.addEventListener('error', failed, { once: true });
      if (player.readyState >= HTMLMediaElement.HAVE_METADATA) known();
      else player.addEventListener('loadedmetadata', known, { once: true });
    }
  }

  addEventListener('resize', () => {
    const stage = media()?.querySelector('.insulr-stage');
    const image = stage?.querySelector('img');
    if (image?.complete) fit(stage, image);
  });

  // Page Up and Down go to the folder's previous and next file, as the
  // arrows do beside an image; beside video and audio the arrows seek and
  // Space plays. Keys go to the player's controls while they have the focus.
  document.addEventListener('keydown', (event) => {
    const page = media();
    if (!page || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (![page, document.body, document.documentElement].includes(event.target)) return;
    const player = page.querySelector('video, audio');
    const step = (rel) => () => page.querySelector(`a[rel="${rel}"]`)?.click();
    const seek = (by) => () => {
      player.currentTime = Math.max(0, player.currentTime + by);
    };
    const play = () => (player.paused ? player.play() : player.pause());
    const keys = player
      ? { PageUp: step('prev'), PageDown: step('next'), ArrowLeft: seek(-5), ArrowRight: seek(5), ' ': play }
      : { PageUp: step('prev'), PageDown: step('next'), ArrowLeft: step('prev'), ArrowRight: step('next') };
    if (!keys[event.key]) return;
    event.preventDefault();
    keys[event.key]();
  });

  // Keys as less and vim take them, on pages of text: j and k scroll a line,
  // and so do Down and Up, whose scrolling in WebKit stutters while they're
  // held; d and u half a page, f, b and Space a page, g the top and G the
  // end; a count before one repeats it, and before G goes to that line of a file
  // shown as source, or as far through anything else as % does. ]] and [[
  // go to the next and previous heading, h and l scroll sideways. / and ?
  // search forward and back from what shows, n and N go to the next and
  // previous match. : asks for a line to go to, of a file shown as source
  // or of the Markdown file a page renders, unless GitHub rendered it; a
  // count before it is the line it starts with. Escape drops what's half
  // typed.
  const vi = { count: '', pending: '', query: '', back: false, asking: '', line: null, said: 0 };

  const lineHeight = (of = article()) => parseFloat(getComputedStyle(of).lineHeight) || 24;
  const scrollLines = (n) => window.scrollBy(0, n * lineHeight());
  const scrollPages = (n) => window.scrollBy(0, n * (window.innerHeight - 2 * lineHeight()));
  const scrollTo = (top) => window.scrollTo(0, Math.max(0, top));
  const end = () => document.documentElement.scrollHeight - window.innerHeight;

  // Line `n` of a file shown as source (see render.rs), or its last.
  function sourceLine(n) {
    const lines = article()?.querySelector('pre.insulr-source > code')?.children;
    return lines?.[Math.min(Math.max(n, 1), lines.length) - 1];
  }

  // The lines of the Markdown source a rendered block comes from, from
  // comrak's data-sourcepos ("3:1-5:12"). One that ends at column 0 ends
  // on the line before.
  function blockLines(block) {
    const [, start, last, column] = block.dataset.sourcepos.match(/^(\d+):\d+-(\d+):(\d+)/) ?? [0, 0, 0, 0];
    return { start: Number(start), end: Number(last) - (column === '0' ? 1 : 0) };
  }

  // The rendered block line `n` of the Markdown source shows in: the
  // innermost holding it that's the only one at its depth (a table's row,
  // not one of its cells), else the next block, else the last.
  function sourceBlock(n) {
    const blocks = [...article().querySelectorAll('[data-sourcepos]')]
      .filter((e) => !/^(inline|none|contents)/.test(getComputedStyle(e).display))
      .map((e) => ({ e, ...blockLines(e) }));
    const holding = blocks.filter((b) => b.start <= n && n <= b.end).map((b) => b.e);
    const inner = holding.findLast((e) => holding.every((o) => e.contains(o) || o.contains(e)));
    if (inner) return inner;
    const after = blocks.filter((b) => b.start > n);
    if (after.length) return after.reduce((a, b) => (b.start < a.start ? b : a)).e;
    return blocks.reduce((a, b) => (b.end > a.end ? b : a), blocks[0])?.e;
  }

  // Shows `target` near the top and marks it for a moment (see page.css).
  function reveal(target) {
    scrollTo(target.getBoundingClientRect().top + window.scrollY - 2 * lineHeight());
    target.classList.remove('insulr-flash');
    // Starts the animation again on a target still marked.
    void target.offsetWidth;
    target.classList.add('insulr-flash');
    target.addEventListener('animationend', () => target.classList.remove('insulr-flash'), { once: true });
  }

  // To line `n` of a file shown as source, else `n` percent of the way.
  function goTo(n) {
    const line = sourceLine(n);
    if (line) reveal(line);
    else scrollTo((end() * Math.min(n, 100)) / 100);
  }

  // To line `n` of a file shown as source, or to the block that shows it
  // on a rendered Markdown page.
  function goToLine(n) {
    const target = sourceLine(n) ?? sourceBlock(n);
    if (target) reveal(target);
  }

  // Whether the page has lines for : to go to. GitHub's rendering and
  // folders without a README have none.
  const hasLines = () => !!(sourceLine(1) ?? article()?.querySelector('[data-sourcepos]'));

  // The headings below and above the top of what shows, past one within a
  // line of the top, which is the one shown.
  function heading(down) {
    const all = [...article().querySelectorAll('h1, h2, h3, h4, h5, h6')];
    const tops = all.map((h) => h.getBoundingClientRect().top);
    const near = lineHeight();
    const next = down ? all.find((_, i) => tops[i] > near) : all.findLast((_, i) => tops[i] < -1);
    next?.scrollIntoView();
  }

  // Finds `query` from what shows, or from the last match, as window.find
  // does; a capital letter makes it match case.
  function find(back) {
    if (!vi.query) return;
    const selection = getSelection();
    if (selection.isCollapsed || !selection.rangeCount) {
      const from = back
        ? document.caretRangeFromPoint(window.innerWidth - 1, window.innerHeight - 1)
        : document.caretRangeFromPoint(1, 1);
      if (from) {
        selection.removeAllRanges();
        selection.addRange(from);
      }
    }
    const found = window.find(vi.query, /[A-Z]/.test(vi.query), back, true);
    if (!found) say(word('notFound', vi.query));
  }

  // The line at the bottom for searching and for a line to go to, made the
  // first time.
  function promptLine() {
    if (vi.line) return vi.line;
    const line = document.createElement('div');
    line.className = 'insulr-vi-line';
    const prompt = document.createElement('span');
    const input = document.createElement('input');
    input.spellcheck = false;
    line.append(prompt, input);
    document.body.append(line);
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        close();
        answer(input.value);
      } else if (event.key === 'Escape' || (event.key === 'Backspace' && !input.value)) {
        close();
      } else {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
    });
    const close = () => {
      line.classList.remove('open');
      focusPage();
    };
    vi.line = { line, prompt, input };
    return vi.line;
  }

  // Opens the line at the bottom after `kind`: / or ? for a search forward
  // or back, : for a line to go to. It starts with `text`.
  function ask(kind, text = '') {
    const { line, prompt, input } = promptLine();
    clearTimeout(vi.said);
    vi.asking = kind;
    prompt.textContent = kind;
    input.value = text;
    input.placeholder = '';
    line.classList.remove('said');
    line.classList.add('open');
    input.focus();
  }

  // Does what was asked for with what was typed.
  function answer(text) {
    if (vi.asking !== ':') {
      vi.query = text;
      vi.back = vi.asking === '?';
      find(vi.back);
    } else if (/^\s*\d+\s*$/.test(text)) {
      goToLine(Number(text));
    } else if (text.trim()) {
      say(word('notALine', text.trim()));
    }
  }

  // Says `text` in the line at the bottom for a moment.
  function say(text) {
    const { line, prompt, input } = promptLine();
    prompt.textContent = '';
    input.value = '';
    input.placeholder = text;
    line.classList.add('open', 'said');
    clearTimeout(vi.said);
    vi.said = setTimeout(() => line.classList.remove('open', 'said'), 1500);
  }

  document.addEventListener('keydown', (event) => {
    if (!article() || event.altKey || event.metaKey || event.defaultPrevented) return;
    if (event.target.closest?.('input, textarea, select, [contenteditable]')) return;
    // These two press what has the focus.
    if ([' ', 'Enter'].includes(event.key) && event.target.closest?.('a[href], button, summary')) return;
    const key = event.ctrlKey ? `C-${event.key}` : event.key;
    const count = vi.count ? Number(vi.count) : null;
    const times = count ?? 1;
    // Counts, and the second key of ]] and [[.
    if (/^[0-9]$/.test(key) && (key !== '0' || vi.count)) {
      vi.count += key;
      event.preventDefault();
      return;
    }
    const pending = vi.pending;
    vi.pending = '';
    vi.count = '';
    const run = {
      j: () => scrollLines(times),
      ArrowDown: () => scrollLines(times),
      e: () => scrollLines(times),
      'C-e': () => scrollLines(times),
      'C-n': () => scrollLines(times),
      Enter: () => scrollLines(times),
      k: () => scrollLines(-times),
      ArrowUp: () => scrollLines(-times),
      y: () => scrollLines(-times),
      'C-y': () => scrollLines(-times),
      'C-p': () => scrollLines(-times),
      d: () => scrollPages(times / 2),
      'C-d': () => scrollPages(times / 2),
      u: () => scrollPages(-times / 2),
      'C-u': () => scrollPages(-times / 2),
      f: () => scrollPages(times),
      ' ': () => scrollPages(event.shiftKey ? -times : times),
      b: () => scrollPages(-times),
      'C-b': () => scrollPages(-times),
      h: () => window.scrollBy(-times * 4 * lineHeight(), 0),
      l: () => window.scrollBy(times * 4 * lineHeight(), 0),
      g: () => (count ? goTo(count) : scrollTo(0)),
      '<': () => scrollTo(0),
      G: () => (count ? goTo(count) : scrollTo(end())),
      '>': () => scrollTo(end()),
      '%': () => scrollTo((end() * Math.min(times, 100)) / 100),
      ']': () => (pending === ']' ? heading(true) : (vi.pending = ']')),
      '[': () => (pending === '[' ? heading(false) : (vi.pending = '[')),
      '/': () => ask('/'),
      '?': () => ask('?'),
      ':': () => (hasLines() ? ask(':', count ? String(count) : '') : say(word('noLines'))),
      n: () => find(vi.back),
      N: () => find(!vi.back),
      Escape: () => getSelection().removeAllRanges(),
    }[key];
    if (!run) return;
    event.preventDefault();
    run();
  });

  function enhance() {
    const root = article();
    if (!root) {
      const page = media();
      if (page) mediaPage(page);
      return '';
    }
    headings(root);
    alerts(root);
    copyButtons(root);
    return needs();
  }

  window.insulr = {
    replace(html) {
      const root = article() ?? media();
      if (root) root.innerHTML = html;
      return enhance();
    },
    extras() {
      const root = article();
      if (!root) return;
      mermaids(root);
      math(root);
    },
    // To line `n`, as : does, for a link to a file's line.
    goToLine(n) {
      if (article()) goToLine(n);
    },
    // What's selected, as it's selected.
    selected() {
      return window.getSelection()?.toString() ?? '';
    },
  };

  const wanted = enhance();
  // #L42 is a line of the file, which a link to it asked for. GitHub's
  // rendering gets its heading ids from the code above, after the page
  // has loaded, so other fragments are gone to again.
  const asked = location.hash.match(/^#L(\d+)$/);
  if (asked && article()) goToLine(Number(asked[1]));
  else if (location.hash) document.getElementById(decodeURIComponent(location.hash.slice(1)))?.scrollIntoView();
  return wanted;
})();
