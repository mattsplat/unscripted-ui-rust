// unscripted-ui: the page's side of components that run in the browser as WebAssembly.
//
// The components' .wasm (started by @mtjncn/runtime) holds their state, runs their actions and
// renders their templates. This file does what touches the page, which the runtime makes slow
// or can't do at all (it can't construct a WebSocket):
//
// - reads `u-*` attributes and tells the wasm what happened: `{"kind": "call" | "set" | "event"}`;
// - morphs in what it renders, and keeps `u-model` inputs in step with its state;
// - owns the page's two-way socket to the server: `#[server]` calls go on it (or as a `POST`
//   when it's down), the server's pushes come in on it, and it reconnects by itself.
//
// The wasm calls `Unscripted.boot`, `.render`, `.busy`, `.call`, `.subscribe` and `.event`.
(() => {
  'use strict';

  const SOCKET = '/unscripted/socket';
  const CALL = '/unscripted/call';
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
  const tell = (message) => (wasm ? wasm(JSON.stringify(message)) : early.push(message));

  const rootOf = (el) => el.closest('[u-component]');
  const idOf = (root) => root.getAttribute('u-id');
  /** The root's own elements: not ones inside a component it holds. */
  const own = (root) => [root, ...root.querySelectorAll('*')].filter((el) => rootOf(el) === root);
  const attributes = (el, name) =>
    [...el.attributes].filter((a) => a.name === name || a.name.startsWith(`${name}.`))
      .map((a) => ({ name: a.name, value: a.value, modifiers: a.name.split('.').slice(1) }));

  let nextId = 1;
  /** Gives each component on the page an id, and lists the ones not yet given to the wasm. */
  function roots(within = document) {
    const found = [];
    for (const root of within.querySelectorAll('[u-component]:not([u-id])')) {
      root.setAttribute('u-id', `u${nextId++}`);
      let data = null;
      try {
        data = JSON.parse(root.getAttribute('u-data') || 'null');
      } catch {}
      found.push({ id: idOf(root), component: root.getAttribute('u-component'), data });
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
    tell({ kind: 'call', root: idOf(root), method, args });
  }

  // ---- u-model --------------------------------------------------------------------------------

  const modelAttr = (el) => attributes(el, 'u-model')[0] ?? null;

  /** `u-model` sets the field as you type (`.lazy` or `.blur`: when the field is left). */
  function model(event, type, root) {
    const el = event.target;
    const bound = modelAttr(el);
    if (!bound) return;
    const { value: path, modifiers } = bound;
    const toggles = el.type === 'checkbox' || el.type === 'radio' || el.tagName === 'SELECT';
    const lazy = modifiers.includes('lazy') || modifiers.includes('blur');
    if (type === 'input' && (toggles || lazy)) return;
    if (type === 'change' && !toggles && !lazy) return;
    root.unscriptedSets = (root.unscriptedSets ?? 0) + 1;
    tell({ kind: 'set', root: idOf(root), path, value: read(el, root, path, modifiers) });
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
  const state = (root) => states.get(root) ?? {};
  const get = (object, path) => path.split('.').reduce((v, key) => (v == null ? v : v[key]), object);

  /**
   * Puts the state in the root's `u-model` inputs. The focused one too, unless what's been typed
   * in it hasn't all reached the state yet (`caughtUp`), as when an action is still running.
   */
  function syncModels(root, caughtUp) {
    const values = state(root);
    for (const el of root.querySelectorAll('input, textarea, select')) {
      const bound = modelAttr(el);
      if (!bound || rootOf(el) !== root || (el === document.activeElement && !caughtUp)) continue;
      const value = get(values, bound.value);
      if (el.type === 'checkbox') el.checked = Array.isArray(value) ? value.map(String).includes(el.value) : !!value;
      else if (el.type === 'radio') el.checked = String(value) === el.value;
      else if (el.tagName === 'SELECT' && el.multiple) {
        for (const option of el.options) option.selected = (value ?? []).map(String).includes(option.value);
      } else if (el.value !== String(value ?? '')) el.value = value ?? '';
    }
  }

  // ---- What the wasm calls ------------------------------------------------------------------

  function byId(id) {
    return document.querySelector(`[u-id="${CSS.escape(id)}"]`);
  }

  /** Morphs in a component the wasm rendered, then starts what's new in it. */
  function render(id, html, json, sets) {
    const root = byId(id);
    if (!root) return;
    const template = document.createElement('template');
    template.innerHTML = html.trim();
    morph(root, template.content.firstElementChild);
    try {
      states.set(root, JSON.parse(json));
    } catch {}
    syncModels(root, sets >= (root.unscriptedSets ?? 0));
    wire(root);
    poll(root);
    init(root);
  }

  /** Shows `u-loading` elements while their action runs (`.delay`: only after 200 ms). */
  function busy(id, method, on) {
    const root = byId(id);
    if (!root) return;
    for (const el of own(root)) {
      const attr = attributes(el, 'u-loading')[0];
      if (!attr) continue;
      const target = attr.value;
      const active = on && (!target || target.split(',').some((t) => t.trim() === method));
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
  const KEEP = new Set(['u-loading-active', 'u-busy', 'u-data', 'u-id']);

  /** Makes `from` look like `to`, keeping the elements that are still there. */
  function morph(from, to) {
    if (from.nodeType !== to.nodeType || from.nodeName !== to.nodeName) {
      from.replaceWith(to);
      return;
    }
    if (from.nodeType !== Node.ELEMENT_NODE) {
      if (from.nodeValue !== to.nodeValue) from.nodeValue = to.nodeValue;
      return;
    }
    if (from.hasAttribute('u-ignore')) return;
    // A component inside this one renders itself: leave it.
    if (from !== to && from.hasAttribute('u-id') && to.getAttribute('u-component') && !to.hasAttribute('u-id')) return;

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
    node.nodeType === Node.ELEMENT_NODE && !node.hasAttribute('u-leaving') ? node.getAttribute('u-key') ?? (node.id || null) : null;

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

  // ---- The socket ------------------------------------------------------------------------------

  let socket = null;
  let delay = 250;
  let topics = [];
  /** Calls sent on the socket and not yet answered: failed if it drops. */
  const waiting = new Map();

  function connect() {
    const url = new URL(SOCKET, location.href);
    url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
    socket = new WebSocket(url);
    socket.onopen = () => {
      delay = 250;
      socket.send(JSON.stringify({ subscribe: topics }));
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

  let isOnline = null;
  /** Tells the components (`#[on("online")]`, `#[on("offline")]`) and the page (`u-offline`). */
  function online(state) {
    document.documentElement.toggleAttribute('u-is-offline', !state);
    if (state === isOnline) return;
    const first = isOnline === null;
    isOnline = state;
    if (!first || !state) tell({ kind: state ? 'online' : 'offline' });
  }

  /** Sends a `#[server]` call: on the socket, or as a `POST` while it's down. */
  async function serverCall(json) {
    const message = JSON.parse(json);
    if (socket?.readyState === WebSocket.OPEN) {
      waiting.set(message.id, true);
      socket.send(json);
      return;
    }
    try {
      const response = await fetch(CALL, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest', ...csrf() },
        body: JSON.stringify({ update: json }),
      });
      if (!response.ok) {
        const text = await response.text();
        tell({ kind: 'reply', id: message.id, err: { status: response.status, message: text.slice(0, 500) } });
        return;
      }
      tell({ kind: 'reply', ...(await response.json()) });
    } catch {
      tell({ kind: 'reply', id: message.id, err: { status: 0, message: 'the server can\'t be reached' } });
    }
  }

  function csrf() {
    const meta = document.querySelector('meta[name="csrf-token"]');
    if (meta) return { 'X-CSRF-TOKEN': meta.content };
    const cookie = document.cookie.split('; ').find((c) => c.startsWith('XSRF-TOKEN='));
    return cookie ? { 'X-XSRF-TOKEN': decodeURIComponent(cookie.slice(11)) } : {};
  }

  window.addEventListener('offline', () => online(false));
  window.addEventListener('online', () => socket?.readyState === WebSocket.OPEN && online(true));

  // ---- The API --------------------------------------------------------------------------------

  window.Unscripted = {
    /** The wasm starts: it gets the page's components, and what happened meanwhile. */
    boot(handler) {
      wasm = handler;
      setTimeout(() => early.splice(0).forEach((message) => wasm(JSON.stringify(message))));
      if (!socket) connect();
      return JSON.stringify(roots());
    },
    render,
    busy,
    call: serverCall,
    subscribe(json) {
      topics = JSON.parse(json);
      if (socket?.readyState === WebSocket.OPEN) socket.send(JSON.stringify({ subscribe: topics }));
    },
    event(name, json) {
      window.dispatchEvent(new CustomEvent(name, { detail: JSON.parse(json) }));
    },
    /** For your own scripts: `Unscripted.dispatch('saved', {id: 3})`. */
    dispatch: (name, payload = null) => tell({ kind: 'event', name, payload }),
    dispatchTo: (to, name, payload = null) => tell({ kind: 'event', to, name, payload }),
  };
})();
