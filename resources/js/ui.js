// unscripted-ui: the browser side of server-rendered components for Laravel for Rust.
//
// A component's root element carries `u-snapshot` (its state, encrypted by the server) and
// `u-data` (the same state, readable, for u-model inputs). Events send the snapshot, the
// u-model changes and the actions to call to /unscripted/update, and the element the server
// renders back is morphed into the page.
//
// - `u-listen`, which the server writes from a component's `#[on(...)]` actions, lists the
//   events it handles: ones components dispatch, and broadcasts, which it subscribes to through
//   the page's `window.Echo`.
// - A component can hold others. When the parent renders again, a child it already has comes back
//   as a placeholder (`u-placeholder`, with the child's `u-id`), and the page keeps the child as
//   it is. A placeholder with `u-props` carries new `#[reactive]` props for the child.
// - `u-lazy` is a component that loads once its placeholder is on screen.
// - `u-navigate` links swap the page's body without a full load, keeping `u-persist` elements.
(() => {
  'use strict';

  const UPDATE = '/unscripted/update';
  const MOUNT = '/unscripted/mount';
  const UPLOAD = '/unscripted/upload';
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
    '[u-loading\\.remove][u-loading-active],[u-loading\\.remove\\.delay][u-loading-active]',
    '[u-dirty]:not([u-dirty-active])',
    'html:not([u-is-offline]) [u-offline]',
  ].map((selector) => `${selector}{display:none!important}`).join('') +
    '[u-transition]{transition:opacity .15s ease}' +
    '[u-transition].u-enter-from,[u-transition].u-leave-to{opacity:0}';
  document.head.append(style);

  /** Per root: what's waiting to be sent, and whether a request is out. */
  const states = new WeakMap();
  function state(root) {
    let s = states.get(root);
    if (!s) {
      s = { updates: {}, calls: [], props: null, forms: [], busy: false, uploads: 0, leaving: false, typed: new Set(), timer: null };
      states.set(root, s);
    }
    return s;
  }

  const rootOf = (el) => el.closest('[u-snapshot]');
  /** The root and the components inside it. */
  const componentsIn = (root) => [root, ...root.querySelectorAll('[u-snapshot]')];
  /** The root's own elements: not ones inside a child component. */
  const own = (root) => [root, ...root.querySelectorAll('*')].filter((el) => rootOf(el) === root);
  const attributes = (el, name) =>
    [...el.attributes].filter((a) => a.name === name || a.name.startsWith(`${name}.`))
      .map((a) => ({ name: a.name, value: a.value, modifiers: a.name.split('.').slice(1) }));

  // ---- Events ---------------------------------------------------------------------------------

  for (const type of EVENTS) {
    document.addEventListener(type, (event) => {
      if (type === 'click') outside(event);
      const root = event.target instanceof Element ? rootOf(event.target) : null;
      if (!root) return;
      if (type === 'input' || type === 'change') model(event, type);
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
    const form = event.type === 'submit' ? event.target.closest('form') : null;
    call(root, attr.value, form);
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
   * that strings may be in single quotes and object keys may be bare, as in `{id: 3}`, which is
   * handier inside a double-quoted attribute.
   */
  function parse(expression) {
    const match = expression.trim().match(/^([\w$.]+)\s*(?:\((.*)\))?$/s);
    if (!match) throw new Error(`[unscripted] can't read the action "${expression}"`);
    const args = match[2]?.trim();
    if (!args) return { method: match[1], args: [] };
    try {
      return { method: match[1], args: JSON.parse(`[${args}]`) };
    } catch {
      // Set the strings aside, so what's inside them isn't touched; quote bare keys; put them back.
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

  function call(root, expression, form = null) {
    const { method, args } = parse(expression);
    // These stay in the browser, or go to another component.
    if (method === '$dispatch') return deliver({ name: args[0], payload: args[1] ?? null });
    if (method === '$dispatchTo') return deliver({ to: args[0], name: args[1], payload: args[2] ?? null });
    if (method.startsWith('$parent.')) {
      const parent = root.parentElement && rootOf(root.parentElement);
      if (!parent) return console.error(`[unscripted] ${expression}: this component has no parent`);
      return call(parent, `${method.slice(8)}(${JSON.stringify(args).slice(1, -1)})`, form);
    }
    const s = state(root);
    if (method === '$set') {
      s.updates[args[0]] = args[1];
    } else {
      s.calls.push({ method, args });
    }
    if (form && !s.forms.includes(form)) s.forms.push(form);
    send(root);
  }

  // ---- u-model --------------------------------------------------------------------------------

  const modelAttr = (el) => attributes(el, 'u-model')[0] ?? null;

  function model(event, type) {
    const el = event.target;
    const bound = modelAttr(el);
    if (!bound) return;
    const { value: path, modifiers } = bound;
    const root = rootOf(el);
    const s = state(root);
    if (el.type === 'file') {
      if (type === 'change') upload(el, root, path, modifiers);
      return;
    }
    const toggles = el.type === 'checkbox' || el.type === 'radio' || el.tagName === 'SELECT';

    if (type === 'input' || (type === 'change' && toggles)) {
      s.updates[path] = read(el, root, path, modifiers);
      if (s.busy) s.typed.add(path);
      dirty(root);
      if (modifiers.includes('live')) {
        clearTimeout(s.timer);
        s.timer = setTimeout(() => send(root), toggles ? 0 : debounce(modifiers));
      }
    }
    if (type === 'change' && modifiers.includes('blur')) send(root);
  }

  function debounce(modifiers) {
    const i = modifiers.indexOf('debounce');
    return i >= 0 ? parseInt(modifiers[i + 1], 10) || 250 : 250;
  }

  function read(el, root, path, modifiers) {
    if (el.type === 'checkbox') {
      const current = get(data(root), path);
      if (Array.isArray(current)) {
        const list = (state(root).updates[path] ?? current).filter((v) => String(v) !== el.value);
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

  const data = (root) => JSON.parse(root.getAttribute('u-data') || '{}');
  const get = (object, path) => path.split('.').reduce((v, key) => (v == null ? v : v[key]), object);

  /** Puts the component's state in its u-model inputs, except ones typed in while it rendered. */
  function syncModels(root, skip = new Set()) {
    const values = data(root);
    for (const el of root.querySelectorAll('input, textarea, select')) {
      const bound = modelAttr(el);
      if (!bound || rootOf(el) !== root || skip.has(bound.value) || el.type === 'file') continue;
      const value = get(values, bound.value);
      if (el.type === 'checkbox') el.checked = Array.isArray(value) ? value.map(String).includes(el.value) : !!value;
      else if (el.type === 'radio') el.checked = String(value) === el.value;
      else if (el.tagName === 'SELECT' && el.multiple) {
        for (const option of el.options) option.selected = (value ?? []).map(String).includes(option.value);
      } else if (el.value !== String(value ?? '')) el.value = value ?? '';
    }
  }

  /** Shows `u-dirty` elements while u-model changes wait to be sent (`u-dirty="field"` for one). */
  function dirty(root) {
    const s = state(root);
    const values = data(root);
    const changed = Object.keys(s.updates).filter((path) => JSON.stringify(s.updates[path]) !== JSON.stringify(get(values, path)));
    for (const el of own(root)) {
      if (!el.hasAttribute('u-dirty')) continue;
      const target = el.getAttribute('u-dirty');
      el.toggleAttribute('u-dirty-active', target ? changed.includes(target) : changed.length > 0);
    }
  }

  // ---- Uploads --------------------------------------------------------------------------------

  /** Uploads a file input's files as soon as they're chosen; the field gets their tokens. */
  async function upload(el, root, path, modifiers) {
    const s = state(root);
    s.uploads++;
    loading(root, [path], true);
    const body = new FormData();
    for (const file of el.files) body.append('files[]', file);
    try {
      const response = await fetch(UPLOAD, { method: 'POST', headers: headers({ Accept: 'application/json' }), body });
      if (!response.ok) throw Object.assign(new Error(`${response.status}`), { response });
      const { tokens } = await response.json();
      s.updates[path] = el.multiple ? tokens : tokens[0] ?? null;
    } catch (error) {
      await fail(root, error);
    } finally {
      s.uploads--;
      loading(root, [path], false);
    }
    if (modifiers.includes('live') || s.calls.length) send(root);
  }

  // ---- Requests -------------------------------------------------------------------------------

  function headers(extra = {}) {
    const socket = window.Echo?.socketId?.();
    return { 'X-Requested-With': 'XMLHttpRequest', ...(socket ? { 'X-Socket-ID': socket } : {}), ...csrf(), ...extra };
  }

  function csrf() {
    const meta = document.querySelector('meta[name="csrf-token"]');
    if (meta) return { 'X-CSRF-TOKEN': meta.content };
    const cookie = document.cookie.split('; ').find((c) => c.startsWith('XSRF-TOKEN='));
    return cookie ? { 'X-XSRF-TOKEN': decodeURIComponent(cookie.slice(11)) } : {};
  }

  /** Posts to one of the routes: the body is one JSON-encoded string, which the server's input middleware leaves alone. */
  const post = (url, body) =>
    fetch(url, {
      method: 'POST',
      headers: headers({ 'Content-Type': 'application/json', Accept: 'application/json' }),
      body: JSON.stringify({ update: JSON.stringify(body) }),
    });

  async function send(root) {
    const s = state(root);
    // What's queued goes when this request, or the upload it waits for, is done.
    if (s.busy || s.uploads || s.leaving) return;
    if (s.calls.length === 0 && Object.keys(s.updates).length === 0 && !s.props) return;

    const calls = s.calls.splice(0);
    const forms = s.forms.splice(0);
    const updates = s.updates;
    const props = s.props;
    s.updates = {};
    s.props = null;
    s.busy = true;
    s.typed.clear();
    const names = calls.map((c) => c.method);
    loading(root, names, true);
    const unlock = lock(forms);

    try {
      const response = await post(UPDATE, { snapshot: root.getAttribute('u-snapshot'), updates, calls, ...(props ? { props } : {}) });
      if (!response.ok) throw Object.assign(new Error(`${response.status}`), { response });
      const reply = (response.headers.get('content-type') ?? '').includes('ndjson')
        ? await streamed(root, response)
        : await response.json();
      if (reply.error) throw Object.assign(new Error(reply.error.message), { status: reply.error.status });
      if (reply.redirect) {
        s.leaving = true;
        location.assign(reply.redirect);
        return;
      }
      replace(root, reply.html, s);
      (reply.dispatches ?? []).forEach(deliver);
    } catch (error) {
      await fail(root, error);
    } finally {
      s.busy = false;
      unlock();
      loading(root, names, false);
      dirty(root);
    }
    send(root);
  }

  /** Reads a `#[stream]` action's answer: lines of streamed text, then the rendered component. */
  async function streamed(root, response) {
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    let last = {};
    for (;;) {
      const { done, value } = await reader.read();
      buffer += decoder.decode(value ?? new Uint8Array(), { stream: !done });
      const lines = buffer.split('\n');
      buffer = lines.pop();
      for (const line of lines.filter(Boolean)) {
        const message = JSON.parse(line);
        if (message.stream) {
          const { to, content, replace } = message.stream;
          for (const el of own(root).filter((el) => el.getAttribute('u-stream') === to)) {
            el.textContent = replace ? content : el.textContent + content;
          }
        } else {
          last = message;
        }
      }
      if (done) return last;
    }
  }

  /** Disables a submitted form's buttons and makes its fields read-only until the request is back. */
  function lock(forms) {
    const saved = [];
    for (const form of forms) {
      for (const el of form.elements) {
        saved.push([el, el.disabled, el.readOnly]);
        if (el.tagName === 'BUTTON' || el.type === 'submit') el.disabled = true;
        else if ('readOnly' in el) el.readOnly = true;
      }
    }
    return () => saved.forEach(([el, disabled, readOnly]) => Object.assign(el, { disabled, readOnly }));
  }

  function replace(root, html, s) {
    const template = document.createElement('template');
    template.innerHTML = html.trim();
    morph(root, template.content.firstElementChild);
    syncModels(root, s.typed);
    started.add(root);
    begin(root);
  }

  /** Roots whose u-model inputs have been filled from their state already. */
  const started = new WeakSet();

  /** Starts the root and any components in it: models, polls, listeners, `u-init` and lazy children. */
  function begin(root) {
    for (const component of componentsIn(root)) {
      if (!started.has(component)) {
        started.add(component);
        syncModels(component);
      }
      poll(component);
      subscribe(component);
      wire(component);
      init(component);
      url(component);
    }
    root.querySelectorAll('[u-lazy]').forEach((el) => lazy.observe(el));
    if (root.hasAttribute('u-lazy')) lazy.observe(root);
  }

  async function fail(root, error) {
    const status = error.response?.status ?? error.status;
    const type = error.response?.headers.get('content-type') ?? '';
    const body = error.response ? await error.response.text() : error.message;
    root.dispatchEvent(new CustomEvent('unscripted:error', { bubbles: true, detail: { status, body } }));
    if (status === 419) {
      if (window.confirm('This page has expired. Reload it?')) location.reload();
      return;
    }
    console.error(`[unscripted] ${root.getAttribute('u-component') ?? ''}: ${status ?? ''}`, body);
    modal(status, body, type);
  }

  /** Shows a failed request's answer over the page, as Livewire does. Click or Escape closes it. */
  function modal(status, body, type) {
    document.getElementById('unscripted-error')?.remove();
    const overlay = document.createElement('div');
    overlay.id = 'unscripted-error';
    overlay.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:rgba(0,0,0,.6);padding:4vh 4vw;box-sizing:border-box';
    const frame = document.createElement('iframe');
    frame.style.cssText = 'width:100%;height:100%;border:0;border-radius:8px;background:#fff';
    let content = body;
    if (!type.includes('html')) {
      try {
        content = JSON.stringify(JSON.parse(body), null, 2);
      } catch {}
      content = `<pre style="white-space:pre-wrap;font:14px/1.5 ui-monospace,monospace;padding:16px">${status ?? 'Error'}\n\n${content
        .replace(/&/g, '&amp;').replace(/</g, '&lt;')}</pre>`;
    }
    frame.srcdoc = content;
    overlay.append(frame);
    const close = () => {
      overlay.remove();
      document.removeEventListener('keydown', escape);
    };
    const escape = (event) => event.key === 'Escape' && close();
    overlay.addEventListener('click', close);
    document.addEventListener('keydown', escape);
    document.body.append(overlay);
  }

  /** Shows `u-loading` elements while their action, or upload, waits (`.delay`: only after 200 ms). */
  function loading(root, names, on) {
    for (const el of own(root)) {
      const attr = attributes(el, 'u-loading')[0];
      if (!attr) continue;
      const target = attr.value;
      const active = on && (!target || target.split(',').some((t) => names.includes(t.trim())));
      clearTimeout(el.unscriptedDelay);
      if (active && attr.modifiers.includes('delay')) {
        el.unscriptedDelay = setTimeout(() => el.toggleAttribute('u-loading-active', true), LOADING_DELAY);
      } else {
        el.toggleAttribute('u-loading-active', active);
      }
    }
    root.toggleAttribute('u-busy', on);
  }

  // ---- Morph ----------------------------------------------------------------------------------

  /** Attributes the page sets itself, which a render mustn't take away. */
  const KEEP = new Set(['u-loading-active', 'u-busy', 'u-props-hash', 'u-dirty-active']);

  /** Makes `from` look like `to`, keeping the elements that are still there. */
  function morph(from, to) {
    if (from.nodeType === Node.ELEMENT_NODE && to.nodeType === Node.ELEMENT_NODE && to.hasAttribute('u-placeholder')) {
      if (from.getAttribute('u-id') === to.getAttribute('u-id')) {
        // A child the parent already had: keep it, state and all, and pass it new reactive props.
        const hash = to.getAttribute('u-props-hash');
        if (to.hasAttribute('u-props') && hash !== from.getAttribute('u-props-hash')) {
          from.setAttribute('u-props-hash', hash);
          state(from).props = to.getAttribute('u-props');
          send(from);
        }
        return;
      }
    }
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

    // Keyed children the new render doesn't have go where they are, so one fading out with
    // `u-transition` keeps its place while the others settle around it.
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

  /** Removes a node the new render doesn't have, fading it out first if it has `u-transition`. */
  function discard(node) {
    if (node.nodeType === Node.ELEMENT_NODE && node.hasAttribute('u-transition')) leave(node);
    else node.remove();
  }

  /** `u-transition`: an element starts with `u-enter-from`, and ends with `u-leave-to`, for CSS to animate. */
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

  // ---- u-init, u-poll, #[url] -----------------------------------------------------------------

  /** Elements whose `u-init` has run. */
  const inited = new WeakSet();

  /** Calls each `u-init` once, when its element first appears. */
  function init(root) {
    for (const el of own(root)) {
      if (!el.hasAttribute('u-init') || inited.has(el)) continue;
      inited.add(el);
      call(root, el.getAttribute('u-init').trim() || '$refresh');
    }
  }

  /** Each polling element's timer, and the attribute it was started for. */
  const polls = new Map();

  /** Starts a timer for each `u-poll` in the root, and stops ones whose attribute changed. */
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

      const expression = attr.value.trim() || '$refresh';
      const timer = setInterval(() => {
        if (!el.isConnected) {
          clearInterval(timer);
          polls.delete(el);
          return;
        }
        const s = state(root);
        // Skip a tick in a hidden tab, or while the component is still busy with the last one.
        if (document.hidden || s.busy || s.calls.length) return;
        call(root, expression);
      }, interval(attr.modifiers));
      polls.set(el, { spec, timer });
    }
  }

  /** `u-poll.5s` or `u-poll.500ms`; 2 seconds by default. */
  function interval(modifiers) {
    for (const m of modifiers) {
      const match = m.match(/^(\d+)(ms|s)$/);
      if (match) return Number(match[1]) * (match[2] === 's' ? 1000 : 1);
    }
    return 2000;
  }

  /** Puts the component's `#[url]` fields in the address bar. Empty values are left out. */
  function url(root) {
    const fields = JSON.parse(root.getAttribute('u-url') || '[]');
    if (!fields.length) return;
    const values = data(root);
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

  // ---- Lazy components ------------------------------------------------------------------------

  /** Loads a `u-lazy` placeholder's component once it's on screen. */
  const lazy = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      lazy.unobserve(entry.target);
      load(entry.target);
    }
  });

  async function load(el) {
    try {
      const response = await post(MOUNT, { token: el.getAttribute('u-lazy') });
      if (!response.ok) throw Object.assign(new Error(`${response.status}`), { response });
      const { html } = await response.json();
      const template = document.createElement('template');
      template.innerHTML = html.trim();
      const root = template.content.firstElementChild;
      if (el.hasAttribute('u-props-hash')) root.setAttribute('u-props-hash', el.getAttribute('u-props-hash'));
      el.replaceWith(root);
      begin(root);
    } catch (error) {
      await fail(el, error);
    }
  }

  // ---- Broadcasts -----------------------------------------------------------------------------

  /** Per root: its Echo subscriptions, by listener; and every subscription, to drop old pages' ones. */
  const subscriptions = new WeakMap();
  const everySubscription = new Set();
  let warned = false;

  /** Subscribes without letting a broken Echo setup fail the update that just rendered. */
  function subscribe(root) {
    try {
      listen(root);
    } catch (error) {
      console.error('[unscripted] subscribing to broadcasts failed', error);
    }
  }

  /** Subscribes to the root's `u-listen` broadcasts, and drops ones it no longer lists. */
  function listen(root) {
    // Component events need no subscription: `deliver` finds their listeners.
    const wanted = JSON.parse(root.getAttribute('u-listen') || '[]').filter((l) => l.kind !== 'event');
    const current = subscriptions.get(root) ?? new Map();
    subscriptions.set(root, current);
    if (wanted.length && !window.Echo) {
      if (!warned) console.warn('[unscripted] a component listens for broadcasts, but the page has no window.Echo');
      warned = true;
      return;
    }

    const keys = new Set();
    for (const { kind, channel, event, method } of wanted) {
      const key = `${kind}:${channel}:${event}:${method}`;
      keys.add(key);
      if (current.has(key)) continue;
      const echo = kind === 'private' ? Echo.private(channel) : kind === 'presence' ? Echo.join(channel) : Echo.channel(channel);
      // A leading dot: Echo uses the event's name as written, with no namespace.
      const name = `.${event}`;
      const callback = (payload) => {
        if (!root.isConnected) return;
        state(root).calls.push({ method, args: [payload] });
        send(root);
      };
      echo.listen(name, callback);
      const subscription = { root, echo, name, callback };
      current.set(key, subscription);
      everySubscription.add(subscription);
    }
    for (const [key, subscription] of current) {
      if (keys.has(key)) continue;
      stopListening(subscription);
      current.delete(key);
    }
  }

  function stopListening(subscription) {
    subscription.echo.stopListening(subscription.name, subscription.callback);
    everySubscription.delete(subscription);
  }

  // ---- Events between components ------------------------------------------------------------

  /**
   * Delivers a dispatched event: to `window` as a CustomEvent, and to each component listening
   * for it with `#[on("name")]` (only components named `to`, if it's set).
   */
  function deliver({ name, payload = null, to }) {
    window.dispatchEvent(new CustomEvent(name, { detail: payload }));
    for (const root of document.querySelectorAll('[u-listen]')) {
      if (to && root.getAttribute('u-component') !== to) continue;
      for (const l of JSON.parse(root.getAttribute('u-listen'))) {
        if (l.kind !== 'event' || l.event !== name) continue;
        state(root).calls.push({ method: l.method, args: [payload] });
        send(root);
      }
    }
  }

  // ---- u-navigate -----------------------------------------------------------------------------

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

  /** Swaps in the next page's body, keeping `u-persist` elements, and its new head tags. */
  async function navigate(href, push) {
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

    for (const el of document.querySelectorAll('[u-persist]')) {
      const twin = next.querySelector(`[u-persist="${CSS.escape(el.getAttribute('u-persist'))}"]`);
      if (twin) twin.replaceWith(el);
    }

    const present = new Set([...document.head.children].map(identity));
    for (const el of next.head.children) {
      if (el.tagName === 'TITLE' || present.has(identity(el))) continue;
      document.head.append(el.tagName === 'SCRIPT' ? revive(el) : el.cloneNode(true));
    }
    document.title = next.title;

    const loaded = new Set([...document.scripts].map((s) => s.src).filter(Boolean));
    const body = document.adoptNode(next.body);
    for (const script of body.querySelectorAll('script')) {
      if (script.src && loaded.has(script.src)) continue;
      script.replaceWith(revive(script));
    }
    document.body.replaceWith(body);

    for (const subscription of [...everySubscription]) {
      if (!subscription.root.isConnected) stopListening(subscription);
    }
    if (push) history.pushState({ unscripted: true }, '', href);
    const hash = new URL(href).hash;
    if (hash && document.querySelector(hash)) document.querySelector(hash).scrollIntoView();
    else if (push) window.scrollTo(0, 0);
    start();
  }

  const identity = (el) => `${el.tagName}|${el.getAttribute('src') ?? el.getAttribute('href') ?? el.outerHTML}`;

  /** A copy of a script that runs when it's added, as a parsed one wouldn't. */
  function revive(script) {
    const copy = document.createElement('script');
    for (const attr of script.attributes) copy.setAttribute(attr.name, attr.value);
    copy.textContent = script.textContent;
    return copy;
  }

  // ---- Start ----------------------------------------------------------------------------------

  /** For your own scripts: `Unscripted.dispatch('saved', {id: 3})`, `Unscripted.navigate('/todos')`. */
  window.Unscripted = {
    dispatch: (name, payload) => deliver({ name, payload }),
    dispatchTo: (to, name, payload) => deliver({ to, name, payload }),
    navigate: (href) => navigate(new URL(href, location.href).href, true),
  };

  const offline = () => document.documentElement.toggleAttribute('u-is-offline', !navigator.onLine);
  window.addEventListener('online', offline);
  window.addEventListener('offline', offline);

  function start() {
    offline();
    if (!history.state?.unscripted) history.replaceState({ ...history.state, unscripted: true }, '');
    for (const root of document.querySelectorAll('[u-snapshot]')) {
      if (!root.parentElement?.closest('[u-snapshot]')) begin(root);
    }
    document.querySelectorAll('[u-lazy]').forEach((el) => lazy.observe(el));
    // Echo is often set up by a module script, which can run after this one: subscribe again
    // once the page has loaded. Subscribing twice does nothing.
    if (!window.Echo && document.readyState !== 'complete') {
      window.addEventListener('load', () => document.querySelectorAll('[u-snapshot]').forEach(subscribe), { once: true });
    }
  }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
})();
