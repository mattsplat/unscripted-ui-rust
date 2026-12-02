// unscripted-ui: the page's side of components that run in the browser as WebAssembly.
//
// The components' .wasm (started by @mtjncn/runtime) holds their state, runs their actions and
// renders their templates. This file does what touches the page, which the runtime makes slow
// or can't do at all (it can't construct a WebSocket):
//
// - reads `u-*` attributes and tells the wasm what happened: `{"kind": "call" | "set" | "event"}`;
// - morphs in what it renders, and keeps `u-model` inputs in step with its state;
// - talks to the server: `#[server]` calls go as `POST`s, and the page polls for changed topics;
//   or, with `Ui::new().socket()`, all of it goes over one two-way socket that reconnects by
//   itself, on which the server also pushes data.
//
// The wasm calls `Unscripted.boot`, `.render`, `.busy`, `.call`, `.subscribe` and `.event`.
(() => {
  'use strict';

  const SOCKET = '/unscripted/socket';
  const CALL = '/unscripted/call';
  const CHANGES = '/unscripted/changes';
  const UPLOAD = '/unscripted/upload';
  // `unscripted_scripts()` says how this app talks to its server.
  const me = document.currentScript;
  const TRANSPORT = me?.dataset.transport ?? 'http';
  const POLL = Number(me?.dataset.poll ?? 5000);
  // How far topics' versions had got when the page was rendered: a topic's first poll compares
  // against it, so a change made since isn't missed.
  let since = Number(me?.dataset.since ?? 0);
  const EVENTS = ['click', 'dblclick', 'submit', 'input', 'change', 'keydown', 'keyup', 'focusin', 'focusout'];
  const WINDOW_EVENTS = [...EVENTS, 'resize', 'scroll'];
  const ALIASES = { focusin: 'focus', focusout: 'blur' };
  const KEYS = {
    enter: 'Enter', escape: 'Escape', space: ' ', tab: 'Tab', up: 'ArrowUp', down: 'ArrowDown',
    left: 'ArrowLeft', right: 'ArrowRight', delete: 'Delete', backspace: 'Backspace',
  };
  const LOADING_DELAY = 200;

  const style = document.createElement('style');
  style.textContent = [
    '[u-loading]:not([u-loading-active]),[u-loading\\.delay]:not([u-loading-active])',
    '[u-loading\\.remove][u-loading-active],[u-loading\\.remove\\.delay][u-loading-active],[u-loading\\.delay\\.remove][u-loading-active]',
    'html:not([u-is-offline]) [u-offline]',
    'html[u-is-offline] [u-online]',
  ].map((selector) => `${selector}{display:none!important}`).join('') +
    '[u-transition]{transition:opacity .15s ease}' +
    '[u-transition].u-enter-from,[u-transition].u-leave-to{opacity:0}';
  document.head.append(style);

  /** The wasm's callback: everything this tells it goes through here, as JSON. */
  let wasm = null;
  /** What happened before the wasm started: sent once it has. */
  const early = [];
  /** Messages on their way to the wasm, in order: one may wait for a paint first (see `call`). */
  const outbox = [];
  let flushing = false;
  /** How many times the wasm has called `busy`, and the components it has busy, by id. */
  const busyCalls = new Map();
  const running = new Set();

  /**
   * Tells the wasm. With `loading`, the name of an action or field the component has a
   * `u-loading` for, that's shown first, and the message goes once the browser has painted it:
   * the wasm runs on the page's thread, so nothing paints while it works.
   */
  function tell(message, loading = null) {
    if (!wasm || early.length) return early.push(message);
    outbox.push({ message, loading });
    if (!flushing) flush();
  }

  function flush() {
    flushing = true;
    while (outbox.length) {
      const next = outbox[0];
      // A message sent before this one may have made the component busy: then this waits its turn.
      if (next.loading && !next.shown && running.has(next.message.root)) next.loading = null;
      if (next.loading && !next.shown) {
        next.shown = true;
        busy(next.message.root, next.loading, true);
        afterPaint(flush);
        return;
      }
      outbox.shift();
      const before = busyCalls.get(next.message.root);
      try {
        wasm(JSON.stringify(next.message));
      } catch (error) {
        console.error(error);
      }
      // The wasm didn't start it, as for `$refresh`: hide what was shown for it.
      if (next.loading && busyCalls.get(next.message.root) === before) busy(next.message.root, next.loading, false);
    }
    flushing = false;
  }

  /** Runs `fn` just after the browser's next paint: a frame callback runs just before it. */
  function afterPaint(fn) {
    let done = false;
    const once = () => {
      if (done) return;
      done = true;
      fn();
    };
    requestAnimationFrame(() => setTimeout(once));
    // A hidden tab doesn't paint.
    setTimeout(once, 1000);
  }

  const rootOf = (el) => el.closest('[u-component]');
  let nextId = 1;
  /** A component element's id, given when it's first needed: a click before the wasm starts needs one. */
  const idOf = (root) => {
    if (!root.hasAttribute('u-id')) root.setAttribute('u-id', `u${nextId++}`);
    return root.getAttribute('u-id');
  };
  /** The root's own elements: not ones inside a component it holds. */
  const own = (root) => [root, ...root.querySelectorAll('*')].filter((el) => rootOf(el) === root);
  const attributes = (el, name) =>
    [...el.attributes].filter((a) => a.name === name || a.name.startsWith(`${name}.`))
      .map((a) => ({ name: a.name, value: a.value, modifiers: a.name.split('.').slice(1) }));

  /** Component elements the wasm has: given to it by `roots`, or rendered by it. */
  const given = new WeakSet();

  /** Lists the components on the page not yet given to the wasm, each with its id. */
  function roots(within = document) {
    const found = [];
    for (const root of within.querySelectorAll('[u-component]')) {
      if (given.has(root)) continue;
      given.add(root);
      let data = null;
      try {
        data = JSON.parse(root.getAttribute('u-data') || 'null');
      } catch {}
      const parent = root.parentElement?.closest('[u-component]');
      found.push({
        id: idOf(root),
        component: root.getAttribute('u-component'),
        data,
        parent: parent ? idOf(parent) : null,
        key: root.getAttribute('u-child'),
        tag: root.tagName.toLowerCase(),
      });
    }
    return found;
  }

  // ---- Events ---------------------------------------------------------------------------------

  for (const type of EVENTS) {
    document.addEventListener(type, (event) => {
      if (type === 'click') outside(event);
      const root = event.target instanceof Element ? rootOf(event.target) : null;
      if (!root) return;
      if (type === 'input' || type === 'change') model(event, type, root);
      dispatch(event, root, ALIASES[type] ?? type);
    }, true);
  }

  /** Runs each `u-on:<type>` from the target up to its component's root. */
  function dispatch(event, root, type) {
    for (let el = event.target; el; el = el.parentElement) {
      for (const attr of attributes(el, `u-on:${type}`)) {
        if (attr.modifiers.includes('window') || attr.modifiers.includes('outside')) continue;
        if (!passes(event, el, attr)) continue;
        if (run(event, root, el, attr) === 'stop') return;
      }
      if (el === root) return;
    }
  }

  function run(event, root, el, attr) {
    if (attr.modifiers.includes('prevent')) event.preventDefault();
    const confirm = el.getAttribute('u-confirm');
    if (confirm !== null && !window.confirm(confirm)) return 'stop';
    // A submitted form is locked while its action runs: see `busy`.
    if (event.type === 'submit') root.unscriptedForm = { form: event.target.closest('form'), method: parse(attr.value).method };
    call(root, attr.value);
    if (attr.modifiers.includes('stop')) {
      event.stopPropagation();
      return 'stop';
    }
  }

  /** `.once` handlers that have run, by element. */
  const ran = new WeakMap();

  function passes(event, el, { name, modifiers }) {
    if (modifiers.includes('self') && event.target !== el) return false;
    for (const mod of ['ctrl', 'shift', 'alt', 'meta']) {
      if (modifiers.includes(mod) && !event[`${mod}Key`]) return false;
    }
    if ('key' in event) {
      const keys = modifiers.filter((m) => KEYS[m] || m.length === 1);
      if (keys.length && !keys.some((m) => (KEYS[m] ?? m) === event.key.toLowerCase() || KEYS[m] === event.key)) return false;
    }
    if (modifiers.includes('once')) {
      const done = ran.get(el) ?? new Set();
      if (done.has(name)) return false;
      ran.set(el, done.add(name));
    }
    return true;
  }

  /** The `.window` and `.outside` handlers on the page: rebuilt for a root when it renders. */
  let special = [];

  function wire(root) {
    special = special.filter((entry) => entry.root !== root && entry.el.isConnected);
    for (const el of own(root)) {
      for (const attr of el.attributes) {
        if (!attr.name.startsWith('u-on:')) continue;
        const [name, ...modifiers] = attr.name.split('.');
        const placement = modifiers.includes('window') ? 'window' : modifiers.includes('outside') ? 'outside' : null;
        if (placement) special.push({ root, el, placement, type: name.slice(5), attr: { name: attr.name, value: attr.value, modifiers } });
      }
    }
  }

  for (const type of WINDOW_EVENTS) {
    window.addEventListener(type, (event) => {
      for (const entry of special) {
        if (entry.placement !== 'window' || (ALIASES[type] ?? type) !== entry.type || !entry.el.isConnected) continue;
        if (passes(event, entry.el, entry.attr)) run(event, entry.root, entry.el, entry.attr);
      }
    });
  }

  /** `u-on:click.outside`: a click anywhere but in the element. */
  function outside(event) {
    for (const entry of special) {
      if (entry.placement !== 'outside' || entry.type !== 'click' || !entry.el.isConnected) continue;
      if (entry.el.contains(event.target) || !entry.el.offsetParent) continue;
      if (passes(event, entry.el, entry.attr)) run(event, entry.root, entry.el, entry.attr);
    }
  }

  /**
   * Parses `save`, `remove(3)`, `move(1, "up")` or `$parent.save()`. Arguments are JSON, except
   * that strings may be in single quotes and object keys may be bare, as in `{id: 3}`.
   */
  function parse(expression) {
    const match = expression.trim().match(/^([\w$.]+)\s*(?:\((.*)\))?$/s);
    if (!match) throw new Error(`[unscripted] can't read the action "${expression}"`);
    const args = match[2]?.trim();
    if (!args) return { method: match[1], args: [] };
    try {
      return { method: match[1], args: JSON.parse(`[${args}]`) };
    } catch {
      const strings = [];
      const json = args
        .replace(/"(?:\\.|[^"\\])*"|'((?:\\.|[^'\\])*)'/g, (whole, single) => {
          strings.push(single === undefined ? whole : JSON.stringify(single.replace(/\\'/g, "'")));
          return `\u0000${strings.length - 1}\u0000`;
        })
        .replace(/([{,]\s*)([A-Za-z_$][\w$]*)(\s*:)/g, '$1"$2"$3')
        .replace(/\u0000(\d+)\u0000/g, (_, index) => strings[index]);
      return { method: match[1], args: JSON.parse(`[${json}]`) };
    }
  }

  function call(root, expression) {
    const { method, args } = parse(expression);
    if (method === '$dispatch') return tell({ kind: 'event', name: args[0], payload: args[1] ?? null });
    if (method === '$dispatchTo') return tell({ kind: 'event', to: args[0], name: args[1], payload: args[2] ?? null });
    if (method === '$set') {
      root.unscriptedSets = (root.unscriptedSets ?? 0) + 1;
      return tell({ kind: 'set', root: idOf(root), path: args[0], value: args[1] });
    }
    if (method.startsWith('$parent.')) {
      const parent = root.parentElement && rootOf(root.parentElement);
      if (!parent) return console.error(`[unscripted] ${expression}: this component has no parent`);
      return call(parent, `${method.slice(8)}(${JSON.stringify(args).slice(1, -1)})`);
    }
    tell({ kind: 'call', root: idOf(root), method, args }, method !== '$refresh' && loads(root, method) ? method : null);
  }

  /** Whether a `u-loading`'s value (`save` or `save, publish`) names this action or field. */
  const names = (value, name) => value.split(',').some((n) => n.trim() === name);

  /**
   * Whether the component has a `u-loading` that names this action or field and shows (or hides)
   * at once, and isn't busy with another action: then `tell` shows it before the wasm starts.
   */
  function loads(root, name) {
    if (!wasm || running.has(idOf(root))) return false;
    return own(root).some((el) => {
      const attr = attributes(el, 'u-loading')[0];
      return attr && !attr.modifiers.includes('delay') && names(attr.value, name);
    });
  }

  // ---- u-model --------------------------------------------------------------------------------

  const modelAttr = (el) => attributes(el, 'u-model')[0] ?? null;

  /** `u-model` sets the field as you type (`.lazy` or `.blur`: when the field is left). */
  function model(event, type, root) {
    const el = event.target;
    const bound = modelAttr(el);
    if (!bound) return;
    const { value: path, modifiers } = bound;
    if (el.type === 'file') {
      if (type === 'change') upload(el, root, path);
      return;
    }
    const toggles = el.type === 'checkbox' || el.type === 'radio' || el.tagName === 'SELECT';
    const lazy = modifiers.includes('lazy') || modifiers.includes('blur');
    if (type === 'input' && (toggles || lazy)) return;
    if (type === 'change' && !toggles && !lazy) return;
    root.unscriptedSets = (root.unscriptedSets ?? 0) + 1;
    // `u-loading="field"` shows while the `updated` hook runs for it.
    const field = path.split('.')[0];
    tell({ kind: 'set', root: idOf(root), path, value: read(el, root, path, modifiers) }, loads(root, field) ? field : null);
  }

  function read(el, root, path, modifiers) {
    if (el.type === 'checkbox') {
      const current = get(state(root), path);
      if (Array.isArray(current)) {
        const list = current.filter((v) => String(v) !== el.value);
        return el.checked ? [...list, el.value] : list;
      }
      return el.checked;
    }
    if (el.tagName === 'SELECT' && el.multiple) return [...el.selectedOptions].map((o) => o.value);
    const value = el.value;
    if (modifiers.includes('number')) return value === '' ? null : Number(value);
    if (modifiers.includes('boolean')) return value === 'true' || value === '1';
    return value;
  }

  /** Each root's state, as the wasm last rendered it. */
  const states = new WeakMap();
  const state = (root) => {
    if (states.has(root)) return states.get(root);
    // Before the wasm has rendered it: the state the server rendered.
    try {
      return JSON.parse(root.getAttribute('u-data') || '{}') ?? {};
    } catch {
      return {};
    }
  };
  const get = (object, path) => path.split('.').reduce((v, key) => (v == null ? v : v[key]), object);

  /**
   * Puts the state in the root's `u-model` inputs. The focused one too, unless what's been typed
   * in it hasn't all reached the state yet (`caughtUp`), as when an action is still running.
   */
  function syncModels(root, caughtUp) {
    const values = state(root);
    for (const el of root.querySelectorAll('input, textarea, select')) {
      const bound = modelAttr(el);
      if (!bound || rootOf(el) !== root || el.type === 'file' || (el === document.activeElement && !caughtUp)) continue;
      const value = get(values, bound.value);
      if (el.type === 'checkbox') el.checked = Array.isArray(value) ? value.map(String).includes(el.value) : !!value;
      else if (el.type === 'radio') el.checked = String(value) === el.value;
      else if (el.tagName === 'SELECT' && el.multiple) {
        for (const option of el.options) option.selected = (value ?? []).map(String).includes(option.value);
      } else if (el === document.activeElement && JSON.stringify(read(el, root, bound.value, bound.modifiers)) === JSON.stringify(value ?? null)) {
        // What's typed already means this value, as `4.` does for `u-model.number`: leave it be.
      } else if (el.value !== String(value ?? '')) setValue(el, String(value ?? ''));
    }
  }

  /**
   * Sets a field's text. In the focused field, the caret and selection stay with the text around
   * them, judged by what the old and new text have in common at each end, and so does its scroll.
   */
  function setValue(el, value) {
    if (el !== document.activeElement) {
      el.value = value;
      return;
    }
    const old = el.value;
    const { scrollTop, scrollLeft } = el;
    let start = null, end = null, direction = 'none';
    try {
      ({ selectionStart: start, selectionEnd: end, selectionDirection: direction } = el);
    } catch {}
    el.value = value;
    if (start !== null && end !== null) {
      const most = Math.min(old.length, value.length);
      let prefix = 0;
      while (prefix < most && old[prefix] === value[prefix]) prefix++;
      let suffix = 0;
      while (suffix < most - prefix && old[old.length - 1 - suffix] === value[value.length - 1 - suffix]) suffix++;
      // Before the change: where it was. After it: moved by it. In it: at the end of the new text.
      const moved = (at) => (at <= prefix ? at : at >= old.length - suffix ? at + value.length - old.length : value.length - suffix);
      try {
        el.setSelectionRange(moved(start), moved(end), direction);
      } catch {}
    }
    el.scrollTop = scrollTop;
    el.scrollLeft = scrollLeft;
  }

  // ---- What the wasm calls ------------------------------------------------------------------

  function byId(id) {
    return document.querySelector(`[u-id="${CSS.escape(id)}"]`);
  }

  /** Morphs in a component the wasm rendered, then starts what's new in it. */
  function render(id, html, json, sets) {
    const before = byId(id);
    if (!before) return;
    const template = document.createElement('template');
    template.innerHTML = html.trim();
    morph(before, template.content.firstElementChild);
    // The morph replaces an element whose tag changed, such as a lazy child's `<div>` placeholder.
    const root = before.isConnected ? before : byId(id);
    if (!root) return;
    given.add(root);
    try {
      states.set(root, JSON.parse(json));
    } catch {}
    syncModels(root, sets >= (root.unscriptedSets ?? 0));
    wire(root);
    poll(root);
    init(root);
    url(root);
    root.querySelectorAll('[u-lazy]').forEach((el) => lazy.observe(el));
  }

  /** Shows `u-loading` elements while their action runs (`.delay`: only after 200 ms). */
  function busy(id, method, on) {
    const root = byId(id);
    if (!root) return;
    for (const el of own(root)) {
      const attr = attributes(el, 'u-loading')[0];
      if (!attr) continue;
      const active = on && (!attr.value.trim() || names(attr.value, method));
      clearTimeout(el.unscriptedDelay);
      if (active && attr.modifiers.includes('delay')) {
        el.unscriptedDelay = setTimeout(() => el.toggleAttribute('u-loading-active', true), LOADING_DELAY);
      } else {
        el.toggleAttribute('u-loading-active', active);
      }
    }
    root.toggleAttribute('u-busy', on);
    if (on && root.unscriptedForm?.method === method) {
      root.unscriptedUnlock = lock(root.unscriptedForm.form);
      root.unscriptedForm = null;
    } else if (!on && root.unscriptedUnlock) {
      root.unscriptedUnlock();
      root.unscriptedUnlock = null;
    }
  }

  /** The inputs `readOnly` works on: the others are disabled instead. */
  const TYPED = /^(text|search|url|tel|email|password|number|date|month|week|time|datetime-local)$/;

  /**
   * Makes a form's text fields read-only and disables the rest (buttons, checkboxes, radios,
   * selects); returns what undoes exactly that, leaving what the page had disabled as it was.
   */
  function lock(form) {
    const changed = [];
    for (const el of form.elements) {
      if (!['INPUT', 'SELECT', 'TEXTAREA', 'BUTTON'].includes(el.tagName) || el.type === 'hidden' || el.disabled) continue;
      const property = el.tagName === 'TEXTAREA' || (el.tagName === 'INPUT' && TYPED.test(el.type)) ? 'readOnly' : 'disabled';
      if (el[property]) continue;
      el[property] = true;
      changed.push([el, property]);
    }
    return () => changed.forEach(([el, property]) => (el[property] = false));
  }

  // ---- Morph ----------------------------------------------------------------------------------

  /** Attributes the page sets itself, which a render mustn't take away. */
  const KEEP = new Set(['u-loading-active', 'u-busy', 'u-data', 'u-id']);

  /** Makes `from` look like `to`, keeping the elements that are still there. */
  function morph(from, to) {
    // A child its parent already has: the child renders itself, so keep it.
    if (to.nodeType === Node.ELEMENT_NODE && to.hasAttribute('u-placeholder') && from.nodeType === Node.ELEMENT_NODE &&
      from.getAttribute('u-id') === to.getAttribute('u-id')) return;
    if (from.nodeType !== to.nodeType || from.nodeName !== to.nodeName) {
      from.replaceWith(to);
      return;
    }
    if (from.nodeType !== Node.ELEMENT_NODE) {
      if (from.nodeValue !== to.nodeValue) from.nodeValue = to.nodeValue;
      return;
    }
    if (from.hasAttribute('u-ignore')) return;

    for (const attr of [...from.attributes]) {
      if (!to.hasAttribute(attr.name) && !KEEP.has(attr.name)) from.removeAttribute(attr.name);
    }
    for (const attr of to.attributes) {
      if (from.getAttribute(attr.name) !== attr.value) from.setAttribute(attr.name, attr.value);
    }
    if (!modelAttr(from) && from !== document.activeElement) {
      if (from.tagName === 'INPUT') {
        from.checked = to.hasAttribute('checked');
        if (from.type !== 'checkbox' && from.type !== 'radio' && from.type !== 'file') from.value = to.getAttribute('value') ?? '';
      } else if (from.tagName === 'TEXTAREA') {
        from.value = to.textContent;
      }
    }
    if (from.tagName !== 'TEXTAREA') morphChildren(from, to);
  }

  const keyOf = (node) =>
    node.nodeType === Node.ELEMENT_NODE && !node.hasAttribute('u-leaving')
      ? node.getAttribute('u-key') ?? node.getAttribute('u-id') ?? (node.id || null)
      : null;

  function morphChildren(from, to) {
    const keyed = new Map();
    for (const child of from.childNodes) {
      const key = keyOf(child);
      if (key !== null) keyed.set(key, child);
    }
    const kept = new Set([...to.childNodes].map(keyOf).filter((key) => key !== null));
    const gone = (node) =>
      node.nodeType === Node.ELEMENT_NODE && (node.hasAttribute('u-leaving') || (keyOf(node) !== null && !kept.has(keyOf(node))));

    let current = from.firstChild;
    for (const next of [...to.childNodes]) {
      while (current && gone(current)) {
        const stale = current;
        current = current.nextSibling;
        discard(stale);
      }
      const key = keyOf(next);
      let match = null;
      if (key !== null) {
        match = keyed.get(key) ?? null;
        keyed.delete(key);
      } else if (current && keyOf(current) === null && current.nodeName === next.nodeName) {
        match = current;
      }
      if (match) {
        if (match !== current) from.insertBefore(match, current);
        current = match.nextSibling;
        morph(match, next);
      } else {
        from.insertBefore(next, current);
        if (next.nodeType === Node.ELEMENT_NODE && next.hasAttribute('u-transition')) enter(next);
      }
    }
    while (current) {
      const stale = current;
      current = current.nextSibling;
      discard(stale);
    }
  }

  function discard(node) {
    if (node.nodeType === Node.ELEMENT_NODE && node.hasAttribute('u-transition')) leave(node);
    else node.remove();
  }

  function enter(el) {
    el.classList.add('u-enter-from');
    requestAnimationFrame(() => requestAnimationFrame(() => el.classList.remove('u-enter-from')));
  }

  function leave(el) {
    if (el.hasAttribute('u-leaving')) return;
    el.setAttribute('u-leaving', '');
    el.classList.add('u-leave-to');
    const done = () => el.remove();
    el.addEventListener('transitionend', done, { once: true });
    setTimeout(done, 1000);
  }

  // ---- u-init and u-poll -----------------------------------------------------------------------

  const inited = new WeakSet();

  /** Calls each `u-init` once, when its element first appears. */
  function init(root) {
    for (const el of own(root)) {
      if (!el.hasAttribute('u-init') || inited.has(el)) continue;
      inited.add(el);
      call(root, el.getAttribute('u-init').trim() || '$refresh');
    }
  }

  const polls = new Map();

  /** `u-poll.5s="action"`: calls the action on a timer, 2 s by default, while the tab is shown. */
  function poll(root) {
    for (const el of own(root)) {
      const attr = attributes(el, 'u-poll')[0];
      const spec = attr ? `${attr.name}=${attr.value}` : null;
      const running = polls.get(el);
      if (running && running.spec === spec) continue;
      if (running) {
        clearInterval(running.timer);
        polls.delete(el);
      }
      if (!attr) continue;
      let ms = 2000;
      for (const m of attr.modifiers) {
        const match = m.match(/^(\d+)(ms|s)$/);
        if (match) ms = Number(match[1]) * (match[2] === 's' ? 1000 : 1);
      }
      const timer = setInterval(() => {
        if (!el.isConnected) {
          clearInterval(timer);
          polls.delete(el);
        } else if (!document.hidden) {
          call(root, attr.value.trim() || '$refresh');
        }
      }, ms);
      polls.set(el, { spec, timer });
    }
  }

  // ---- Talking to the server --------------------------------------------------------------

  let socket = null;
  let delay = 250;
  /** The topics the page listens to: `push` (data, socket only) and `changed`. */
  let topics = { push: [], changed: [] };
  /** Calls sent and not yet answered, by id: the component that made each. */
  const waiting = new Map();
  let warnedPush = false;

  function connect() {
    const url = new URL(SOCKET, location.href);
    url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
    socket = new WebSocket(url);
    socket.onopen = () => {
      delay = 250;
      socket.send(JSON.stringify({ subscribe: [...new Set([...topics.push, ...topics.changed])] }));
      // Something may have changed while the socket was down.
      if (isOnline === false) topics.changed.forEach((topic) => tell({ kind: 'changed', topic }));
      online(true);
    };
    socket.onmessage = (event) => {
      let message;
      try {
        message = JSON.parse(event.data);
      } catch {
        return;
      }
      if ('push' in message) tell({ kind: 'push', topic: message.push, data: message.data });
      else if ('changed' in message) tell({ kind: 'changed', topic: message.changed });
      else if ('stream' in message) streamed(waiting.get(message.id), [message.stream]);
      else if ('id' in message) {
        waiting.delete(message.id);
        tell({ kind: 'reply', ...message });
      }
    };
    socket.onclose = () => {
      for (const id of waiting.keys()) tell({ kind: 'reply', id, err: { status: 0, message: 'the connection dropped' } });
      waiting.clear();
      online(false);
      setTimeout(connect, (delay = Math.min(delay * 2, 5000)));
    };
  }

  /** Without the socket: asks the server, every few seconds, which topics changed. */
  const versions = new Map();
  async function pollChanges() {
    if (!topics.changed.length || document.hidden) return;
    const sent = Object.fromEntries(topics.changed.map((topic) => [topic, versions.get(topic) ?? 0]));
    try {
      const response = await post(CHANGES, { topics: sent });
      if (!response.ok) return;
      const { versions: now } = await response.json();
      online(true);
      for (const [topic, version] of Object.entries(now)) {
        const seen = versions.get(topic);
        versions.set(topic, version);
        if (seen === undefined ? version > since : seen !== version) tell({ kind: 'changed', topic });
      }
    } catch {
      online(false);
    }
  }

  let isOnline = null;
  /** Tells the components (`#[on("online")]`, `#[on("offline")]`) and the page (`u-offline`). */
  function online(state) {
    document.documentElement.toggleAttribute('u-is-offline', !state);
    if (state === isOnline) return;
    const first = isOnline === null;
    isOnline = state;
    if (!first || !state) tell({ kind: state ? 'online' : 'offline' });
  }

  function headers(extra = {}) {
    return { 'X-Requested-With': 'XMLHttpRequest', ...csrf(), ...extra };
  }

  function csrf() {
    const meta = document.querySelector('meta[name="csrf-token"]');
    if (meta) return { 'X-CSRF-TOKEN': meta.content };
    const cookie = document.cookie.split('; ').find((c) => c.startsWith('XSRF-TOKEN='));
    return cookie ? { 'X-XSRF-TOKEN': decodeURIComponent(cookie.slice(11)) } : {};
  }

  /** Posts as ui.js does: one JSON-encoded string, which the server's input middleware leaves alone. */
  const post = (url, body) =>
    fetch(url, {
      method: 'POST',
      headers: headers({ 'Content-Type': 'application/json', Accept: 'application/json' }),
      body: JSON.stringify({ update: JSON.stringify(body) }),
    });

  /** Sends a `#[server]` call: on the socket, or as a `POST`. */
  async function serverCall(json) {
    const message = JSON.parse(json);
    if (socket?.readyState === WebSocket.OPEN) {
      waiting.set(message.id, message.root);
      socket.send(json);
      return;
    }
    try {
      const response = await post(CALL, message);
      if (response.status === 419) {
        if (window.confirm('This page has expired. Reload it?')) location.reload();
        tell({ kind: 'reply', id: message.id, err: { status: 419, message: 'the page expired' } });
        return;
      }
      if (!response.ok) {
        tell({ kind: 'reply', id: message.id, err: { status: response.status, message: (await response.text()).slice(0, 500) } });
        return;
      }
      if (TRANSPORT === 'http') online(true);
      const reply = await response.json();
      if (reply.streams) streamed(message.root, reply.streams);
      tell({ kind: 'reply', ...reply });
    } catch {
      online(false);
      tell({ kind: 'reply', id: message.id, err: { status: 0, message: "the server can't be reached" } });
    }
  }

  /** Text a server function streamed, into its component's `u-stream` elements. */
  function streamed(id, chunks) {
    const root = id && byId(id);
    if (!root) return;
    for (const { to, text } of chunks) {
      for (const el of own(root).filter((el) => el.getAttribute('u-stream') === to)) el.textContent += text;
    }
  }

  /** Uploads a file input's files as soon as they're chosen; the field gets an `Upload` for each. */
  async function upload(el, root, path) {
    const body = new FormData();
    for (const file of el.files) body.append('files[]', file);
    busy(idOf(root), path, true);
    try {
      const response = await fetch(UPLOAD, { method: 'POST', headers: headers({ Accept: 'application/json' }), body });
      if (!response.ok) throw new Error(`${response.status}: ${(await response.text()).slice(0, 300)}`);
      const { files } = await response.json();
      root.unscriptedSets = (root.unscriptedSets ?? 0) + 1;
      tell({ kind: 'set', root: idOf(root), path, value: el.multiple ? files : files[0] ?? null });
    } catch (error) {
      failed(0, `The upload didn't work: ${error.message}`);
    } finally {
      busy(idOf(root), path, false);
    }
  }

  window.addEventListener('offline', () => online(false));
  window.addEventListener('online', () => (TRANSPORT === 'http' || socket?.readyState === WebSocket.OPEN) && online(true));

  // ---- Lazy components, the address bar, navigation, failures ------------------------------

  /** Mounts a lazy child once its placeholder is on screen, through the server. */
  const lazy = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      const el = entry.target;
      lazy.unobserve(el);
      if (!el.hasAttribute('u-id')) el.setAttribute('u-id', `u${nextId++}`);
      const parent = el.getAttribute('u-parent') ?? (el.parentElement?.closest('[u-component]') && idOf(el.parentElement.closest('[u-component]')));
      tell({
        kind: 'lazy', root: idOf(el), name: el.getAttribute('u-lazy'), props: el.getAttribute('u-props'), parent, key: el.getAttribute('u-child'),
        // The page's query string, for `#[url]` fields.
        query: location.search,
      });
    }
  });

  /** Puts the component's `#[url]` fields in the address bar. Empty values are left out. */
  function url(root) {
    const fields = JSON.parse(root.getAttribute('u-url') || '[]');
    if (!fields.length) return;
    const values = state(root);
    const params = new URLSearchParams(location.search);
    for (const field of fields) {
      const value = values[field];
      if (value === '' || value === null || value === undefined || value === false) params.delete(field);
      else params.set(field, typeof value === 'object' ? JSON.stringify(value) : String(value));
    }
    const query = params.toString();
    const next = `${location.pathname}${query ? `?${query}` : ''}${location.hash}`;
    if (next !== `${location.pathname}${location.search}${location.hash}`) history.replaceState(history.state, '', next);
  }

  document.addEventListener('click', (event) => {
    const link = event.target instanceof Element ? event.target.closest('a[u-navigate]') : null;
    if (!link || event.defaultPrevented || event.button !== 0) return;
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || (link.target && link.target !== '_self')) return;
    const target = new URL(link.href, location.href);
    if (target.origin !== location.origin) return;
    event.preventDefault();
    navigate(target.href, true);
  });

  window.addEventListener('popstate', (event) => {
    if (event.state?.unscripted) navigate(location.href, false);
  });

  const isStyle = (el) => el.tagName === 'STYLE' || (el.tagName === 'LINK' && /(^|\s)stylesheet(\s|$)/i.test(el.rel));
  /** The `<head>` styles that came with a page, which navigating swaps: not ones a script added. */
  const pageStyles = new WeakSet();

  /** Swaps in the next page's body, keeping `u-persist` elements, and starts its components. */
  async function navigate(href, push = true) {
    let html;
    try {
      const response = await fetch(href, { headers: { Accept: 'text/html', 'X-Unscripted-Navigate': '1' } });
      if (!(response.headers.get('content-type') ?? '').includes('html')) throw new Error('not a page');
      html = await response.text();
      href = response.url || href;
    } catch {
      location.href = href;
      return;
    }
    const next = new DOMParser().parseFromString(html, 'text/html');
    since = Number(next.querySelector('script[data-since]')?.dataset.since ?? since);
    for (const el of document.querySelectorAll('[u-persist]')) {
      const twin = next.querySelector(`[u-persist="${CSS.escape(el.getAttribute('u-persist'))}"]`);
      if (twin) twin.replaceWith(el);
    }
    const identity = (el) => `${el.tagName}|${el.getAttribute('src') ?? el.getAttribute('href') ?? el.outerHTML}`;
    const present = new Set([...document.head.children].map(identity));
    const wanted = new Set([...next.head.children].map(identity));
    // The old page's styles that the new one doesn't have go once its body is in.
    const stale = [...document.head.children].filter((el) => pageStyles.has(el) && !wanted.has(identity(el)));
    for (const el of next.head.children) {
      if (el.tagName === 'TITLE' || present.has(identity(el))) continue;
      const added = el.tagName === 'SCRIPT' ? revive(el) : el.cloneNode(true);
      if (isStyle(added)) pageStyles.add(added);
      document.head.append(added);
    }
    document.title = next.title;
    const loaded = new Set([...document.scripts].map((s) => s.src).filter(Boolean));
    const body = document.adoptNode(next.body);
    for (const script of body.querySelectorAll('script')) {
      if (!(script.src && loaded.has(script.src))) script.replaceWith(revive(script));
    }
    document.body.replaceWith(body);
    stale.forEach((el) => el.remove());
    if (push) history.pushState({ unscripted: true }, '', href);
    const hash = new URL(href).hash;
    if (hash && document.querySelector(hash)) document.querySelector(hash).scrollIntoView();
    else if (push) window.scrollTo(0, 0);
    // Components carried over in a `u-persist` element keep running, as they are.
    const kept = [...document.querySelectorAll('[u-component][u-id]')].filter((el) => given.has(el)).map(idOf);
    tell({ kind: 'page', kept, roots: roots() });
    document.querySelectorAll('[u-lazy]').forEach((el) => lazy.observe(el));
  }

  /** A copy of a script that runs when it's added, as a parsed one wouldn't. */
  function revive(script) {
    const copy = document.createElement('script');
    for (const attr of script.attributes) copy.setAttribute(attr.name, attr.value);
    copy.textContent = script.textContent;
    return copy;
  }

  /** Shows a failure over the page, as Livewire does. Click or Escape closes it. */
  function failed(status, message) {
    document.getElementById('unscripted-error')?.remove();
    const overlay = document.createElement('div');
    overlay.id = 'unscripted-error';
    overlay.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:rgba(0,0,0,.55);display:flex;align-items:center;justify-content:center;padding:4vh 4vw';
    const box = document.createElement('pre');
    box.style.cssText = 'background:#fff;color:#1f2328;max-width:48rem;max-height:80vh;overflow:auto;padding:1rem 1.25rem;border-radius:10px;white-space:pre-wrap;font:14px/1.5 ui-monospace,monospace';
    box.textContent = `${status ? `${status}\n\n` : ''}${message}`;
    overlay.append(box);
    const close = () => {
      overlay.remove();
      document.removeEventListener('keydown', escape);
    };
    const escape = (event) => event.key === 'Escape' && close();
    overlay.addEventListener('click', close);
    document.addEventListener('keydown', escape);
    document.body.append(overlay);
  }

  // ---- The API --------------------------------------------------------------------------------

  window.Unscripted = {
    /** The wasm starts: it gets the page's components, and what happened meanwhile. */
    boot(handler) {
      wasm = handler;
      setTimeout(() => early.splice(0).forEach((message) => tell(message)));
      for (const el of document.head.children) if (isStyle(el) && el !== style) pageStyles.add(el);
      if (TRANSPORT === 'socket') {
        if (!socket) connect();
      } else {
        setInterval(pollChanges, POLL);
      }
      if (!history.state?.unscripted) history.replaceState({ ...history.state, unscripted: true }, '');
      document.querySelectorAll('[u-lazy]').forEach((el) => lazy.observe(el));
      return JSON.stringify(roots());
    },
    render,
    busy(id, method, on) {
      busyCalls.set(id, (busyCalls.get(id) ?? 0) + 1);
      if (on) running.add(id);
      else running.delete(id);
      busy(id, method, on);
    },
    call: serverCall,
    subscribe(json) {
      topics = JSON.parse(json);
      if (topics.push.length && TRANSPORT !== 'socket' && !warnedPush) {
        warnedPush = true;
        console.warn('[unscripted] a component listens with #[on(push = ...)], which needs Ui::new().socket(): use #[on(changed = ...)] to poll');
      }
      if (socket?.readyState === WebSocket.OPEN) {
        socket.send(JSON.stringify({ subscribe: [...new Set([...topics.push, ...topics.changed])] }));
      }
      if (TRANSPORT !== 'socket') pollChanges();
    },
    event(name, json) {
      window.dispatchEvent(new CustomEvent(name, { detail: JSON.parse(json) }));
    },
    redirect: (href) => location.assign(href),
    navigate: (href) => navigate(new URL(href, location.href).href, true),
    failed,
    /**
     * For your own scripts: `Unscripted.dispatch('saved', {id: 3})` reaches the components that
     * listen with `#[on("saved")]`. It isn't fired back on `window`, so a page can forward its
     * own events (`addEventListener('x', (e) => Unscripted.dispatch('x', e.detail))`) safely.
     */
    dispatch: (name, payload = null) => tell({ kind: 'event', name, payload, from: 'page' }),
    dispatchTo: (to, name, payload = null) => tell({ kind: 'event', to, name, payload, from: 'page' }),
  };
})();
