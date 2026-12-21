import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';
import xterm from '../app/src/androidMain/assets/terminal/xterm.js';

const terminalSource = readFileSync(new URL('../app/src/androidMain/assets/terminal/terminal.js', import.meta.url), 'utf8');

// One small DOM model for every harness: selector lookup, deep cloning,
// capture-ordered listeners and pointer capture. Layout comes from plain fields.
function createDom() {
  const animations = [];
  class Element {
    children = []; classes = new Set(); listeners = {}; textContent = '';
    style = { setProperty(name, value) { this[name] = value; } };
    clientWidth = 0; clientHeight = 0; width = 100; height = 100; left = 0; top = 0;
    classList = {
      add: value => this.classes.add(value), remove: value => this.classes.delete(value),
      toggle: (value, force = !this.classes.has(value)) => force ? this.classes.add(value) : this.classes.delete(value),
    };
    addEventListener(name, callback, options) {
      (this.listeners[name] ||= []).push({ callback, capture: options === true || options?.capture === true });
    }
    dispatchEvent(event) {
      event.preventDefault ||= () => { event.defaultPrevented = true; };
      event.stopImmediatePropagation ||= () => { event.stopped = true; };
      for (const { callback } of [...this.listeners[event.type] || []].sort((a, b) => b.capture - a.capture)) {
        callback(event); if (event.stopped) break;
      }
      return !event.defaultPrevented;
    }
    setAttribute(name, value) { this[name] = value; }
    removeAttribute(name) { delete this[name]; }
    appendChild(child) { this.children.push(child); child.parent = this; }
    remove() { if (this.parent) this.parent.children = this.parent.children.filter(child => child !== this); }
    cloneNode(deep) {
      const copy = new Element(); copy.textContent = this.textContent; copy.width = this.width; copy.height = this.height;
      copy.id = this.id; copy.tagName = this.tagName;
      copy.className = this.className;
      if (deep) this.children.forEach(child => copy.appendChild(child.cloneNode(true)));
      return copy;
    }
    querySelectorAll(selector) {
      return this.children.flatMap(child => [
        ...((selector === '[id]' ? !!child.id : selector === 'canvas' ? child.tagName === 'CANVAS'
          : selector.split(', ').some(part => part === 'textarea' ? child.tagName === 'TEXTAREA' : child.className === part.slice(1))) ? [child] : []),
        ...child.querySelectorAll(selector),
      ]);
    }
    querySelector(selector) { return this.querySelectorAll(selector)[0]; }
    getContext() { return { drawImage: original => { this.pixels = original.pixels; } }; }
    get firstElementChild() { return this.children[0]; }
    getBoundingClientRect() { return { width: this.width, height: this.height, left: this.left, top: this.top }; }
    animate(keyframes, options) {
      const animation = { keyframes, options, cancelled: false, cancel() { this.cancelled = true; } };
      animations.push(animation); return animation;
    }
    setPointerCapture(id) { this.captured = id; }
    hasPointerCapture(id) { return this.captured === id; }
    releasePointerCapture() { this.captured = null; }
  }
  return { Element, animations };
}

// Animation frames run in batches, so a frame queued by a callback waits for the
// next batch. Timers run only when a test expires their delay or flushes them.
function createScheduler() {
  const frames = new Map(), timers = new Map();
  let now = 0, nextId = 0;
  return {
    requestAnimationFrame: callback => { frames.set(++nextId, callback); return nextId; },
    cancelAnimationFrame: id => frames.delete(id),
    setTimeout: (callback, delay) => { timers.set(++nextId, { callback, delay }); return nextId; },
    clearTimeout: id => timers.delete(id),
    get now() { return now; },
    advance(ms) { now += ms; },
    frame(ms = 16) {
      now += ms;
      const pending = [...frames.values()]; frames.clear();
      pending.forEach(callback => callback(now));
    },
    pendingFrame() { return [...frames.values()].at(-1); },
    expire(delay) { for (const [id, timer] of [...timers]) if (timer.delay === delay) { timers.delete(id); timer.callback(); } },
    flushTimers() { const pending = [...timers.values()]; timers.clear(); pending.forEach(timer => timer.callback()); },
  };
}

// A ResizeObserver that reports synchronously on observe and can be re-fired.
function resizeObserver() {
  const observed = new Set();
  let report;
  return { observed, fire: () => report(),
    ResizeObserver: class {
      constructor(callback) { report = callback; }
      observe(element) { observed.add(element); report(); }
      unobserve(element) { observed.delete(element); }
    } };
}

// The xterm surface terminal.js uses. Registered callbacks land on the instance
// so tests can drive them; subclasses add only the state their tests inspect.
class FakeTerminal {
  parser = { registerOscHandler() {}, registerCsiHandler() {} };
  renders = new Set(); focuses = 0;
  open(host) { this.host = host; }
  dispose() {} refresh() {}
  focus() { this.focuses++; }
  onData(callback) { this.data = callback; }
  onBinary(callback) { this.binary = callback; }
  onKey(callback) { this.key = callback; }
  onScroll(callback) { this.scroll = callback; }
  attachCustomKeyEventHandler(callback) { this.customKey = callback; }
  attachCustomWheelEventHandler(callback) { this.customWheel = callback; }
  onRender(callback) { this.renders.add(callback); return { dispose: () => this.renders.delete(callback) }; }
  render() { for (const callback of [...this.renders]) callback(); }
  resize(columns, rows) { this.cols = columns; this.rows = rows; }
  paste(text) { this.data(text); }
}

// A terminal whose rendered screen measures 10x20 CSS px per cell.
class GridTerminal extends FakeTerminal {
  cols = 80; rows = 24; options = {};
  screen = { getBoundingClientRect: () => {
    const width = this.measure(this.cols * 10), height = this.measure(this.rows * 20);
    return { left: 0, top: 0, right: width, bottom: height, width, height };
  } };
  element = { querySelector: selector => selector === '.xterm-screen' ? this.screen : null };
  measure(pixels) { return pixels; }
}

// Runs terminal.js against a recording native bridge. `elements` maps ids to
// elements or to fields for a new one; browser globals a harness omits stay undefined.
function loadTerminal({ Terminal = FakeTerminal, dom = createDom(), elements = {}, body = {}, document = {}, window = {}, ...globals } = {}) {
  const messages = [], terminals = [];
  const node = value => value instanceof dom.Element ? value : Object.assign(new dom.Element(), value);
  const nodes = Object.fromEntries(Object.entries(elements).map(([id, value]) => [id, node(value)]));
  const page = { body: node(body), hasFocus: () => false, createElement: () => new dom.Element(),
    getElementById: id => nodes[id] ||= new dom.Element(), ...document };
  window.dgl = { postMessage: value => messages.push(JSON.parse(value)) };
  vm.runInNewContext(terminalSource, {
    window, document: page, TextEncoder, ResizeObserver: class { observe() {} unobserve() {} }, ...globals,
    Terminal: class extends Terminal { constructor(...args) { super(...args); terminals.push(this); } },
  });
  return { window, messages, terminals, terminal: terminals[0], body: page.body, element: id => page.getElementById(id) };
}

test('editor focus changes notify native keyboard ownership even while remote input is blocked', () => {
  const r = loadTerminal(), host = r.element('shell');
  r.messages.length = 0;
  r.window.setInputEnabled(false);
  host.dispatchEvent({ type: 'focusin' }); host.dispatchEvent({ type: 'focusout' });
  assert.deepEqual(r.messages.map(({ type, focused }) => ({ type, focused })), [
    { type: 'editor-focus', focused: true }, { type: 'editor-focus', focused: false },
  ]);
});

test('client viewport uses container pixels and ignores zero layouts and pane grid changes', () => {
  const observer = resizeObserver();
  const { window, messages, terminal, element } = loadTerminal({ Terminal: GridTerminal,
    elements: { terminal: { clientWidth: 1000, clientHeight: 600 } }, ResizeObserver: observer.ResizeObserver });
  const root = element('terminal'), observe = observer.fire, render = () => terminal.render();
  assert.deepEqual(messages.splice(0), [{ type: 'resize', columns: 100, rows: 30 }, { type: 'ready' }]);
  const canvas = element('window'), shown = { ...canvas.style };
  root.clientHeight = 0; observe();
  assert.deepEqual(messages, [], 'hidden/recreated WebViews must not shrink tmux to two rows');
  window.setLayout({ window: null, columns: 100, rows: 30, active: 'shell', inputTarget: null, panes: [] });
  assert.deepEqual({ ...canvas.style }, shown, 'a zero layout must not resize the canvas');
  messages.length = 0;
  root.clientHeight = 600;
  window.resizePane(40, 12); render();
  assert.equal(terminal.rows, 12);
  assert.deepEqual(messages, [], 'server grid changes cannot request a client resize');
  root.clientHeight = 240; observe();
  assert.deepEqual(messages, [{ type: 'resize', columns: 100, rows: 12 }]);
  messages.length = 0;
  root.clientWidth = 807; window.resizePane(80, 12); render(); render();
  assert.equal(terminal.cols, 80, 'a render must not subtract the hidden 14px scrollbar and shrink 80 columns to 79');
  assert.deepEqual(messages, [{ type: 'resize', columns: 80, rows: 12 }]);
});

test('terminal bridge forwards text and raw mouse input through distinct channels', () => {
  const { messages, terminal } = loadTerminal();
  assert.deepEqual(messages.splice(0), [{ type: 'ready' }]);
  for (const data of ['한글😀', '\x1b[1;6D', '\x1b[<35;1;1M', '\x1b[<64;1;1M']) {
    terminal.data(data);
    assert.deepEqual(messages.splice(0), [{ type: 'input', data, ...(/^\x1b\[</.test(data) ? { pointer: true, user: true } : {}), pane: 'shell', target: null }]);
  }
  const data = '\x1b[M \x85\xff';
  terminal.binary(data);
  assert.deepEqual(messages.splice(0), [{ type: 'input-binary', data, pointer: true, user: true, pane: 'shell', target: null }]);
  terminal.binary('a'.repeat(65537));
  terminal.data('한'.repeat(21846));
  assert.deepEqual(messages, []);
});

test('only the plain SSH shell answers device attributes and standard status queries', async () => {
  // Use the shipped parser without opening a browser viewport.
  class ParserTerminal extends xterm.Terminal { open() {} }
  const r = loadTerminal({ Terminal: ParserTerminal });
  r.window.outputPane('%0');
  const [shell, pane] = r.terminals;
  const write = (term, data) => new Promise(done => term.write(data, done));
  r.messages.length = 0;
  for (const term of [shell, pane]) {
    await write(term, '\x1b[?1049h\x1b[');
    await write(term, 'c\x1b[>0');
    await write(term, 'c\x1b[?1049l\x1b[5n\x1b[6n\x1b[?6n');
  }
  assert.deepEqual(r.messages.map(m => [m.pane, m.data]), [
    ['shell', '\x1b[?1;2c'], ['shell', '\x1b[>0;276;0c'], ['shell', '\x1b[0n'],
    ['shell', '\x1b[1;1R'], ['shell', '\x1b[?1;1R'], ['%0', '\x1b[?1;1R'],
  ]);
  pane.input('\x1b[?6c');
  assert.equal(r.messages.at(-1).data, '\x1b[?6c');
  shell.dispose(); pane.dispose();
});

test('composer captures the renderer paste once, blocks background input and enforces encoded size', () => {
  let bracketed = false;
  class PasteTerminal extends FakeTerminal {
    paste(text) {
      // xterm's current paste mode, independently changed between requests.
      const normalized = text.replace(/\r?\n/g, '\r');
      this.data(bracketed ? '\x1b[200~' + normalized + '\x1b[201~' : normalized);
    }
  }
  const { window, messages, terminal } = loadTerminal({ Terminal: PasteTerminal });
  messages.length = 0;
  window.setInputEnabled(false);
  terminal.data('background'); terminal.binary('\x1b[M');
  assert.equal(window.preparePaste('한글😀\n둘'), '한글😀\r둘');
  bracketed = true;
  assert.equal(window.preparePaste('한글😀\n둘'), '\x1b[200~한글😀\r둘\x1b[201~');
  assert.deepEqual(messages.splice(0), [{ type: 'blocked-input' }]);
  assert.throws(() => window.preparePaste(''));
  assert.throws(() => window.preparePaste('한'.repeat(21846)));
  assert.equal(window.preparePaste('a'.repeat(65524)).length, 65536);
  assert.throws(() => window.preparePaste('a'.repeat(65525)));
  bracketed = false;
  assert.equal(window.preparePaste('a'.repeat(65536)).length, 65536);
  assert.throws(() => window.preparePaste('a'.repeat(65537)));
  assert.equal(window.preparePaste('line\n'), 'line\r');
  window.setInputEnabled(true); terminal.data('after');
  assert.deepEqual(messages, [{ type: 'input', data: 'after', pane: 'shell', target: null }]);
  window.focusTerminal(); window.focusTerminal();
  assert.equal(terminal.focuses, 2);
});

function cachedRenderer() {
  const dom = createDom(), clock = createScheduler(), { Element } = dom;
  const root = new Element(), screen = new Element(), canvas = new Element();
  const helpers = new Element(), textarea = new Element(), composition = new Element();
  helpers.className = 'xterm-helpers'; textarea.tagName = 'TEXTAREA'; composition.className = 'composition-view';
  helpers.appendChild(textarea); helpers.appendChild(composition); screen.appendChild(helpers);
  canvas.id = 'window'; canvas.appendChild(screen);
  // The scrolled outer viewport also hosts the shell pane and receives its input events.
  const viewport = Object.assign(new Element(), { scrollLeft: 13, scrollTop: 29 });
  screen.textContent = 'previous screen';
  root.querySelector = selector => selector === '.xterm-screen' ? screen : selector === '.xterm-helpers' ? helpers : null;
  class CachedTerminal extends FakeTerminal {
    element = root; cols = 10; rows = 5;
    buffer = { active: { cursorX: 3, cursorY: 2, baseY: 10, viewportY: 10 } };
  }
  // No cancelAnimationFrame: superseded paint callbacks still run and must be ignored.
  const r = loadTerminal({ Terminal: CachedTerminal, dom, elements: { terminal: viewport, shell: viewport, window: canvas },
    window: { matchMedia: () => ({ matches: false }) },
    requestAnimationFrame: clock.requestAnimationFrame, setTimeout: clock.setTimeout, clearTimeout: clock.clearTimeout });
  r.messages.length = 0;
  return { ...r, root, screen, canvas, Element, animations: dom.animations, helpers, textarea, composition, viewport,
    event: (type, init) => viewport.dispatchEvent({ type, ...init }),
    frame: () => clock.frame(),
    render: () => r.terminals.forEach(terminal => terminal.render()),
    expire: delay => clock.expire(delay),
  };
}

test('reconnecting viewport stays opaque until a rendered replacement, then fades out', () => {
  const r = cachedRenderer();
  r.window.setConnectionRecovery(true);
  r.window.beginSnapshot(); r.frame();
  const cache = r.root.children[0];
  assert.equal(cache['aria-hidden'], 'true');
  assert.equal(cache.children[0].textContent, 'previous screen');
  assert.ok(cache.classes.has('is-updating'));
  r.screen.textContent = 'replacement';
  r.window.endSnapshot(7);
  assert.deepEqual(r.messages, []);
  assert.ok(!cache.classes.has('is-releasing'));
  r.render(); r.frame();
  assert.deepEqual(r.messages, []);
  r.frame();
  assert.deepEqual(r.messages, [{ type: 'ack', id: 7 }]);
  assert.ok(cache.classes.has('is-releasing'));
  assert.equal(r.root.children.length, 1);
  r.expire(90);
  assert.equal(r.root.children.length, 0);
  assert.equal(r.animations.length, 0, 'advanced motion is opt-in');
});

test('ordinary resize snapshots swap after rendering without dim or motion regardless of the setting', () => {
  for (const smooth of [false, true]) {
    const r = cachedRenderer();
    r.window.setSmoothTransitions(smooth);
    r.window.beginSnapshot(); r.frame();
    const cache = r.root.children[0];
    assert.equal(cache.children[0].textContent, 'previous screen');
    assert.ok(!cache.classes.has('is-recovering'));
    assert.ok(!cache.classes.has('is-updating'));
    r.window.resizePane(160, 12);
    r.screen.textContent = 'resized screen';
    r.screen.width = 200; r.screen.height = 50;
    r.window.endSnapshot(8);
    assert.deepEqual(r.messages, []);
    r.render(); r.frame();
    assert.equal(r.root.children.length, 1, 'hold the previous viewport until a paint opportunity');
    assert.deepEqual(r.messages, []);
    r.frame();
    assert.equal(r.root.children.length, 0, 'no fade timer delays an ordinary resize');
    assert.deepEqual(r.messages, [{ type: 'ack', id: 8 }]);
    assert.ok(!cache.classes.has('is-releasing'));
    assert.equal(r.animations.length, 0);
  }
});

test('first snapshot without a cache still acknowledges only after render and paint', () => {
  const r = cachedRenderer();
  r.window.endSnapshot(71);
  assert.deepEqual(r.messages, [], 'parsing alone must not uncover a switching window');
  r.frame(); r.frame();
  assert.deepEqual(r.messages, [], 'paint callbacks cannot replace a render event');
  r.render(); r.frame();
  assert.deepEqual(r.messages, []);
  r.frame();
  assert.deepEqual(r.messages, [{ type: 'ack', id: 71 }]);
  assert.equal(r.root.children.length, 0);
});

test('cancelled first-render callbacks cannot complete a newer snapshot', () => {
  const r = cachedRenderer();
  r.window.endSnapshot(72); r.render();
  r.window.cancelSnapshot();
  assert.deepEqual(r.messages.splice(0), [{ type: 'ack', id: 72 }]);
  r.window.endSnapshot(73);
  r.frame(); r.frame();
  assert.deepEqual(r.messages, [], 'old paint frames cannot release the successor');
  r.render(); r.frame(); r.frame();
  assert.deepEqual(r.messages, [{ type: 'ack', id: 73 }]);
});

test('a resize superseding a reconnect fade removes recovery motion and keeps its render acknowledgement', () => {
  const r = cachedRenderer();
  r.window.setConnectionRecovery(true);
  r.window.setSmoothTransitions(true);
  r.window.beginSnapshot(); r.frame();
  r.window.endSnapshot(1); r.render(); r.frame(); r.frame();
  const cache = r.root.children[0];
  assert.ok(cache.classes.has('is-releasing'));
  r.window.setConnectionRecovery(false);
  r.window.beginSnapshot(); r.window.resizePane(160, 12); r.frame();
  assert.deepEqual(r.root.children, [cache]);
  assert.ok(!cache.classes.has('is-recovering'));
  assert.ok(!cache.classes.has('is-updating'));
  assert.ok(!cache.classes.has('is-releasing'));
  assert.equal(cache.style.transitionDuration, '0ms');
  assert.ok(r.animations.every(animation => animation.cancelled));
  r.animations.length = 0;
  r.expire(120);
  assert.deepEqual(r.root.children, [cache]);
  r.window.endSnapshot(2); r.render(); r.frame(); r.frame();
  assert.equal(r.root.children.length, 0);
  assert.equal(r.animations.length, 0);
  assert.deepEqual(r.messages, [{ type: 'ack', id: 1 }, { type: 'ack', id: 2 }]);
});

test('connection recovery keeps the previous rendered window through layout replacement and failed snapshots', () => {
  const r = cachedRenderer();
  const bitmap = new r.Element(); bitmap.tagName = 'CANVAS'; bitmap.pixels = 'rendered pixels';
  r.canvas.appendChild(bitmap);
  r.window.setConnectionRecovery(true);
  const cache = r.body.children[0], previous = cache.firstElementChild;
  assert.equal(cache.className, 'connection-cache');
  assert.equal(cache['aria-hidden'], 'true');
  assert.equal(cache.inert, true);
  assert.equal(previous.id, undefined, 'frozen markup must not replace live element identities');
  assert.equal(previous.style.left, '-13px'); assert.equal(previous.style.top, '-29px');
  assert.equal(previous.children[0].textContent, 'previous screen');
  assert.equal(previous.children[1].pixels, 'rendered pixels', 'canvas pixels need an explicit copy');
  r.screen.textContent = 'partial replacement';
  r.canvas.children = [];
  r.window.beginSnapshot(); r.window.cancelSnapshot(); r.expire(15000);
  r.window.setConnectionRecovery(true);
  assert.equal(r.body.children.length, 1, 'retries reuse one frozen viewport');
  assert.equal(r.body.children[0], cache);
  assert.equal(previous.children[0].textContent, 'previous screen');
  r.window.setConnectionRecovery(false);
  assert.equal(r.body.children.length, 0, 'only recovery completion releases the frozen window');
  r.window.setConnectionRecovery(false);
});

test('tab reattachment keeps the last presented window frozen until native releases it', () => {
  const r = cachedRenderer();
  r.window.setPresentationCache(true);
  const cache = r.body.children[0], previous = cache.firstElementChild;
  assert.equal(cache.className, 'connection-cache presentation-cache');
  assert.equal(cache['aria-hidden'], 'true');
  assert.equal(cache.inert, true);
  assert.equal(previous.id, undefined);
  assert.equal(previous.children[0].textContent, 'previous screen');
  r.screen.textContent = 'partial replacement';
  r.window.setPresentationCache(true);
  assert.equal(r.body.children.length, 1, 'repeated freezes keep the first copy');
  assert.equal(previous.children[0].textContent, 'previous screen');
  // The output loop toggles connection recovery independently of the reattachment freeze.
  r.window.setConnectionRecovery(false);
  assert.equal(r.body.children[0], cache);
  // Pane snapshots beneath swap atomically: no reconnect fade or dim on the pane cache.
  r.window.beginSnapshot(); r.frame();
  const paneCache = r.root.children[0];
  assert.ok(!paneCache.classes.has('is-recovering'));
  r.window.endSnapshot(3); r.render(); r.frame(); r.frame();
  assert.deepEqual(r.messages, [{ type: 'ack', id: 3 }]);
  assert.equal(r.root.children.length, 0);
  assert.equal(r.body.children[0], cache, 'only native presentation releases the frozen window');
  r.window.setPresentationCache(false);
  assert.equal(r.body.children.length, 0);
  r.window.setPresentationCache(false);
  r.window.setPresentationCache(true);
  r.expire(15000);
  assert.equal(r.body.children.length, 0, 'a missing release never leaves a stale window forever');
});

test('opt-in reconnect transition morphs differing sizes with crossfade and blur', () => {
  const r = cachedRenderer();
  r.window.setConnectionRecovery(true);
  r.window.setSmoothTransitions(true);
  r.window.beginSnapshot(); r.frame();
  r.screen.width = 200; r.screen.height = 50;
  r.window.endSnapshot(10); r.render(); r.frame(); r.frame();
  assert.equal(r.animations.length, 2);
  assert.equal(r.animations[0].keyframes[1].transform, 'scale(2,0.5)');
  assert.equal(r.animations[1].keyframes[0].transform, 'scale(0.5,2)');
  assert.equal(r.animations[1].keyframes[0].opacity, 0);
  assert.equal(r.animations[1].keyframes[0].filter, 'blur(2px)');
  assert.equal(r.animations[1].keyframes[1].filter, 'blur(0px)');
  assert.equal(r.animations[0].options.duration, 120);
  r.expire(120);
  assert.equal(r.root.children.length, 0);
  assert.ok(r.animations.every(animation => animation.cancelled));
});

test('reduced motion and disabling the setting cancel enhanced motion', () => {
  const r = cachedRenderer();
  r.window.setConnectionRecovery(true);
  r.window.setSmoothTransitions(true);
  r.window.beginSnapshot(); r.frame();
  r.window.endSnapshot(1); r.render(); r.frame(); r.frame();
  r.window.setSmoothTransitions(false);
  assert.ok(r.animations.every(animation => animation.cancelled));
  r.window.cancelSnapshot();
  r.animations.length = 0;
  r.window.matchMedia = () => ({ matches: true });
  r.window.setSmoothTransitions(true);
  r.window.beginSnapshot(); r.frame();
  r.window.endSnapshot(2); r.render(); r.frame(); r.frame();
  assert.equal(r.animations.length, 0);
  assert.equal(r.root.children.length, 0);
});

test('consecutive snapshots reuse one cache and stale fade callbacks cannot remove it', () => {
  const r = cachedRenderer();
  r.window.setConnectionRecovery(true);
  r.window.beginSnapshot();
  const cache = r.root.children[0];
  r.window.endSnapshot(1); r.render(); r.frame(); r.frame();
  r.window.beginSnapshot(); r.frame();
  r.expire(90);
  assert.deepEqual(r.root.children, [cache]);
  assert.ok(!cache.classes.has('is-releasing'));
  r.window.cancelSnapshot(); r.frame();
  assert.equal(r.root.children.length, 0);
});

test('cancellation, timeout and replacement acknowledge an interrupted snapshot exactly once', () => {
  for (const action of ['cancel', 'timeout', 'replace']) {
    const r = cachedRenderer();
    r.window.beginSnapshot(); r.frame();
    r.window.endSnapshot(9);
    if (action === 'replace') r.window.beginSnapshot();
    else if (action === 'timeout') r.expire(15000);
    else r.window.cancelSnapshot();
    r.frame();
    assert.deepEqual(r.messages.splice(0), [{ type: 'ack', id: 9 }], action);
    assert.equal(r.root.children.length, action === 'replace' ? 1 : 0, action);
    if (action === 'replace') r.window.cancelSnapshot();
    r.render(); r.frame(); r.frame();
    assert.equal(r.root.children.length, 0, action);
    assert.deepEqual(r.messages, [], 'a late render cannot send another acknowledgement');
  }
});

function imeRenderer({ delayedFont = false, nativeViewport = false, keyboardMode = 'pan' } = {}) {
  const clock = createScheduler(), observer = resizeObserver();
  class ImeTerminal extends GridTerminal {
    cols = 100; rows = 30; measuredFont = 14;
    buffer = { active: { viewportY: 10, baseY: 10 } };
    measure(pixels) { return pixels * (delayedFont ? this.measuredFont : this.options.fontSize || 14) / 14; }
  }
  const r = loadTerminal({ Terminal: ImeTerminal, elements: { terminal: { clientWidth: 1000, clientHeight: 600 } },
    body: { dataset: { nativeViewport: String(nativeViewport) } }, ResizeObserver: observer.ResizeObserver,
    requestAnimationFrame: clock.requestAnimationFrame, clearTimeout: clock.clearTimeout });
  r.window.configure(14, 5000, keyboardMode);
  r.messages.length = 0;
  return { ...r, root: r.element('terminal'), canvas: r.element('window'), observed: observer.observed, observe: observer.fire,
    render: (t = r.terminals.at(-1)) => t.render(), frame: () => clock.frame() };
}

function normalBuffer(lines = [], cursorY = Math.max(0, lines.length - 1)) {
  return { type: 'normal', viewportY: 10, baseY: 10, cursorY, cursorX: 0,
    getLine(y) { return { translateToString: () => lines[y - 10] || '' }; } };
}

test('pan uses the last content or cursor row and ignores only trailing empty rows', () => {
  for (const [lines, cursor, offset] of [
    [['한글😀', '', 'prompt', '   ', ''], 2, 0],
    [Array(15).fill('wrapped output'), 14, 0],
    [Array(16).fill('wrapped output'), 15, 20],
    [['first', ...Array(14).fill(''), 'last'], 1, 20],
    [['prompt'], 15, 20],
  ]) {
    const r = imeRenderer();
    r.terminal.buffer.active = normalBuffer(lines, cursor); r.render();
    r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
    assert.equal(r.canvas.style.transform, offset ? `translateY(-${offset}px)` : '');
    assert.deepEqual(r.messages, [], 'pan never changes remote rows');
  }
});

test('pan follows new output only when already at the content bottom and leaves history untouched', () => {
  const r = imeRenderer();
  r.terminal.buffer.active = normalBuffer(['prompt']); r.render();
  r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
  r.terminal.buffer.active = normalBuffer(Array(20).fill('line')); r.render();
  assert.equal(r.canvas.style.transform, 'translateY(-100px)');
  r.terminal.buffer.active.viewportY = 3; r.terminal.scroll();
  assert.equal(r.terminal.buffer.active.viewportY, 3);
  assert.deepEqual(r.messages, []);
});

test('auto chooses resize once after IME animation and restores the full grid on close', () => {
  const r = imeRenderer({ keyboardMode: 'auto' });
  r.terminal.buffer.active = normalBuffer(['short', '', 'prompt']); r.render();
  const geometry = (version, visibleHeight, imeVisible = true) => r.window.setViewport({ version, width: 1000, logicalHeight: 600, visibleHeight, imeVisible });
  geometry(1, 600, false);
  r.window.setImeAnimation(true, 1);
  for (const [i, height] of [540, 420, 300].entries()) geometry(i + 2, height);
  assert.deepEqual(r.messages, [], 'animation frames must not resize the remote');
  r.window.setImeAnimation(false, 1); r.frame();
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 100, rows: 15 }]);
  assert.equal(r.canvas.style.transform, '');
  r.window.resizePane(100, 15);
  r.terminal.buffer.active = normalBuffer(Array(15).fill('new output')); r.render();
  assert.deepEqual(r.messages, [], 'output growth cannot change the selected strategy');
  r.window.setImeAnimation(true, 2); geometry(5, 600, false);
  assert.deepEqual(r.messages, []);
  r.window.setImeAnimation(false, 2); r.frame();
  assert.deepEqual(r.messages, [{ type: 'resize', columns: 100, rows: 30 }]);
});

test('auto preserves long output alternate screens history and unknown content', () => {
  for (const buffer of [normalBuffer(Array(16).fill('line')), { ...normalBuffer(['prompt']), type: 'alternate' },
    { ...normalBuffer(['prompt']), viewportY: 9 }, { type: 'normal', baseY: 0, viewportY: 0 }]) {
    const r = imeRenderer({ keyboardMode: 'auto' });
    r.terminal.buffer.active = buffer; r.render();
    r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
    assert.deepEqual(r.messages, []);
    assert.equal(r.terminal.rows, 30);
    if (buffer.type === 'alternate') assert.equal(r.canvas.style.transform, 'translateY(-300px)');
  }
});

test('auto uses complete visible rows at the fit boundary', () => {
  for (const [rows, expected] of [[15, [{ type: 'resize', columns: 100, rows: 15 }]], [16, []]]) {
    const r = imeRenderer({ keyboardMode: 'auto' });
    r.terminal.buffer.active = normalBuffer(Array(rows).fill('line')); r.render();
    r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 319, imeVisible: true });
    assert.deepEqual(r.messages, expected);
  }
});

test('auto restores the full grid for a newly entered TUI and keeps pan until IME closes', () => {
  const r = imeRenderer({ keyboardMode: 'auto' });
  r.terminal.buffer.active = normalBuffer(['prompt']); r.render();
  r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
  r.messages.length = 0; r.window.resizePane(100, 15);
  r.terminal.buffer.active.type = 'alternate'; r.render();
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 100, rows: 30 }]);
  r.window.resizePane(100, 30); r.render();
  assert.equal(r.canvas.style.transform, 'translateY(-300px)');
  r.terminal.buffer.active = normalBuffer(['prompt']); r.render();
  r.window.setViewport({ version: 2, width: 1000, logicalHeight: 600, visibleHeight: 320, imeVisible: true });
  assert.deepEqual(r.messages, [], 'leaving the TUI must not oscillate back to resize');
});

test('explicit resize includes TUI and changes only the final height after rapid IME reversal', () => {
  const r = imeRenderer({ keyboardMode: 'resize' });
  r.terminal.buffer.active = { ...normalBuffer(), type: 'alternate' }; r.render();
  const geometry = (version, visibleHeight) => r.window.setViewport({ version, width: 1000, logicalHeight: 600, visibleHeight, imeVisible: visibleHeight < 600 });
  geometry(1, 600); r.window.setImeAnimation(true, 1); geometry(2, 300);
  r.window.setImeAnimation(true, 2); geometry(3, 600);
  r.window.setImeAnimation(false, 1); r.frame();
  assert.deepEqual(r.messages, []);
  r.window.setImeAnimation(false, 2); r.frame();
  assert.deepEqual(r.messages, []);
  geometry(4, 300);
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 100, rows: 15 }]);
  assert.equal(r.canvas.style.transform, '');
  r.window.setImeAnimation(true, 3); geometry(5, 400);
  r.window.setImeAnimation(false, 3); r.frame();
  assert.deepEqual(r.messages, [{ type: 'resize', columns: 100, rows: 20 }]);
});

test('mode changes apply while IME is open and unknown settings fall back to auto', () => {
  const r = imeRenderer();
  r.terminal.buffer.active = normalBuffer(['prompt']); r.render();
  r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
  r.window.configure(14, 5000, 'resize');
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 100, rows: 15 }]);
  r.window.configure(14, 5000, 'pan');
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 100, rows: 30 }]);
  r.window.setInputEnabled(false); // The settings dialog owns the input gate.
  r.window.configure(14, 5000, 'future-setting');
  assert.deepEqual(r.messages, [{ type: 'resize', columns: 100, rows: 15 }]);
});

test('auto measures all visible tmux panes with their vertical positions and ignores hidden panes', () => {
  const r = imeRenderer({ keyboardMode: 'auto' });
  const layout = { window: '@1', columns: 100, rows: 30, active: '%1', panes: [
    { id: '%1', visible: true, left: 0, top: 0, width: 49, height: 30 },
    { id: '%2', visible: true, left: 50, top: 0, width: 50, height: 30 },
    { id: '%3', visible: false, left: 0, top: 0, width: 100, height: 30 },
  ] };
  r.window.setLayout(layout);
  for (const t of r.terminals.slice(1)) { t.buffer.active = normalBuffer(['prompt']); r.render(t); }
  r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 100, rows: 15 }]);
  r.window.setLayout({ ...layout, window: '@2', panes: layout.panes.map(p => p.id === '%2' ? { ...p, top: 20 } : p) });
  assert.deepEqual(r.messages, [{ type: 'resize', columns: 100, rows: 30 }]);
  assert.equal(r.canvas.style.transform, 'translateY(-120px)');
});

test('auto excludes size generations from target changes and reselects for a new destination', () => {
  const r = imeRenderer({ keyboardMode: 'auto' });
  const layout = { window: null, active: 'shell', panes: [], inputTarget: 'size-1', inputIdentity: 'destination-1' };
  r.window.setLayout(layout);
  r.terminal.buffer.active = normalBuffer(Array(20).fill('line')); r.render();
  r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
  r.terminal.buffer.active = normalBuffer(['short now']); r.render();
  r.window.setLayout({ ...layout, inputTarget: 'size-2' });
  assert.deepEqual(r.messages, [], 'output and size-only updates cannot restart auto selection');
  r.window.setLayout({ ...layout, inputTarget: 'new', inputIdentity: 'destination-2' });
  assert.deepEqual(r.messages, [{ type: 'resize', columns: 100, rows: 15 }]);
});

test('auto cannot resize from snapshot intermediates or recovery caches', () => {
  for (const block of [r => r.window.beginSnapshot(), r => r.window.setConnectionRecovery(true)]) {
    const r = cachedRenderer();
    r.viewport.clientWidth = 800; r.viewport.clientHeight = 600;
    r.screen.width = 800; r.screen.height = 600; r.terminal.cols = 80; r.terminal.rows = 30;
    r.terminal.buffer.active = normalBuffer(['prompt']); r.render();
    r.window.setViewport({ version: 1, width: 800, logicalHeight: 600, visibleHeight: 600, imeVisible: false });
    r.messages.length = 0;
    block(r);
    r.window.setViewport({ version: 2, width: 800, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
    assert.deepEqual(r.messages, []);
  }
});

test('queued resize animation endings cannot escape a detached or superseded surface', () => {
  const r = imeRenderer({ keyboardMode: 'resize' });
  r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 600, imeVisible: false });
  r.window.setImeAnimation(true, 1);
  r.window.setViewport({ version: 2, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
  r.window.setImeAnimation(false, 1);
  r.window.detachViewport(3); r.frame();
  assert.deepEqual(r.messages, []);
  r.window.setViewport({ version: 4, width: 800, logicalHeight: 400, visibleHeight: 200, imeVisible: true });
  assert.deepEqual(r.messages, [{ type: 'resize', columns: 80, rows: 10 }]);
  r.window.setViewport({ version: 2, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
  r.frame();
  assert.equal(r.messages.length, 1);
});

test('outer scrolling follows the remote window, not the hidden measurement shell', () => {
  const r = imeRenderer();
  const layout = (columns, rows = 24) => ({ window: '@1', columns, rows, panes: [], active: null });
  r.root.scrollLeft = 1500; r.root.scrollTop = 700;
  r.window.setLayout(layout(40));
  assert.equal(r.canvas.style.width, '1000px'); assert.equal(r.root.scrollLeft, 0);
  assert.equal(r.canvas.style.height, '600px'); assert.equal(r.root.scrollTop, 0);
  r.window.resizePane(500, 200);
  assert.equal(r.canvas.style.width, '1000px', 'a hidden shell with 500 columns must not create blank outer scrolling');
  assert.equal(r.canvas.style.height, '600px');
  assert.deepEqual(r.messages, [], 'server geometry must not feed back into the client resize');
  r.window.setLayout(layout(200, 60));
  assert.equal(r.canvas.style.width, '2000px'); assert.equal(r.canvas.style.height, '1200px');
  r.root.scrollLeft = 1000; r.root.scrollTop = 600;
  r.root.clientWidth = 1600; r.root.clientHeight = 1000; r.observe();
  assert.equal(r.root.scrollLeft, 400); assert.equal(r.root.scrollTop, 200);
  r.window.setLayout(layout(20));
  assert.equal(r.root.scrollLeft, 0); assert.equal(r.root.scrollTop, 0);
  r.window.setLayout({ window: null, panes: [] });
  r.window.resizePane(200, 60);
  assert.equal(r.canvas.style.width, '2000px', 'ordinary SSH keeps access to its real wider grid');
  r.window.resizePane(40, 12);
  assert.equal(r.canvas.style.width, '1600px'); assert.equal(r.canvas.style.height, '1000px');
});

test('pinch updates every pane locally, suppresses input and submits only the final viewport', () => {
  const r = imeRenderer();
  r.window.setLayout({ window: '@1', columns: 100, rows: 30, active: '%1', inputTarget: 'current',
    panes: [{ id: '%1', visible: true, left: 0, top: 0, width: 100, height: 30 }] });
  r.window.setFontGesture(true);
  r.window.configure(16, 2000); r.render();
  r.window.configure(18, 3000); r.render();
  assert.deepEqual(r.terminals.map(t => t.options.fontSize), [18, 18]);
  assert.equal(r.canvas.style.width, `${100 * 10 * 18 / 14}px`);
  r.terminals[1].data('accidental input'); r.terminals[1].binary('\x1b[M');
  assert.deepEqual(r.messages, [], 'neither remote resize nor terminal input escapes an active pinch');
  r.window.outputPane('%2', 'new');
  assert.equal(r.terminals[2].options.fontSize, 18, 'new panes inherit the session font');
  r.window.setFontGesture(false); r.render(); r.window.setFontGesture(false);
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 77, rows: 23 }]);
  r.terminals[1].data('after');
  assert.deepEqual(r.messages.splice(0), [{ type: 'input', data: 'after', pane: '%1', target: 'current' }]);
  r.window.configure(14, 3000); r.render();
  assert.deepEqual(r.messages, [{ type: 'resize', columns: 100, rows: 30 }]);
});

test('installed terminal fonts switch every pane only after loading and only for the latest request', async () => {
  const faces = [], added = [];
  class FontFace {
    constructor(family, source) {
      Object.assign(this, { family, source });
      this.loaded = new Promise((resolve, reject) => { this.resolve = () => resolve(this); this.reject = reject; });
      faces.push(this);
    }
    load() { return this.loaded; }
  }
  const r = loadTerminal({ Terminal: GridTerminal, FontFace, document: { fonts: { add: face => added.push(face.family) } },
    requestAnimationFrame: () => 0 });
  const families = () => r.terminals.map(t => t.options.fontFamily);
  const settle = () => new Promise(resolve => setImmediate(resolve));
  r.window.outputPane('%1', 'one');
  // The shell takes the default from its constructor options; added panes set it explicitly.
  const initial = families();
  assert.equal(initial[1], 'monospace');
  for (const token of ['../etc', 'f', 'f1?x', 7, undefined]) r.window.setTerminalFont(token);
  assert.equal(faces.length, 0, 'only native tokens become font requests');
  r.window.setTerminalFont('f1');
  assert.equal(faces[0].source, 'url("/fonts/f1")');
  await settle();
  assert.deepEqual(families(), initial, 'metrics change only after the face loads');
  faces[0].resolve(); await settle();
  assert.deepEqual(added, ['dgl-terminal-f1']);
  assert.deepEqual(families(), ['"dgl-terminal-f1", monospace', '"dgl-terminal-f1", monospace']);
  r.window.outputPane('%2', 'two');
  assert.equal(r.terminals[2].options.fontFamily, '"dgl-terminal-f1", monospace', 'new panes inherit the face');
  r.window.setTerminalFont('f2'); r.window.setTerminalFont(null);
  assert.ok(families().every(f => f === 'monospace'), 'null restores the default at once');
  faces[1].resolve(); await settle();
  assert.ok(families().every(f => f === 'monospace'), 'a superseded load is ignored');
  r.window.setTerminalFont('f3'); faces[2].reject(new Error('blocked')); await settle();
  assert.ok(families().every(f => f === 'monospace'), 'a failed load keeps the default');
});

test('screen geometry observes late font metrics without a hidden shell render and after redisplay', () => {
  const r = imeRenderer({ delayedFont: true });
  r.window.setLayout({ window: '@1', columns: 100, rows: 30, active: '%1', panes: [
    { id: '%1', visible: true, left: 0, top: 0, width: 100, height: 30 },
  ] });
  const visible = r.terminals[1];
  assert.ok(r.observed.has(r.root));
  assert.ok(r.observed.has(r.terminal.screen));
  assert.ok(r.observed.has(visible.screen));
  r.window.configure(28, 5000); r.frame();
  assert.deepEqual(r.messages, [], 'options setters may return before measurements change');
  visible.measuredFont = 28;
  r.observe();
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 50, rows: 15 }]);
  assert.equal(r.terminal.measuredFont, 14, 'the hidden measurement shell can remain stale');
  r.root.clientWidth = 0; r.root.clientHeight = 0;
  r.window.configure(14, 5000); visible.measuredFont = 14; r.observe();
  assert.deepEqual(r.messages, []);
  r.root.clientWidth = 800; r.root.clientHeight = 400; r.observe();
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 80, rows: 20 }]);
  r.window.setLayout({ window: null, active: 'shell', panes: [] });
  assert.ok(!r.observed.has(visible.screen), 'disposed panes release their observer');
});

test('detached surfaces and older geometry generations cannot resize or move the panel', () => {
  const r = imeRenderer();
  r.window.setViewport({ version: 8, width: 1000, logicalHeight: 600, visibleHeight: 400, imeVisible: true });
  assert.equal(r.canvas.style.transform, 'translateY(-200px)');
  r.window.detachViewport(9);
  r.window.setViewport({ version: 8, width: 500, logicalHeight: 400, visibleHeight: 300, imeVisible: true });
  r.root.clientHeight = 200; r.observe(); r.window.refreshViewport();
  assert.deepEqual(r.messages, []);
  r.window.setViewport({ version: 10, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
  assert.equal(r.canvas.style.transform, 'translateY(-300px)');
  assert.deepEqual(r.messages, [], 'reattachment reuses the same logical grid');
});

test('composition and textarea stay at the displayed cursor through snapshot parsing and final render', () => {
  const r = cachedRenderer();
  const position = () => [r.helpers.style['--dgl-input-left'], r.helpers.style['--dgl-input-top']];
  r.event('compositionstart');
  assert.deepEqual(position(), ['30px', '40px']);
  const cursor = new r.Element(); cursor.className = 'xterm-cursor';
  cursor.left = 64; cursor.top = 83; cursor.width = 10; cursor.height = 20;
  r.helpers.left = 4; r.helpers.top = 3;
  r.screen.appendChild(cursor);
  r.event('compositionupdate', { data: '한' });
  assert.deepEqual(position(), ['60px', '80px'], 'use the actual displayed cursor relative to the helpers');
  r.composition.textContent = '한';
  r.window.beginSnapshot();
  assert.equal(r.root.children[0].querySelectorAll('.xterm-helpers, .composition-view, textarea').length, 0);
  cursor.left = 4; cursor.top = 3;
  r.terminal.buffer.active.cursorX = 0; r.terminal.buffer.active.cursorY = 0;
  r.render(); r.event('compositionupdate', { data: '한' });
  assert.deepEqual(position(), ['60px', '80px'], 'a snapshot reset cursor must not move the live composition');
  r.window.beginSnapshot(); // a superseding snapshot keeps the same anchor
  r.window.endSnapshot(30); r.render(); r.frame();
  assert.deepEqual(position(), ['60px', '80px']);
  cursor.left = 24; cursor.top = 63;
  r.frame();
  assert.deepEqual(position(), ['20px', '60px']);
  assert.deepEqual(r.messages, [{ type: 'ack', id: 30 }]);
  assert.equal(r.composition.textContent, '한', 'positioning never edits xterm composition text');
});

test('composition fallback accounts for viewport history and connection caches contain no input helpers', () => {
  const r = cachedRenderer();
  r.terminal.buffer.active.viewportY = 9;
  r.event('compositionstart');
  assert.equal(r.helpers.style['--dgl-input-top'], '60px');
  r.window.setConnectionRecovery(true);
  assert.equal(r.body.children[0].querySelectorAll('.xterm-helpers, .composition-view, textarea').length, 0);
  r.window.beginSnapshot(); r.terminal.buffer.active.cursorX = 7;
  r.window.cancelSnapshot();
  assert.equal(r.helpers.style['--dgl-input-left'], '70px', 'cancellation releases the position freeze');
});

test('pinch and real window changes use logical geometry while IME only changes the clip', () => {
  const r = imeRenderer();
  r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 400, imeVisible: true });
  r.window.setFontGesture(true); r.window.configure(28, 5000);
  r.window.setImeAnimation(true, 1); r.root.clientHeight = 300; r.observe();
  r.window.setViewport({ version: 2, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
  assert.deepEqual(r.messages, []);
  r.window.setFontGesture(false); r.render();
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 50, rows: 15 }]);
  r.window.setImeAnimation(false, 1); r.frame();
  assert.deepEqual(r.messages, []);
  r.window.setViewport({ version: 3, width: 800, logicalHeight: 400, visibleHeight: 200, imeVisible: true });
  assert.deepEqual(r.messages, [{ type: 'resize', columns: 40, rows: 10 }]);
});

test('IME show hide height changes and rapid reversal never request a remote resize', () => {
  const r = imeRenderer();
  let version = 1;
  const geometry = (visibleHeight, imeVisible) => r.window.setViewport({ version: version++, width: 1000, logicalHeight: 600, visibleHeight, imeVisible });
  geometry(600, false);
  r.window.setImeAnimation(true, 1);
  for (const height of [540, 480, 420, 360]) { geometry(height, true); r.root.clientHeight = height; r.observe(); }
  assert.equal(r.canvas.style.transform, 'translateY(-240px)');
  assert.equal(r.canvas.style.height, '600px');
  r.window.setImeAnimation(false, 1); r.frame();
  geometry(300, true);
  assert.equal(r.canvas.style.transform, 'translateY(-300px)');
  r.window.setImeAnimation(true, 2);
  for (const height of [420, 480, 540, 600]) { geometry(height, height !== 600); r.root.clientHeight = height; r.observe(); }
  r.window.setImeAnimation(false, 1); // stale animation ending
  r.window.setImeAnimation(false, 2); r.frame();
  assert.equal(r.canvas.style.transform, '');
  geometry(360, true);
  assert.equal(r.canvas.style.transform, 'translateY(-240px)');
  assert.deepEqual(r.messages, []);
});

test('IME panel alignment preserves the independent xterm history reading position', () => {
  const r = imeRenderer();
  r.terminal.buffer.active.viewportY = 3;
  r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 300, imeVisible: true });
  assert.equal(r.canvas.style.transform, 'translateY(-300px)');
  assert.equal(r.terminal.buffer.active.viewportY, 3);
  r.window.setViewport({ version: 2, width: 1000, logicalHeight: 600, visibleHeight: 600, imeVisible: false });
  assert.equal(r.canvas.style.transform, '');
  assert.equal(r.terminal.buffer.active.viewportY, 3);
  assert.deepEqual(r.messages, []);
});

test('IME clip updates skip cell measurement while real geometry and redisplay still measure', () => {
  const r = imeRenderer({ nativeViewport: true });
  let measurements = 0;
  const original = r.terminal.screen.getBoundingClientRect;
  r.terminal.screen.getBoundingClientRect = () => { measurements++; return original(); };
  let version = 0;
  const geometry = (width, logicalHeight, visibleHeight) => r.window.setViewport({
    version: ++version, width, logicalHeight, visibleHeight, imeVisible: visibleHeight < logicalHeight,
  });
  geometry(1000, 600, 600);
  const initial = measurements;
  for (const height of [540, 480, 300, 400, 350, 500, 600]) geometry(1000, 600, height);
  assert.equal(measurements, initial, 'IME frames only update CSS translation and scrollbar');
  geometry(800, 400, 200);
  assert.ok(measurements > initial, 'rotation and window changes still measure');
  const resized = measurements;
  r.window.detachViewport(++version); geometry(800, 400, 200);
  assert.ok(measurements > resized, 'reattachment must measure unchanged logical dimensions');
});

function keyboardRenderer() {
  const clock = createScheduler();
  class KeyboardTerminal extends FakeTerminal {
    modes = { applicationCursorKeysMode: false }; options = {}; textarea = { value: '' };
  }
  const r = loadTerminal({ Terminal: KeyboardTerminal, setTimeout: clock.setTimeout, requestAnimationFrame: clock.requestAnimationFrame });
  r.messages.length = 0;
  const shell = r.element('shell');
  return { ...r,
    emit: (type, init) => shell.dispatchEvent({ type, ...init }),
    flushTimers: () => clock.flushTimers(),
    key(key, data, modifiers = {}) {
      const domEvent = { type: 'keydown', key, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...modifiers };
      r.terminal.customKey(domEvent); r.terminal.key({ domEvent }); r.terminal.data(data);
    },
  };
}

// Visible rows from buffer row `top`: strings or { text, wrapped }. Hangul and CJK
// take two cells, the second with width 0, as in xterm's buffer API.
function textBuffer(rows, columns, top) {
  const lines = rows.map(row => {
    const { text, wrapped = false } = typeof row === 'string' ? { text: row } : row;
    const cells = [];
    for (const char of text) {
      const wide = /[ᄀ-ᅟ　-鿿가-힣]/u.test(char);
      cells.push({ getChars: () => char, getWidth: () => wide ? 2 : 1 });
      if (wide) cells.push({ getChars: () => '', getWidth: () => 0 });
    }
    while (cells.length < columns) cells.push({ getChars: () => '', getWidth: () => 1 });
    return { isWrapped: wrapped, getCell: x => cells[x] };
  });
  return y => lines[y - top];
}

// Model pointer delivery and wheel mode routing; actual xterm encoding and DOM
// geometry are additionally covered by AndroidPlatformTest with the bundled JS.
function touchRenderer({ lines } = {}) {
  const dom = createDom(), clock = createScheduler(), { Element } = dom;
  class TouchTerminal extends GridTerminal {
    modes = { mouseTrackingMode: 'none' }; buffer = { active: { type: 'normal', viewportY: 50, baseY: 50 } };
    wheels = []; scrolls = []; selection = null;
    element = Object.assign(new Element(), {
      querySelector: selector => selector === '.xterm-screen' ? this.screen : null, contains: () => true,
    });
    constructor() {
      super();
      this.screen.cloneNode = () => new Element();
      this.element.addEventListener('wheel', event => {
        if (this.customWheel?.(event) === false) return;
        this.wheels.push(event);
        (this.binaryMode ? this.binary : this.data)(event.deltaY < 0 ? 'wheel-up' : 'wheel-down');
      });
      if (lines) this.buffer.active.getLine = textBuffer(lines, this.cols, 50);
    }
    scrollLines(lines) { this.scrolls.push(lines); this.buffer.active.viewportY += lines; }
    onSelectionChange(callback) { this.selectionChanged = callback; }
    select(column, row, length) { this.selection = { column, row, length }; this.selectionChanged?.(); }
    clearSelection() { this.selection = null; this.selectionChanged?.(); }
    hasSelection() { return this.selection !== null; }
    // Wrapped rows join directly; other rows end trimmed with a newline, like xterm.
    getSelection() {
      if (!this.selection) return '';
      const { column, row, length } = this.selection, start = row * this.cols + column;
      let text = '', line = '';
      for (let offset = start; offset < start + length; ++offset) {
        const y = Math.floor(offset / this.cols), x = offset % this.cols, buffer = this.buffer.active.getLine?.(y);
        if (x === 0 && offset !== start) { text += buffer?.isWrapped ? line : line.trimEnd() + '\n'; line = ''; }
        const cell = buffer?.getCell(x);
        if (cell && cell.getWidth() !== 0) line += cell.getChars() || ' ';
      }
      return text + line.trimEnd();
    }
  }
  const { window, terminals, messages, body, element } = loadTerminal({ Terminal: TouchTerminal, dom,
    elements: { terminal: { clientWidth: 807, clientHeight: 480 }, window: { width: 807, height: 480 } },
    document: { hasFocus: () => true },
    WheelEvent: class {
      static DOM_DELTA_LINE = 1;
      constructor(type, options) { this.type = type; Object.assign(this, options); }
    },
    requestAnimationFrame: clock.requestAnimationFrame, cancelAnimationFrame: clock.cancelAnimationFrame,
    setTimeout: clock.setTimeout, clearTimeout: clock.clearTimeout,
  });
  const layout = (target = 'one', active = 'shell', split = false) => window.setLayout({ window: split ? '@1' : null,
    columns: 81, rows: 24, active, inputTarget: target, panes: split ? [
      { id: '%1', visible: true, left: 0, top: 0, width: 40, height: 24 },
      { id: '%2', visible: true, left: 41, top: 0, width: 40, height: 24 },
    ] : [] });
  window.configure(12, 5000, 'pan');
  layout(); messages.length = 0;
  const pointer = (type, x, y, term = terminals[0], extra = {}) => {
    const event = { type, pointerType: 'touch', pointerId: 1, isPrimary: true, clientX: x, clientY: y, timeStamp: clock.now, ...extra };
    term.host.dispatchEvent(event); return event;
  };
  return { window, terminals, messages, layout, pointer, canvas: element('window'), root: element('terminal'), body, dom,
    advance: ms => clock.advance(ms),
    // Hold still for the long press, then the selection timer fires.
    hold: () => clock.expire(500),
    longPress(x, y, term = terminals[0]) { pointer('pointerdown', x, y, term); clock.expire(500); },
    frame: ms => clock.frame(ms),
    pendingFrame: () => clock.pendingFrame(),
    drag(from, to, term = terminals[0]) {
      pointer('pointerdown', 100, from, term); pointer('pointermove', 100, to, term); pointer('pointerup', 100, to, term);
    },
  };
}

test('touch scroll accumulates rows, reverses direction and ends without inertia or click input', () => {
  const r = touchRenderer(), t = r.terminals[0];
  r.pointer('pointerdown', 100, 100);
  assert.equal(r.pointer('pointermove', 100, 107).defaultPrevented, undefined);
  assert.equal(r.pointer('pointermove', 100, 108).defaultPrevented, true);
  assert.deepEqual(t.scrolls, []);
  r.pointer('pointermove', 100, 125); r.pointer('pointermove', 100, 141);
  r.pointer('pointermove', 100, 120);
  assert.deepEqual(t.scrolls, [-1, -1, 1]);
  r.pointer('pointerup', 100, 120); r.pointer('pointermove', 100, 180);
  for (const type of ['mousedown', 'mouseup', 'click']) assert.equal(r.pointer(type, 100, 180).stopped, true);
  assert.deepEqual(t.scrolls, [-1, -1, 1]);
  assert.equal(t.focuses, 0); assert.deepEqual(r.messages, []);
  r.pointer('pointerdown', 100, 100); r.pointer('pointerup', 100, 100); r.pointer('click', 100, 100);
  assert.equal(t.focuses, 1, 'a subsequent tap still focuses the terminal');
});

function startPanelFling() {
  const r = touchRenderer();
  r.window.setViewport({ version: 1, width: 807, logicalHeight: 480, visibleHeight: 80, imeVisible: true });
  r.messages.length = 0;
  r.pointer('pointerdown', 100, 100);
  r.advance(40); r.pointer('pointermove', 100, 140);
  r.advance(40); r.pointer('pointermove', 100, 180);
  r.pointer('pointerup', 100, 180);
  return r;
}

test('IME panel inertia follows the last 80ms with exponential decay and stops at a boundary', () => {
  const r = startPanelFling(), t = r.terminals[0];
  assert.equal(r.canvas.style.transform, 'translateY(-320px)');
  r.frame(250);
  const expected = 320 - 250 * (1 - Math.exp(-1));
  assert.equal(r.canvas.style.transform, `translateY(${-expected}px)`);
  t.data('\x1b[<64;1;1M'); t.binary('\x1b[M');
  for (const type of ['mousedown', 'mouseup', 'click', 'wheel']) assert.equal(r.pointer(type, 100, 180).stopped, true);
  r.frame(2000);
  const stopped = r.canvas.style.transform;
  assert.equal(r.pendingFrame(), undefined);
  r.frame(1000); assert.equal(r.canvas.style.transform, stopped);
  assert.deepEqual(t.scrolls, []); assert.deepEqual(t.wheels, []); assert.deepEqual(r.messages, []);

  const boundary = startPanelFling();
  boundary.pointer('pointerdown', 100, 100);
  boundary.advance(40); boundary.pointer('pointermove', 100, 300);
  boundary.pointer('pointerup', 100, 300); boundary.frame(250);
  assert.equal(boundary.canvas.style.transform, 'translateY(0px)');
  assert.equal(boundary.pendingFrame(), undefined);
});

test('IME panel inertia ignores old velocity and a stationary release', () => {
  const r = startPanelFling();
  r.pointer('pointerdown', 100, 100);
  r.advance(200); r.pointer('pointermove', 100, 200); // old fast movement falls outside the window
  r.advance(80); r.pointer('pointermove', 100, 208);
  r.pointer('pointerup', 100, 208);
  const offset = 320 - 108;
  r.frame(250);
  assert.equal(r.canvas.style.transform, `translateY(${-(offset - .1 * 250 * (1 - Math.exp(-1)))}px)`);
  r.pointer('pointerdown', 100, 100);
  r.advance(40); r.pointer('pointermove', 100, 120);
  r.advance(100); r.pointer('pointerup', 100, 120);
  assert.equal(r.pendingFrame(), undefined, 'holding still before release produces no fling');
});

test('IME panel inertia revokes queued frames on every input and destination cancellation', () => {
  const cancellations = [
    r => r.pointer('pointerdown', 100, 180),
    r => r.pointer('pointerdown', 100, 180, r.terminals[0], { pointerType: 'mouse' }),
    r => r.pointer('pointerdown', 100, 180, r.terminals[0], { isPrimary: false }),
    r => r.window.setImeAnimation(true, 1),
    r => r.window.setViewport({ version: 2, width: 807, logicalHeight: 480, visibleHeight: 120, imeVisible: true }),
    r => r.window.setViewport({ version: 2, width: 807, logicalHeight: 480, visibleHeight: 480, imeVisible: false }),
    r => r.layout('replacement'),
    r => r.layout('one', '%1', true),
    r => r.window.setLayout({ window: null, active: 'shell', inputTarget: 'one', columns: 81, rows: 24,
      panes: [{ id: '%1', left: 0, top: 0, width: 40, height: 24, visible: true }] }),
    r => r.window.beginSnapshot(),
    r => r.window.setInputEnabled(false),
    r => r.window.setPointerEnabled(false),
    r => r.window.setConnectionRecovery(true),
    r => r.window.setFontGesture(true),
    r => r.window.detachViewport(2),
    r => r.body.children[0].dispatchEvent({ type: 'pointerdown', pointerId: 5, clientY: 10 }),
  ];
  for (const cancel of cancellations) {
    const r = startPanelFling(), queued = r.pendingFrame();
    assert.equal(typeof queued, 'function');
    cancel(r);
    const offset = r.canvas.style.transform;
    queued(330); r.frame(250);
    assert.equal(r.canvas.style.transform, offset, cancel.toString());
    assert.deepEqual(r.messages.filter(m => m.type.startsWith('input')), []);
  }
});

test('taking pointer capture from an xterm cell does not cancel an active touch drag', () => {
  const r = touchRenderer(), t = r.terminals[0];
  r.pointer('pointerdown', 100, 100);
  r.pointer('pointermove', 100, 110, t, { isTrusted: true });
  assert.equal(t.host.captured, 1);
  r.pointer('lostpointercapture', 100, 110); // implicit child capture moved to host
  r.pointer('pointermove', 100, 140);
  assert.deepEqual(t.scrolls, [-2]);
  t.host.releasePointerCapture(); r.pointer('lostpointercapture', 100, 140);
  r.pointer('pointermove', 100, 180); r.pointer('pointerup', 100, 180);
  assert.deepEqual(t.scrolls, [-2], 'an actual loss still cancels the gesture');
});

test('fractional CSS row heights do not lose a step at the exact row boundary', () => {
  const r = touchRenderer(), t = r.terminals[0];
  const rect = t.screen.getBoundingClientRect();
  t.screen.getBoundingClientRect = () => ({ ...rect, height: 24 * 19.6, bottom: 24 * 19.6 });
  r.drag(100, 119.6); r.drag(100, 80.4);
  assert.deepEqual(t.scrolls, [-1, 1]);
});

test('touch TUI wheel uses row steps, captured target and raw channels without consuming keyboard or IME origins', () => {
  const r = touchRenderer(), t = r.terminals[0];
  t.modes.mouseTrackingMode = 'vt200';
  t.key({ domEvent: { key: 'c' } });
  r.drag(100, 141);
  assert.deepEqual(t.wheels.map(e => [e.deltaMode, e.deltaY]), [[1, -1], [1, -1]]);
  assert.deepEqual(r.messages.splice(0).map(m => [m.type, m.target, m.data]), [['input', 'one', 'wheel-up'], ['input', 'one', 'wheel-up']]);
  t.data('c'); assert.equal(r.messages.pop().type, 'keyboard');
  r.pointer('compositionstart');
  t.binaryMode = true; r.drag(100, 80);
  assert.deepEqual(r.messages.splice(0).map(m => [m.type, m.target, m.data]), [['input-binary', 'one', 'wheel-down']]);
  t.data('한'); assert.equal(r.messages.pop().text, '한');
  t.modes.mouseTrackingMode = 'none'; t.binaryMode = false; t.buffer.active.type = 'alternate';
  r.drag(100, 60);
  assert.deepEqual(r.messages.map(m => m.type), ['input', 'input'], 'alternate screen fallback remains in xterm, not the shortcut encoder');
  assert.deepEqual(t.scrolls, []);
  t.buffer.active.type = 'normal'; t.modes.mouseTrackingMode = 'x10'; r.drag(100, 80);
  assert.deepEqual(t.scrolls, [1], 'X10 does not support wheel reports');
});

test('scroll assist pages mouse-less alternate screens for agent panes and leaves other modes to xterm', () => {
  const r = touchRenderer(), t = r.terminals[0];
  const sent = () => r.messages.splice(0).map(m => [m.type, m.target, m.data, m.pointer]);
  t.buffer.active.type = 'alternate';
  r.drag(100, 121);
  assert.deepEqual(sent(), [['input', 'one', 'wheel-up', true]], 'auto without a detected CLI keeps xterm Up/Down');
  r.window.setScrollAssist('auto', ['shell']);
  r.drag(100, 141);
  assert.deepEqual(sent(), [['input', 'one', '\x1b[5~', true]], 'a new gesture pages on its first row only');
  const hint = t.host.querySelector('.page-hint'), fade = () => r.dom.animations.filter(a => a.options?.duration === 500);
  assert.equal(hint.textContent, 'PgUp \u2191', 'the sent page key flashes over the pane');
  assert.deepEqual([fade().length, JSON.stringify(fade()[0].keyframes)], [1, '[{"opacity":1},{"opacity":0}]'], 'and fades out over 500ms');
  r.drag(100, 79);
  assert.deepEqual(sent(), [['input', 'one', '\x1b[6~', true]], 'reversing starts a new gesture');
  assert.equal(t.host.querySelectorAll('.page-hint').length, 1);
  assert.deepEqual([hint.textContent, fade().map(a => a.cancelled)], ['PgDn \u2193', [true, false]], 'a new page key restarts the fade');
  assert.equal(fade()[1].options.easing, 'linear');
  r.window.matchMedia = () => ({ matches: true }); r.drag(100, 121);
  assert.equal(fade().at(-1).options.easing, 'step-end', 'reduced motion holds the hint, then hides it without a fade');
  delete r.window.matchMedia; sent();
  assert.deepEqual(t.wheels, [t.wheels[0]], 'xterm never sees assisted wheels');
  const wheel = (deltaY, timeStamp, extra = {}) => t.element.dispatchEvent({ type: 'wheel', deltaMode: 0, deltaY, timeStamp, ...extra });
  r.window.setScrollAssist('on', []);
  wheel(-60, 1000); wheel(-200, 1100); wheel(-20, 1200); wheel(-20, 1300);
  assert.deepEqual(sent(), [['input', 'one', '\x1b[5~', true], ['input', 'one', '\x1b[5~', true]],
    'pixel deltas accumulate a page per half screen (12 of 24 rows)');
  wheel(-20, 2000);
  assert.deepEqual(sent(), [['input', 'one', '\x1b[5~', true]], 'a pause starts a new gesture');
  wheel(20, 2050);
  assert.deepEqual(sent(), [['input', 'one', '\x1b[6~', true]], 'reversing right after a whole page starts a new gesture');
  assert.equal(wheel(-20, 2100, { shiftKey: true }), true); assert.equal(sent()[0][2], 'wheel-up', 'Shift bypasses the assist');
  t.modes.mouseTrackingMode = 'vt200'; r.drag(100, 121);
  assert.equal(sent()[0][2], 'wheel-up', 'mouse-tracking programs keep wheel reports');
  t.modes.mouseTrackingMode = 'none'; t.buffer.active.type = 'normal'; r.drag(100, 121);
  assert.deepEqual([sent(), t.scrolls], [[], [-1]], 'the normal screen keeps local scrollback');
  t.buffer.active.type = 'alternate';
  for (const [mode, panes] of [['off', ['shell']], ['auto', ['%9']], ['future', ['%9']]]) {
    r.window.setScrollAssist(mode, panes); r.drag(100, 121);
    assert.equal(sent()[0][2], 'wheel-up', `${mode} keeps xterm Up/Down`);
  }
  r.window.setScrollAssist('on', []); r.window.setInputEnabled(false); r.drag(100, 141);
  assert.deepEqual(sent(), [], 'closed input gates drop assisted pages');
});

test('inactive pane drag selects once without focus or scrolling, and remote split grids survive rendering', () => {
  const r = touchRenderer(); r.layout('one', '%1', true);
  const left = r.terminals[1], right = r.terminals[2];
  for (const pane of ['%1', '%2']) { r.window.outputPane(pane); r.window.resizePane(40, 24); }
  left.render(); right.render();
  assert.deepEqual([left.cols, right.cols], [40, 40]);
  assert.equal(r.canvas.style.width, '810px'); r.messages.length = 0;
  r.pointer('pointerdown', 100, 100, right); r.pointer('pointermove', 100, 140, right);
  assert.deepEqual(r.messages, [{ type: 'focus', pane: '%2', target: 'one' }]);
  r.layout('two', '%2', true);
  r.pointer('pointermove', 100, 180, right); r.pointer('pointerup', 100, 180, right); r.pointer('click', 100, 180, right);
  assert.equal(right.focuses, 0); assert.deepEqual(right.scrolls, []);
  r.drag(100, 140, right); assert.deepEqual(right.scrolls, [-2]);
});

test('horizontal drags and non-touch pointers stay outside vertical wheel handling', () => {
  const r = touchRenderer(), t = r.terminals[0];
  r.pointer('pointerdown', 100, 100);
  assert.equal(r.pointer('pointermove', 120, 110).defaultPrevented, undefined);
  r.pointer('pointermove', 120, 200); r.pointer('pointerup', 120, 200); r.pointer('click', 120, 200);
  assert.deepEqual(t.scrolls, []); assert.equal(t.focuses, 0);
  for (const pointerType of ['mouse', 'pen']) {
    r.pointer('pointerdown', 100, 100, t, { pointerType });
    r.pointer('pointermove', 100, 200, t, { pointerType });
    r.pointer('pointerup', 100, 200, t, { pointerType });
  }
  assert.deepEqual(t.scrolls, []);
});

const selectionMessages = r => r.messages.filter(message => message.type === 'selection');
// Native handle points for 20 CSS px rows: x and the visible row of the first and last cell.
const handles = (startX, startRow, endX, endRow) => ({
  start: { x: startX, top: startRow * 20, bottom: startRow * 20 + 20 }, end: { x: endX, top: endRow * 20, bottom: endRow * 20 + 20 } });

test('a short tap reads a hidden OSC 8 web or file target from bundled xterm without clicking through', async t => {
  const r = touchRenderer(), term = r.terminals[0];
  const parser = new xterm.Terminal();
  t.after(() => parser.dispose());
  const write = data => new Promise(done => parser.write(data, done));
  term._core = parser._core;
  term.buffer.active.getLine = y => parser.buffer.active.getLine(y - 50);
  term.modes.mouseTrackingMode = 'any';
  await write('\x1b]8;;https://example.org/');
  await write('docs?q=1#top\x1b\\공식 문서\x1b]8;;\x1b\\\r\n\x1b]8;;file:///work/a%20b.png\x1b\\미리 보기\x1b]8;;\x1b\\');
  r.pointer('pointerdown', 15, 10); // Right half of the first syllable.
  assert.deepEqual(r.messages, []);
  r.pointer('pointerup', 15, 10);
  r.hold();
  for (const type of ['mousemove', 'mousedown', 'mouseup', 'click']) {
    assert.equal(r.pointer(type, 15, 10, term, { sourceCapabilities: { firesTouchEvents: true } }).stopped, true);
  }
  assert.deepEqual(r.messages, [{ type: 'selection', state: 'link', pane: 'shell',
    url: 'https://example.org/docs?q=1#top', left: 10, top: 0, right: 20, bottom: 20 }]);
  assert.equal(term.selection, null);
  assert.equal(term.focuses, 0);
  await write('\x1b[H\x1b[2Kchanged');
  term.render();
  assert.equal(r.messages.length, 1, 'rendering cannot change an open link menu');
  r.window.clearSelection();
  r.pointer('pointerdown', 45, 30); // Space inside the OSC 8 file label.
  r.pointer('pointerup', 45, 30);
  assert.deepEqual(r.messages.at(-1), { type: 'selection', state: 'link', pane: 'shell', url: null,
    fileCandidate: 'file:///work/a%20b.png', previewTarget: 'one', left: 40, top: 20, right: 50, bottom: 40 });
  r.layout('two');
  assert.equal(r.messages.at(-1).state, 'cleared');
});

test('short taps recognize visible and wrapped web addresses but leave ordinary TUI text alone', () => {
  const r = touchRenderer({ lines: ['See https://example.org/a(b).', '[docs](https://example.org/manual)',
    ' '.repeat(56) + 'https://example.org/part', { text: 'two', wrapped: true }, 'source.rs:8'] });
  for (const [x, y, url] of [[85, 10, 'https://example.org/a(b)'], [25, 30, 'https://example.org/manual'],
    [15, 70, 'https://example.org/parttwo']]) {
    r.pointer('pointerdown', x, y); r.pointer('pointerup', x, y);
    assert.equal(r.messages.at(-1)?.url, url);
    assert.equal(r.messages.at(-1)?.state, 'link');
    r.window.clearSelection();
  }
  r.messages.length = 0;
  r.pointer('pointerdown', 15, 90); r.pointer('pointerup', 15, 90);
  assert.equal(r.pointer('mousedown', 15, 90).stopped, undefined);
  r.pointer('click', 15, 90);
  assert.deepEqual(r.messages, [{ type: 'show-keyboard' }]);
});

test('modified left clicks use the same link menu and leave unmodified mouse input to xterm', () => {
  for (const key of ['ctrlKey', 'metaKey']) {
    const r = touchRenderer({ lines: ['https://example.org'] }), term = r.terminals[0];
    term.modes.mouseTrackingMode = 'any';
    const mouse = { pointerType: 'mouse', button: 0 };
    for (const modifiers of [{}, { [key]: true, shiftKey: true }, { [key]: true, button: 2 }]) {
      assert.equal(r.pointer('pointerdown', 15, 10, term, { ...mouse, ...modifiers }).stopped, undefined);
      assert.equal(r.pointer('mousedown', 15, 10, term, mouse).stopped, undefined);
    }
    assert.equal(r.pointer('pointerdown', 15, 10, term, { ...mouse, [key]: true }).stopped, true);
    for (const type of ['mousedown', 'mouseup', 'click']) assert.equal(r.pointer(type, 15, 10, term, mouse).stopped, true);
    assert.deepEqual(r.messages.map(m => [m.state, m.url]), [['link', 'https://example.org']]);
  }
});

test('taps never reinterpret an unsupported OSC 8 label or follow a replaced destination', () => {
  const r = touchRenderer({ lines: ['https://visible.example'] }), term = r.terminals[0];
  let uri = 'javascript:alert(1)';
  term._core = { _oscLinkService: { getLinkData: () => ({ uri }) } };
  term.buffer.active.getLine(50).getCell(1).extended = { urlId: 1 };
  for (uri of ['javascript:alert(1)', 'data:text/html,bad', 'https://a.example/\n', 'https://a.example/' + 'a'.repeat(2048)]) {
    r.pointer('pointerdown', 15, 10); r.pointer('pointerup', 15, 10);
  }
  uri = 'https://first.example';
  r.pointer('pointerdown', 15, 10);
  uri = 'https://second.example';
  r.pointer('pointerup', 15, 10);
  assert.equal(r.pointer('click', 15, 10).stopped, true);
  assert.deepEqual(r.messages, []);
});

test('link taps yield to long press, scroll, input gates and target changes, including inactive panes', () => {
  for (const cancel of [r => r.window.setPointerEnabled(false), r => r.window.setInputEnabled(false),
    r => r.window.beginSnapshot(), r => r.window.setConnectionRecovery(true), r => r.window.setFontGesture(true),
    r => r.window.setImeAnimation(true, 1), r => r.layout('two'), r => r.pointer('pointercancel', 15, 10),
    r => r.pointer('pointermove', 15, 45), r => r.pointer('pointermove', 45, 10)]) {
    const r = touchRenderer({ lines: ['https://example.org'] });
    r.pointer('pointerdown', 15, 10); cancel(r); r.pointer('pointerup', 15, 10);
    assert.deepEqual(selectionMessages(r), []);
  }
  const r = touchRenderer({ lines: ['https://example.org'] });
  r.layout('one', '%1', true);
  const right = r.terminals[2];
  r.messages.length = 0;
  r.pointer('pointerdown', 15, 10, right); r.pointer('pointerup', 15, 10, right);
  r.pointer('click', 15, 10, right);
  assert.deepEqual(r.messages.map(m => [m.type, m.state, m.pane]), [['selection', 'link', '%2']]);
  r.window.clearSelection();
  r.longPress(15, 10, right); r.pointer('pointerup', 15, 10, right);
  assert.equal(r.messages.at(-1).state, 'menu');
  assert.equal(r.window.selectedText(), 'https://example.org');
});

test('bundled xterm parser retains terminal file targets on the long-pressed buffer cells', async () => {
  const r = touchRenderer({ lines: [''] }), t = r.terminals[0];
  const parser = new xterm.Terminal({ allowProposedApi: true });
  const write = data => new Promise(done => parser.write(data, done));
  await write('\x1b]8;;file:///work/a%20');
  await write('b.png\x1b\\미리 보기\x1b]8;;\x1b\\');
  t._core = parser._core;
  t.buffer.active.getLine = y => parser.buffer.active.getLine(y - 50);
  r.longPress(15, 10); r.pointer('pointerup', 15, 10);
  assert.equal(r.messages.at(-1).fileCandidate, 'file:///work/a%20b.png');
  r.window.clearSelection();
  await write('\r\x1b[2Kplain');
  r.longPress(15, 10); r.pointer('pointerup', 15, 10);
  assert.equal(r.messages.at(-1).fileCandidate, undefined);
  parser.dispose();
});

test('selection follows OSC 8 metadata without emitting a mouse event and forgets overwritten links', () => {
  const r = touchRenderer({ lines: ['screen shot', 'reference'] }), t = r.terminals[0];
  const links = [null, { uri: 'file:///tmp/a%20b.png' }, { uri: 'https://example.org/docs' }];
  t._core = { _oscLinkService: { getLinkData: id => links[id] } };
  for (let i = 0; i < 11; ++i) t.buffer.active.getLine(50).getCell(i).extended = { urlId: 1 };
  for (let i = 0; i < 9; ++i) t.buffer.active.getLine(51).getCell(i).extended = { urlId: 2 };
  r.longPress(25, 10); r.pointer('pointerup', 25, 10);
  assert.equal(r.window.selectedText(), 'screen shot');
  assert.equal(r.messages.at(-1).fileCandidate, links[1].uri);
  assert.equal(r.messages.at(-1).previewTarget, 'one');
  assert.equal(r.messages.at(-1).url, null);
  r.window.clearSelection();
  r.longPress(25, 30); r.pointer('pointerup', 25, 30);
  assert.equal(r.messages.at(-1).url, links[2].uri);
  r.window.clearSelection();
  links[2].uri = 'javascript:bad.js';
  r.longPress(25, 30); r.pointer('pointerup', 25, 30);
  assert.equal(r.messages.at(-1).url, null);
  assert.equal(r.messages.at(-1).fileCandidate, undefined);
  assert.ok(r.messages.every(m => m.type === 'selection'));
});

test('visible Markdown, quoted, source and wrapped references reach native file validation', () => {
  for (const [lines, name, x, y] of [
    [['![result](artifacts/a b.png)'], 'artifacts/a b.png', 45, 10],
    [['"한 글.jpg"'], '한 글.jpg', 45, 10],
    [['see src/lib.rs:13:2'], 'src/lib.rs:13:2', 65, 10],
    [[' '.repeat(60) + '/tmp/abcdefghijklmno', { text: 'p.webp', wrapped: true }], '/tmp/abcdefghijklmnop.webp', 15, 30],
  ]) {
    const r = touchRenderer({ lines });
    r.longPress(x, y); r.pointer('pointerup', x, y);
    assert.equal(r.messages.at(-1).fileCandidate, name);
  }
});

test('long press selects a word or a wrapped link and opens the menu without remote input', () => {
  const r = touchRenderer({ lines: [
    'echo hello-world done',
    'x'.repeat(60) + 'https://example.com/',
    { text: 'path?q=(1)). tail', wrapped: true },
  ] }), t = r.terminals[0];
  r.longPress(75, 10);
  assert.deepEqual(t.selection, { column: 5, row: 50, length: 11 });
  assert.deepEqual(r.messages, [{ type: 'selection', pane: 'shell', state: 'start' }]);
  r.pointer('pointerup', 75, 10);
  assert.deepEqual(r.messages.at(-1), { type: 'selection', pane: 'shell', state: 'menu', target: 'one', url: null, lineBreaks: false,
    left: 50, top: 0, right: 160, bottom: 20, handles: handles(50, 0, 160, 0) });
  for (const type of ['mousedown', 'mouseup', 'click']) assert.equal(r.pointer(type, 75, 10).stopped, true);
  assert.equal(r.window.selectedText(), 'hello-world');
  // A tap outside a native menu only dismisses the selection.
  r.messages.length = 0;
  r.pointer('pointerdown', 300, 300); r.pointer('pointerup', 300, 300);
  assert.equal(r.pointer('click', 300, 300).stopped, true);
  assert.deepEqual(r.messages, [{ type: 'selection', pane: 'shell', state: 'cleared' }]);
  assert.equal(t.selection, null); assert.equal(r.window.selectedText(), null);

  // Pressing the wrapped half selects the whole link, without the closing punctuation.
  r.messages.length = 0;
  r.longPress(35, 50); r.pointer('pointerup', 35, 50);
  assert.deepEqual(t.selection, { column: 60, row: 51, length: 30 });
  assert.deepEqual(r.messages.at(-1), { type: 'selection', pane: 'shell', state: 'menu', target: 'one',
    url: 'https://example.com/path?q=(1)', lineBreaks: false, left: 0, top: 20, right: 800, bottom: 60, handles: handles(600, 1, 100, 2) });
  assert.equal(r.window.selectedText(), 'https://example.com/path?q=(1)');
  r.messages.length = 0;
  r.window.clearSelection();
  assert.equal(t.selection, null); assert.deepEqual(r.messages, [], 'native clears are not echoed');
  assert.equal(t.focuses, 0); assert.deepEqual(t.scrolls, []);
});

test('native handles move either end of a finished selection without crossing and follow the rows', () => {
  const r = touchRenderer({ lines: ['echo hello-world done', 'next row text', 'ab 한글 cd'] }), t = r.terminals[0];
  r.longPress(75, 10); r.pointer('pointerup', 75, 10);
  assert.deepEqual(t.selection, { column: 5, row: 50, length: 11 });
  const last = () => { const m = r.messages.at(-1); r.messages.length = 0; return m; };
  last();
  // The end handle takes the nearest cell boundary as the cell after the selection.
  r.window.adjustSelection('end', 212, 10);
  assert.deepEqual(t.selection, { column: 5, row: 50, length: 16 });
  const moved = last();
  assert.equal(moved.adjusted, true);
  assert.deepEqual(moved.handles, handles(50, 0, 210, 0));
  assert.deepEqual([moved.left, moved.right], [50, 210]);
  assert.equal(r.window.selectedText(), 'hello-world done');
  r.window.adjustSelection('start', 3, 10);
  assert.deepEqual(t.selection, { column: 0, row: 50, length: 21 });
  last();
  r.window.adjustSelection('start', 4, 14);
  assert.deepEqual(r.messages, [], 'the same cells report nothing');
  // Handles never cross: one cell stays selected.
  r.window.adjustSelection('start', 790, 10);
  assert.deepEqual(t.selection, { column: 20, row: 50, length: 1 });
  last();
  r.window.adjustSelection('end', -50, 10);
  assert.deepEqual(r.messages, []);
  // Into the next row; the menu spans both rows.
  r.window.adjustSelection('end', 100, 30);
  assert.deepEqual(t.selection, { column: 20, row: 50, length: 70 });
  assert.deepEqual(last().handles, handles(200, 0, 100, 1));
  assert.equal(r.window.selectedText(), 'e\nnext row t');
  // A wide character stays whole at either end.
  r.window.adjustSelection('end', 100, 50);
  r.window.adjustSelection('start', 40, 50);
  assert.deepEqual(t.selection, { column: 3, row: 52, length: 7 }, 'the right half of 한 starts at its left half');
  r.window.adjustSelection('end', 50, 50);
  assert.deepEqual(t.selection, { column: 3, row: 52, length: 2 });
  r.window.adjustSelection('end', 60, 50);
  assert.deepEqual(t.selection, { column: 3, row: 52, length: 4 }, 'ending inside 글 takes all of it');
  r.window.adjustSelection('start', 'x', 50); r.window.adjustSelection('middle', 10, 10);
  assert.deepEqual(t.selection, { column: 3, row: 52, length: 4 });
  last();

  // Output that scrolls the rows moves the menu and handles, then clears once they leave.
  t.buffer.active.viewportY = 51; t.render();
  const scrolled = last();
  assert.equal(scrolled.adjusted, undefined);
  assert.deepEqual(scrolled.handles, handles(30, 1, 70, 1));
  t.render();
  assert.deepEqual(r.messages, [], 'an unchanged render reports nothing');
  t.buffer.active.viewportY = 80; t.render();
  assert.deepEqual(last(), { type: 'selection', pane: 'shell', state: 'cleared' });
  r.window.adjustSelection('end', 100, 10);
  assert.equal(t.selection, null); assert.deepEqual(r.messages, []);
  assert.equal(t.focuses, 0); assert.deepEqual(t.scrolls, []);
});

test('long press tolerates small movement, keeps wide characters whole and drags in both directions', () => {
  const r = touchRenderer({ lines: ['한글 단어 abc def'] }), t = r.terminals[0];
  r.window.setInputEnabled(false); // Local selection is read-only, unlike remote input.
  r.messages.length = 0;
  r.pointer('pointerdown', 65, 10); r.pointer('pointermove', 72, 17);
  assert.equal(t.selection, null, 'the timer has not fired yet');
  r.hold();
  assert.deepEqual(t.selection, { column: 5, row: 50, length: 4 }, 'the right half selects the whole syllable word');
  const forward = r.pointer('pointermove', 165, 10);
  assert.equal(forward.defaultPrevented, true); assert.equal(forward.stopped, true);
  assert.deepEqual(t.selection, { column: 5, row: 50, length: 12 });
  r.pointer('pointermove', 15, 10);
  assert.deepEqual(t.selection, { column: 0, row: 50, length: 9 }, 'a wide character right half extends to its start');
  r.pointer('pointerup', 15, 10);
  assert.deepEqual(r.messages.at(-1), { type: 'selection', pane: 'shell', state: 'menu', target: 'one', url: null, lineBreaks: false,
    left: 0, top: 0, right: 90, bottom: 20, handles: handles(0, 0, 90, 0) });
  assert.equal(r.window.selectedText(), '한글 단어');
  assert.deepEqual(t.scrolls, []); assert.deepEqual(r.messages.filter(m => m.type !== 'selection'), []);
});

test('moving first keeps scrolling, blank cells select one cell and only a leading http link opens', () => {
  const r = touchRenderer({ lines: ['https://a.example/x, then more', 'javascript:alert(1) www.example.com'] }), t = r.terminals[0];
  r.longPress(500, 210); r.pointer('pointerup', 500, 210);
  assert.deepEqual(t.selection, { column: 50, row: 60, length: 1 });
  assert.equal(selectionMessages(r).at(-1).url, null);
  r.pointer('pointerdown', 0, 0); r.pointer('pointerup', 0, 0);
  // The comma ends the initial link; a selection extended past it still starts with that link.
  r.longPress(55, 10);
  assert.deepEqual(t.selection, { column: 0, row: 50, length: 19 });
  r.pointer('pointermove', 295, 10); r.pointer('pointerup', 295, 10);
  assert.equal(r.window.selectedText(), 'https://a.example/x, then more');
  assert.equal(selectionMessages(r).at(-1).url, 'https://a.example/x');
  for (const x of [55, 285]) {
    r.pointer('pointerdown', 0, 0); r.pointer('pointerup', 0, 0);
    r.longPress(x, 30); r.pointer('pointerup', x, 30);
    assert.equal(selectionMessages(r).at(-1).url, null, 'other schemes and bare hosts are not links');
  }
  r.pointer('pointerdown', 0, 0); r.pointer('pointerup', 0, 0); r.messages.length = 0;
  r.pointer('pointerdown', 100, 100); r.pointer('pointermove', 100, 108); r.hold();
  r.pointer('pointermove', 100, 141); r.pointer('pointerup', 100, 141);
  assert.deepEqual(t.scrolls, [-2]); assert.equal(t.selection, null);
  r.pointer('pointerdown', 100, 100); r.pointer('pointermove', 108, 100); r.hold(); r.pointer('pointerup', 108, 100);
  assert.equal(t.selection, null); assert.deepEqual(selectionMessages(r), []);
});

test('mouse-reporting and inactive panes select locally without wheel, pointer or focus input', () => {
  const r = touchRenderer({ lines: ['vim buffer text'] }), t = r.terminals[0];
  t.modes.mouseTrackingMode = 'any';
  r.longPress(15, 10); r.pointer('pointermove', 15, 200); r.pointer('pointerup', 15, 200);
  assert.deepEqual(t.selection, { column: 0, row: 50, length: 802 });
  assert.deepEqual(t.wheels, []); assert.deepEqual(r.messages.filter(m => m.type !== 'selection'), []);

  r.layout('one', '%1', true);
  const left = r.terminals[1], right = r.terminals[2];
  assert.equal(t.selection, null, 'a layout change clears the selection');
  r.messages.length = 0;
  r.longPress(15, 10, right); r.pointer('pointerup', 15, 10, right);
  assert.deepEqual(r.messages.at(-1), { type: 'selection', pane: '%2', state: 'menu', target: null, url: null, lineBreaks: false,
    left: 0, top: 0, right: 30, bottom: 20, handles: handles(0, 0, 30, 0) });
  assert.equal(r.messages.some(m => m.type === 'focus'), false);
  r.messages.length = 0;
  r.pointer('pointerdown', 15, 10, left); r.pointer('pointerup', 15, 10, left);
  assert.deepEqual(r.messages, [{ type: 'selection', pane: '%2', state: 'cleared' }]);
  r.longPress(15, 10, left); r.pointer('pointerup', 15, 10, left);
  assert.equal(r.messages.at(-1).target, 'one');
  assert.equal(r.window.selectedText(), 'vim');
});

test('selection waits for pinch, recovery and snapshots, and every cancellation reports a clear', () => {
  for (const block of [r => r.window.setFontGesture(true), r => r.window.setConnectionRecovery(true), r => r.window.beginSnapshot()]) {
    const r = touchRenderer({ lines: ['blocked'] });
    block(r); r.messages.length = 0;
    r.longPress(15, 10); r.pointer('pointerup', 15, 10);
    assert.equal(r.terminals[0].selection, null); assert.deepEqual(selectionMessages(r), []);
  }
  const cleared = [{ type: 'selection', pane: 'shell', state: 'cleared' }];
  const cancellations = [
    r => r.layout('replacement'),
    r => r.window.setConnectionRecovery(true),
    r => r.window.beginSnapshot(),
    r => r.window.setFontGesture(true),
    r => r.window.setPointerEnabled(false),
    r => r.window.setViewport({ version: 1, width: 807, logicalHeight: 480, visibleHeight: 240, imeVisible: true }),
    r => r.terminals[0].clearSelection(), // xterm: buffer switch, row resize or mouse mode change
    r => r.pointer('pointerdown', 15, 10, r.terminals[0], { isPrimary: false }),
  ];
  for (const [index, cancel] of cancellations.entries()) for (const released of [true, false]) {
    const r = touchRenderer({ lines: ['selected'] }), t = r.terminals[0];
    r.longPress(15, 10);
    if (released) r.pointer('pointerup', 15, 10);
    r.messages.length = 0;
    cancel(r);
    assert.deepEqual(selectionMessages(r), cleared, `cancellation ${index}`);
    assert.equal(t.selection, null); assert.equal(r.window.selectedText(), null);
    r.pointer('pointermove', 100, 100); r.pointer('pointerup', 100, 100);
    assert.deepEqual(selectionMessages(r), cleared, 'a cancelled drag cannot reopen the menu');
  }
  const r = touchRenderer({ lines: ['selected'] });
  r.longPress(15, 10); r.messages.length = 0;
  r.pointer('pointercancel', 15, 10);
  assert.deepEqual(selectionMessages(r), cleared);
});

test('touch long press consumes contextmenu and horizontal panning before xterm', () => {
  const r = touchRenderer({ lines: ['word'] }), t = r.terminals[0];
  r.pointer('pointerdown', 15, 10);
  assert.equal(r.pointer('touchmove', 15, 10).defaultPrevented, undefined, 'panning is not blocked before the long press');
  r.hold();
  const menu = r.pointer('contextmenu', 15, 10);
  assert.equal(menu.defaultPrevented, true); assert.equal(menu.stopped, true);
  assert.equal(r.pointer('touchmove', 40, 10).defaultPrevented, true);
  r.pointer('pointerup', 15, 10);
  r.pointer('pointerdown', 15, 10, t, { pointerType: 'mouse' }); r.pointer('pointerup', 15, 10, t, { pointerType: 'mouse' });
  assert.equal(t.selection, null, 'a mouse press clears the touch selection');
  assert.equal(r.pointer('contextmenu', 15, 10, t, { pointerType: 'mouse' }).stopped, undefined, 'a mouse right click keeps xterm behavior');
});

test('a long word broken by a real line break selects across rows and reports the break', () => {
  const tail = 'b'.repeat(20) + '/end';
  const r = touchRenderer({ lines: [
    '  https://example.com/' + 'a'.repeat(58),
    `  ${tail} more`,
    'word '.repeat(14) + 'tenletters',
    'next line',
    'x'.repeat(60) + 'y'.repeat(20),
    '      deeper than the word',
  ] }), t = r.terminals[0];
  // Apps and tmux redraws break the link with a newline; the continuation keeps its indentation.
  r.longPress(105, 30); r.pointer('pointerup', 105, 30);
  assert.deepEqual(t.selection, { column: 2, row: 50, length: 104 });
  const url = 'https://example.com/' + 'a'.repeat(58) + tail;
  assert.deepEqual(r.messages.at(-1), { type: 'selection', pane: 'shell', state: 'menu', target: 'one',
    url, lineBreaks: true, left: 0, top: 0, right: 800, bottom: 40, handles: handles(20, 0, 260, 1) });
  assert.equal(r.window.selectedText(), `https://example.com/${'a'.repeat(58)}\n  ${tail}`, 'copy keeps the line break');
  r.pointer('pointerdown', 0, 0); r.pointer('pointerup', 0, 0);
  r.longPress(25, 10); r.pointer('pointerup', 25, 10);
  assert.deepEqual(t.selection, { column: 2, row: 50, length: 104 }, 'the first row selects the same link');
  // A short word that happens to end at the edge stays on its row.
  r.pointer('pointerdown', 0, 0); r.pointer('pointerup', 0, 0);
  r.longPress(755, 50); r.pointer('pointerup', 755, 50);
  assert.deepEqual(t.selection, { column: 70, row: 52, length: 10 });
  assert.equal(r.messages.at(-1).lineBreaks, false);
  // A row indented deeper than where the long word began starts a new line.
  r.pointer('pointerdown', 0, 0); r.pointer('pointerup', 0, 0);
  r.longPress(15, 90); r.pointer('pointerup', 15, 90);
  assert.deepEqual(t.selection, { column: 0, row: 54, length: 80 });
});

test('a long word broken a few cells before the edge still continues on the next row', () => {
  const r = touchRenderer({ lines: [
    '  see https://example.com/' + 'a'.repeat(50),
    '  ' + 'b'.repeat(10) + '?q=end',
    '/usr/local/share/some/long/file-one.txt',
    '/usr/local/share/some/long/file-two.txt',
    'z'.repeat(71),
    'continues past the slack',
  ] }), t = r.terminals[0];
  // The first row ends four cells short of the 80-column edge, inside the right margin.
  r.longPress(305, 10); r.pointer('pointerup', 305, 10);
  assert.deepEqual(t.selection, { column: 6, row: 50, length: 92 });
  const url = 'https://example.com/' + 'a'.repeat(50) + 'b'.repeat(10) + '?q=end';
  assert.deepEqual(r.messages.at(-1), { type: 'selection', pane: 'shell', state: 'menu', target: 'one',
    url, lineBreaks: true, left: 0, top: 0, right: 800, bottom: 40, handles: handles(60, 0, 180, 1) });
  r.pointer('pointerdown', 0, 0); r.pointer('pointerup', 0, 0);
  r.longPress(105, 30); r.pointer('pointerup', 105, 30);
  assert.deepEqual(t.selection, { column: 6, row: 50, length: 92 }, 'the continuation selects the same link');
  // Lines that end far from the edge stay separate even when they are long words.
  r.pointer('pointerdown', 0, 0); r.pointer('pointerup', 0, 0);
  r.longPress(55, 50); r.pointer('pointerup', 55, 50);
  assert.deepEqual(t.selection, { column: 0, row: 52, length: 39 });
  assert.equal(r.messages.at(-1).lineBreaks, false);
  // Nine blank cells is past the margin.
  r.pointer('pointerdown', 0, 0); r.pointer('pointerup', 0, 0);
  r.longPress(55, 90); r.pointer('pointerup', 55, 90);
  assert.deepEqual(t.selection, { column: 0, row: 54, length: 71 });
});

test('Chrome\'s earlier long press starts the selection and its mouse motion never reaches xterm', () => {
  const r = touchRenderer({ lines: ['vim buffer text'] }), t = r.terminals[0];
  t.modes.mouseTrackingMode = 'any';
  r.pointer('pointerdown', 15, 10);
  // Chrome moves the mouse to the finger, then sends contextmenu at the system touch & hold delay.
  assert.equal(r.pointer('mousemove', 15, 10).stopped, true);
  assert.equal(r.pointer('contextmenu', 15, 10).defaultPrevented, true);
  assert.deepEqual(t.selection, { column: 0, row: 50, length: 3 });
  r.hold();
  assert.deepEqual(selectionMessages(r).map(m => m.state), ['start'], 'our own timer does not restart it');
  r.pointer('pointerup', 15, 10);
  assert.equal(selectionMessages(r).at(-1).state, 'menu');
  assert.equal(r.pointer('mousemove', 15, 10).stopped, undefined, 'motion after the finger lifts is unchanged');
  assert.deepEqual(r.messages.filter(m => m.type !== 'selection'), []);
  // A contextmenu after the finger moved away is only consumed.
  r.pointer('pointerdown', 0, 0); r.pointer('pointerup', 0, 0); r.messages.length = 0;
  r.pointer('pointerdown', 100, 100); r.pointer('pointermove', 100, 120);
  r.pointer('contextmenu', 100, 120); r.pointer('pointerup', 100, 120);
  assert.deepEqual(selectionMessages(r), []);
});

test('a finger resting on a pane keeps the textarea focused through Chrome\'s long-press blur', () => {
  const r = touchRenderer({ lines: ['word'] }), t = r.terminals[0], events = [];
  const textarea = t.textarea = { focus(options) {
    events.push(['refocus', JSON.stringify(options)]);
    // Blink dispatches the nested focus events before the outer blur's focusout.
    for (const type of ['focus', 'focusin']) {
      const event = { type, target: textarea };
      r.root.dispatchEvent(event); events.push([type, event.stopped === true]);
    }
  } };
  const blur = (relatedTarget = null) => {
    const event = { type: 'blur', target: textarea, relatedTarget };
    r.root.dispatchEvent(event);
    const out = { type: 'focusout', target: textarea, relatedTarget };
    r.root.dispatchEvent(out);
    return [event.stopped === true, out.stopped === true];
  };
  assert.deepEqual(blur(), [false, false], 'no finger rests on a pane');
  r.pointer('pointerdown', 15, 10);
  assert.deepEqual(blur(), [true, true]);
  assert.deepEqual(events, [['refocus', '{"preventScroll":true}'], ['focus', true], ['focusin', true]],
    'xterm and the editor-focus bridge never see the textarea leave');
  events.length = 0;
  assert.deepEqual(blur({ tagName: 'TEXTAREA' }), [false, false], 'moving focus to another element is not undone');
  r.pointer('pointerup', 15, 10);
  assert.deepEqual(blur(), [false, false], 'a lifted finger releases the hold');
  r.pointer('pointerdown', 15, 10); r.pointer('pointercancel', 15, 10);
  assert.deepEqual(blur(), [false, false], 'a cancelled touch releases the hold');
  assert.deepEqual(events, []);
  const other = { type: 'blur', target: { focus() { throw new Error('not a pane textarea'); } }, relatedTarget: null };
  r.pointer('pointerdown', 15, 10); r.root.dispatchEvent(other);
  assert.equal(other.stopped, undefined);
});

test('the soft keyboard opens on a finished tap only, never for a long press, drag or with the tap setting off', () => {
  const r = touchRenderer({ lines: ['word'] }), t = r.terminals[0];
  const textarea = t.textarea = { setAttribute(name, value) { this[name] = value; }, removeAttribute(name) { delete this[name]; } };
  const shows = () => r.messages.filter(m => m.type === 'show-keyboard').length;
  const tap = (x = 15, y = 10) => { r.pointer('pointerdown', x, y); r.pointer('pointerup', x, y); r.pointer('click', x, y); };

  // Touch down with the IME hidden keeps Chrome's focus steps from raising it.
  r.pointer('pointerdown', 15, 10);
  assert.equal(textarea.inputmode, 'none');
  r.hold(); r.pointer('pointerup', 15, 10);
  for (const type of ['mousedown', 'mouseup', 'click']) r.pointer(type, 15, 10);
  assert.equal(shows(), 0, 'selection never opens the keyboard');
  assert.equal(textarea.inputmode, 'none');
  // The tap that dismisses the selection menu stays closed too.
  tap();
  assert.equal(shows(), 0);
  assert.equal(textarea.inputmode, 'none');

  r.drag(100, 140);
  assert.equal(shows(), 0, 'a drag never opens the keyboard');

  const focuses = t.focuses;
  tap();
  assert.equal(shows(), 1, 'a finished tap asks native for the IME');
  assert.equal(textarea.inputmode, undefined);
  assert.equal(t.focuses, focuses + 1);

  r.window.setTouchKeyboard(false); r.messages.length = 0;
  tap();
  assert.equal(shows(), 0, 'with the setting off only the keyboard button opens it');
  assert.equal(textarea.inputmode, 'none');
  assert.equal(t.focuses, focuses + 2, 'the tap still focuses the editor for a hardware keyboard');
  r.window.allowKeyboard();
  assert.equal(textarea.inputmode, undefined, 'native keyboard requests lift the mark');

  // An open IME stays as it is.
  r.window.setTouchKeyboard(true);
  r.window.setViewport({ version: 1, width: 807, logicalHeight: 480, visibleHeight: 80, imeVisible: true });
  r.pointer('pointerdown', 15, 10);
  assert.equal(textarea.inputmode, undefined);
  r.pointer('pointerup', 15, 10);

  // A mouse click is not a touch tap.
  r.messages.length = 0;
  for (const type of ['pointerdown', 'pointerup', 'click']) r.pointer(type, 15, 10, t, { pointerType: 'mouse' });
  assert.equal(shows(), 0);
});

test('target changes, disabled input, recovery, pinch and cancellation discard unsent touch movement', () => {
  for (const reason of ['target', 'disable', 'recovery', 'pinch', 'cancel', 'capture', 'second-pointer']) {
    const r = touchRenderer(), t = r.terminals[0];
    t.modes.mouseTrackingMode = 'any';
    r.pointer('pointerdown', 100, 100); r.pointer('pointermove', 100, 119);
    switch (reason) {
      case 'target': r.layout('two'); break;
      case 'disable': r.window.setInputEnabled(false); r.window.setInputEnabled(true); break;
      case 'recovery': r.window.setConnectionRecovery(true); r.window.setConnectionRecovery(false); break;
      case 'pinch': r.window.setFontGesture(true); r.window.setFontGesture(false); break;
      case 'cancel': r.pointer('pointercancel', 100, 119); break;
      case 'capture': r.pointer('lostpointercapture', 100, 119); break;
      case 'second-pointer': r.pointer('pointerdown', 110, 119, t, { pointerId: 2, isPrimary: false }); break;
    }
    r.pointer('pointermove', 100, 160); r.pointer('pointerup', 100, 160); r.pointer('click', 100, 160);
    assert.deepEqual(t.wheels, [], reason); assert.equal(t.focuses, 0, reason);
    r.drag(100, 119); assert.deepEqual(t.wheels, [], `${reason}: remainder must not survive into the next gesture`);
    r.drag(100, 120); assert.equal(t.wheels.length, 1, reason);
    assert.equal(r.messages.filter(m => m.type === 'input').at(-1).target, reason === 'target' ? 'two' : 'one');
  }
});

test('pane boundary drags follow the shared input, recovery, pinch and IME gates', () => {
  const start = (r, x = 410) => {
    const b = r.canvas.children.filter(c => c.className === 'boundary vertical').at(-1);
    b.dispatchEvent({ type: 'pointerdown', pointerId: 1, clientX: x, clientY: 100 });
    return b;
  };
  const resized = r => r.messages.filter(m => m.type === 'resize-pane');
  const ready = () => { const r = touchRenderer(); r.layout('one', '%1', true); r.messages.length = 0; return r; };
  const allowed = ready(), b = start(allowed);
  b.onpointerup({ clientX: 450, clientY: 100 });
  assert.equal(resized(allowed).length, 1);
  assert.equal(resized(allowed)[0].target, 'one');
  for (const block of [r => r.window.setInputEnabled(false), r => r.window.setConnectionRecovery(true),
    r => r.window.setPointerEnabled(false), r => r.window.setFontGesture(true), r => r.window.setImeAnimation(true, 1)]) {
    const before = ready(); block(before);
    const held = start(before);
    assert.equal(held.captured, undefined, `${block}: a blocked drag must not start`);
    assert.ok(!held.onpointerup);
    const during = ready(), active = start(during); block(during);
    active.onpointerup?.({ clientX: 450, clientY: 100 });
    assert.deepEqual(resized(during), [], `${block}: a drag blocked before release must not resize`);
  }
  for (const [block, unblock] of [[r => r.window.setInputEnabled(false), r => r.window.setInputEnabled(true)],
    [r => r.window.setConnectionRecovery(true), r => r.window.setConnectionRecovery(false)],
    [r => r.window.setPointerEnabled(false), r => r.window.setPointerEnabled(true)],
    [r => r.window.setImeAnimation(true, 1), r => r.window.setImeAnimation(false, 2)]]) {
    const r = ready(), held = start(r); block(r); unblock(r);
    held.onpointerup?.({ clientX: 450, clientY: 100 });
    assert.deepEqual(resized(r), [], `${block}: a briefly blocked drag must stay discarded`);
    start(r).onpointerup({ clientX: 450, clientY: 100 });
    assert.equal(resized(r).length, 1, `${block}: the next drag works again`);
  }
});

test('semantic keys use the shared encoder channel once and preserve cursor mode and physical modifiers', () => {
  const r = keyboardRenderer();
  r.terminal.modes.applicationCursorKeysMode = true;
  r.key('ArrowLeft', '\x1b[1;7D', { ctrlKey: true, altKey: true });
  r.key('c', 'c');
  r.window.sendShortcut('left', false, true, false);
  assert.deepEqual(r.messages, [
    { type: 'keyboard', user: true, key: 'left', text: null, control: true, shift: false, alt: true, applicationCursor: true, pane: 'shell', target: null },
    { type: 'keyboard', user: true, key: 'c', text: 'c', control: false, shift: false, alt: false, applicationCursor: true, pane: 'shell', target: null },
    { type: 'keyboard', user: true, key: 'left', text: null, control: false, shift: true, alt: false, applicationCursor: true, pane: 'shell', target: null },
  ]);
  r.messages.length = 0;
  r.window.setInputEnabled(false); r.key('c', 'c'); r.window.sendShortcut('left', false, false, false);
  assert.deepEqual(r.messages, [{ type: 'blocked-input' }, { type: 'blocked-input' }]);
});

test('IME commits once while paste mouse and protocol responses bypass semantic input', () => {
  const r = keyboardRenderer();
  r.emit('compositionstart');
  r.emit('input', { inputType: 'insertCompositionText', data: 'ㅎ' });
  r.emit('input', { inputType: 'insertCompositionText', data: '한' });
  assert.deepEqual(r.messages, [], 'intermediate composition events do not submit anything');
  r.terminal.data('\x1b[0n'); // a terminal protocol response during composition
  r.emit('compositionend');
  r.terminal.data('한😀'); // finalized delta from xterm, not compositionend.data
  r.emit('paste'); r.terminal.data('pasted text');
  r.flushTimers();
  r.terminal.data('\x1b[<0;1;1M'); r.terminal.binary('\x1b[M \x85\xff');
  assert.equal(r.window.preparePaste('composer'), 'composer');
  assert.deepEqual(r.messages, [
    { type: 'input', data: '\x1b[0n', pane: 'shell', target: null },
    { type: 'keyboard', user: true, key: 'text', text: '한😀', control: false, shift: false, alt: false, applicationCursor: false, pane: 'shell', target: null },
    { type: 'input', data: 'pasted text', user: true, pane: 'shell', target: null },
    { type: 'input', data: '\x1b[<0;1;1M', pointer: true, user: true, pane: 'shell', target: null },
    { type: 'input-binary', data: '\x1b[M \x85\xff', pointer: true, user: true, pane: 'shell', target: null },
  ]);
});

test('only the user\'s own input is marked to take the tmux window size, never emulator replies', () => {
  // xterm answers these queries through the same onData as typed keys.
  const replies = ['\x1b[?1;2c', '\x1b[>0;276;0c', '\x1b[0n', '\x1b[3;5R', '\x1b[?3;5R', '\x1b[?2004;1$y',
    '\x1b[8;24;80t', '\x1b[4;480;640t', '\x1b]11;rgb:1111/1515/1b1b\x1b\\', '\x1bP1$r0m\x1b\\', '\x1b[I', '\x1b[O'];
  const r = keyboardRenderer();
  const unmarked = () => r.messages.splice(0).filter(m => m.user !== undefined);
  for (const reply of replies) r.terminal.data(reply);
  assert.deepEqual(r.messages.map(m => [m.type, m.data]), replies.map(reply => ['input', reply]));
  assert.deepEqual(unmarked(), [], 'an idle renderer answering queries must not claim the window');
  // A reply right after a key, or while an IME composes, stays a reply.
  r.key('a', 'a'); r.terminal.data('\x1b[0n');
  r.emit('compositionstart'); r.emit('input', { inputType: 'insertCompositionText', data: '한' });
  r.terminal.data('\x1b[3;5R');
  r.emit('compositionend'); r.terminal.data('한'); r.flushTimers();
  assert.deepEqual(r.messages.map(m => [m.type, m.user === true]),
    [['keyboard', true], ['input', false], ['input', false], ['keyboard', true]]);
  r.messages.length = 0;
  r.emit('paste'); r.terminal.data('pasted'); r.flushTimers(); r.terminal.data('\x1b[0n');
  r.window.sendShortcut('c', true, false, false);
  r.terminal.data('\x1b[<0;1;1M'); r.terminal.binary('\x1b[M !!');
  assert.deepEqual(r.messages.map(m => [m.type, m.user === true]),
    [['input', true], ['input', false], ['keyboard', true], ['input', true], ['input-binary', true]]);
  // A blocked renderer reports blocked input, never a marked message.
  r.messages.length = 0; r.window.setInputEnabled(false);
  r.key('a', 'a'); r.terminal.data('\x1b[0n');
  assert.deepEqual(r.messages, [{ type: 'blocked-input' }, { type: 'blocked-input' }]);
});

test('boundary correction sends the key first and clears only the same settled helper', () => {
  const r = keyboardRenderer(), field = r.terminal.textarea;
  r.window.configure(12, 5000, 'auto', 'boundary');
  for (const [key, data] of [[' ', ' '], ['Backspace', '\x7f'], ['Enter', '\r']]) {
    field.value = '이전 입력';
    r.key(key, data);
    assert.equal(field.value, '이전 입력');
    assert.equal(r.messages.splice(0)[0].key, key === ' ' ? 'space' : key.toLowerCase());
    r.flushTimers();
    assert.equal(field.value, '');
  }
  // The IME can deliver a whole committed word plus its terminating space.
  field.value = '한글 ';
  r.emit('compositionstart'); r.emit('compositionend'); r.terminal.data(field.value);
  r.flushTimers(); assert.equal(field.value, ''); assert.equal(r.messages.pop().text, '한글 ');
  // An IME may ask to delete again when its local editor is already empty.
  const deletion = { inputType: 'deleteContentBackward', target: field, cancelable: true };
  assert.equal(r.emit('beforeinput', deletion), false);
  assert.equal(r.messages.pop().key, 'backspace');
  // Starting a new Korean syllable invalidates the delayed clear even before its value changes.
  field.value = '가'; r.key(' ', ' '); r.emit('compositionstart'); r.flushTimers();
  assert.equal(field.value, '가');
  assert.equal(r.emit('beforeinput', { ...deletion, isComposing: true }), true);
  r.emit('compositionend'); r.terminal.data('가'); r.flushTimers();
  r.key(' ', ' '); r.emit('beforeinput', { inputType: 'insertText' }); r.flushTimers();
  assert.equal(field.value, '가');
  r.key(' ', ' '); r.window.configure(12, 5000, 'auto', 'off'); r.flushTimers();
  assert.equal(field.value, '가');
});

test('edit correction narrows only a matching full-field emission for the current input event', () => {
  const r = keyboardRenderer(), field = r.terminal.textarea;
  const type = (value, inserted) => {
    field.value = value; field.selectionStart = field.selectionEnd = value.length;
    r.emit('input', { inputType: 'insertReplacementText', data: inserted, target: field });
  };
  for (const [mode, expected] of [['off', '기존b'], ['boundary', '기존b'], ['edit', 'b'], ['unknown', '기존b']]) {
    r.window.configure(12, 5000, 'auto', mode);
    type('기존b', 'b'); r.terminal.data('기존b');
    assert.deepEqual(r.messages.splice(0).map(m => m.text), [expected]);
    r.flushTimers();
  }
  r.window.configure(12, 5000, 'auto', 'edit');
  type('abcabc', 'abc'); r.terminal.data('abc'); // intentional repeat
  type('사과🍎', '🍎'); r.terminal.data('\x1b[0n'); r.terminal.data('사과🍎');
  assert.deepEqual(r.messages.splice(0).map(m => m.data ?? m.text), ['abc', '\x1b[0n', '🍎']);
  type('겹침b', 'b'); r.terminal.data('b'); r.terminal.data('겹침b');
  assert.deepEqual(r.messages.splice(0).map(m => m.text), ['b'], 'input and 229 can report the same edit');
  type('word', 'd'); r.flushTimers(); r.terminal.data('word');
  assert.equal(r.messages.pop().text, 'word', 'a later event must not reuse stale edit evidence');
  r.emit('compositionstart'); type('한글', '글'); r.emit('compositionend'); r.terminal.data('한글');
  assert.equal(r.messages.pop().text, '한글');
  type('abcd', 'd'); r.emit('paste'); r.terminal.data('abcd');
  assert.equal(r.messages.pop().data, 'abcd');
});

test('IME text with control characters is the user\'s and consumes its origin', () => {
  const r = keyboardRenderer();
  r.emit('input', { inputType: 'insertText', data: 'a\nb' });
  r.terminal.data('a\nb');
  // The origin is consumed: later data, even without ESC, is not marked by it.
  r.terminal.data('\x1b[0n'); r.terminal.data('x\ny');
  assert.deepEqual(r.messages, [
    { type: 'input', data: 'a\nb', user: true, pane: 'shell', target: null },
    { type: 'input', data: '\x1b[0n', pane: 'shell', target: null },
    { type: 'input', data: 'x\ny', pane: 'shell', target: null },
  ]);
  r.messages.length = 0;
  // Replies that arrive while an IME origin is pending stay replies and keep the origin.
  r.emit('compositionstart'); r.emit('input', { inputType: 'insertCompositionText', data: '한' });
  r.terminal.data('\x1b[?1;2c'); r.terminal.data('\x1b]11;rgb:1111/1515/1b1b\x1b\\'); r.terminal.data('\x1b[I');
  r.emit('compositionend'); r.terminal.data('한\r줄'); r.flushTimers();
  r.terminal.data('\x1b[3;5R');
  assert.deepEqual(r.messages.map(m => [m.type, m.data, m.user === true]), [
    ['input', '\x1b[?1;2c', false], ['input', '\x1b]11;rgb:1111/1515/1b1b\x1b\\', false], ['input', '\x1b[I', false],
    ['input', '한\r줄', true], ['input', '\x1b[3;5R', false],
  ]);
});


test('delayed IME commit retains the original target across pane or reconnect changes', () => {
  const r = keyboardRenderer();
  r.window.setLayout({ window: null, active: 'shell', inputTarget: 'generation-one', panes: [] });
  r.emit('compositionstart');
  r.emit('input', { inputType: 'insertCompositionText', data: '한' });
  r.window.setLayout({ window: null, active: 'shell', inputTarget: 'generation-two', panes: [] });
  r.emit('compositionend'); r.terminal.data('한');
  assert.equal(r.messages.length, 1);
  assert.equal(r.messages[0].target, 'generation-one', 'native validation must reject an old commit instead of retargeting it');
  r.key('c', 'c');
  assert.equal(r.messages[1].target, 'generation-two');
  r.emit('input', { inputType: 'insertText', data: 'null' }); r.terminal.data('null');
  assert.equal(r.messages[2].text, 'null');
  assert.equal(r.messages[2].target, 'generation-two');
  // An empty/canceled composition must not keep an old destination for later input.
  r.emit('compositionstart'); r.emit('compositionend');
  r.flushTimers();
  r.window.setLayout({ window: null, active: 'shell', inputTarget: 'generation-three', panes: [] });
  r.emit('input', { inputType: 'insertText', data: 'next' }); r.terminal.data('next');
  assert.equal(r.messages[3].target, 'generation-three');
});


test('size synchronization preserves keyboard input while discarding coordinate reports', () => {
  const r = keyboardRenderer();
  r.window.setPointerEnabled(false);
  r.key('ArrowLeft', '\x1b[D');
  r.emit('compositionstart'); r.emit('compositionend'); r.terminal.data('한글');
  r.emit('paste'); r.terminal.data('english paste');
  r.flushTimers();
  r.terminal.data('\x1b[<0;3;4M'); r.terminal.binary('\x1b[M !!');
  assert.equal(r.messages.length, 3);
  assert.equal(r.messages[0].key, 'left');
  assert.equal(r.messages[1].text, '한글');
  assert.equal(r.messages[2].data, 'english paste');
  r.window.setPointerEnabled(true);
  assert.equal(r.messages.length, 3, 'discarded pointer events are never replayed');
});


test('snapshot reset preserves cursor keys paste mode and composition until the replacement renders', () => {
  const r = cachedRenderer();
  r.terminal.modes = { applicationCursorKeysMode: true, bracketedPasteMode: true };
  r.event('compositionstart');
  r.window.beginSnapshot();
  r.terminal.modes = { applicationCursorKeysMode: false, bracketedPasteMode: false };
  r.window.sendShortcut('left', false, false, false);
  r.event('compositionend'); r.terminal.data('한글');
  assert.equal(r.messages[0].applicationCursor, true);
  assert.equal(r.messages[1].text, '한글');
  assert.equal(r.window.preparePaste('a\nb'), '\x1b[200~a\rb\x1b[201~');
  r.event('paste'); r.terminal.data('paste');
  assert.equal(r.messages[2].data, '\x1b[200~paste\x1b[201~');
  r.window.endSnapshot(42); r.render(); r.frame(); r.frame();
  r.window.sendShortcut('left', false, false, false);
  assert.equal(r.messages.at(-1).applicationCursor, false);
});

test('IME body drag moves the panel pixel for pixel with limits and no remote or history input', () => {
  const r = touchRenderer(), t = r.terminals[0];
  const geometry = (version, visibleHeight, imeVisible = true) => r.window.setViewport({ version, width: 807, logicalHeight: 480, visibleHeight, imeVisible });
  geometry(1, 240);
  assert.deepEqual(r.messages, [], 'pan keeps the previously measured remote grid');
  assert.equal(r.canvas.style.transform, 'translateY(-240px)');
  assert.equal(r.canvas.style.width, '807px');
  const bar = r.body.children[0], thumb = bar.children[0];
  assert.equal(bar.style.display, 'block'); assert.equal(thumb.style.height, '120px'); assert.equal(thumb.style.top, '120px');
  t.modes.mouseTrackingMode = 'vt200';
  r.pointer('pointerdown', 100, 100); r.pointer('pointermove', 100, 107);
  assert.equal(r.canvas.style.transform, 'translateY(-240px)');
  r.pointer('pointermove', 100, 140);
  assert.equal(r.canvas.style.transform, 'translateY(-200px)');
  assert.equal(thumb.style.top, '100px');
  t.data('\x1b[<64;1;1M'); t.binary('\x1b[M');
  r.pointer('pointermove', 100, 500); r.pointer('pointerup', 100, 500);
  assert.equal(r.canvas.style.transform, 'translateY(0px)');
  for (const type of ['mousedown', 'mouseup', 'click']) assert.equal(r.pointer(type, 100, 500).stopped, true);
  r.drag(400, -400);
  assert.equal(r.canvas.style.transform, 'translateY(-240px)');
  r.drag(100, 140); // leave panel away from bottom
  geometry(2, 480, false);
  assert.equal(r.canvas.style.transform, ''); assert.equal(bar.style.display, 'none');
  geometry(3, 240);
  assert.equal(r.canvas.style.transform, 'translateY(-240px)', 'reopening starts at the bottom');
  assert.deepEqual(t.scrolls, []); assert.deepEqual(t.wheels, []); assert.deepEqual(r.messages, []);
  geometry(4, 480, false); r.drag(100, 140);
  assert.equal(t.wheels.length, 2, 'closing IME restores existing TUI scrolling');
});

test('IME scrollbar scales thumb drag and discards cancellation target changes and pinch', () => {
  const r = touchRenderer();
  r.window.setViewport({ version: 1, width: 807, logicalHeight: 480, visibleHeight: 240, imeVisible: true });
  assert.deepEqual(r.messages, [], 'pan keeps the previously measured remote grid');
  const bar = r.body.children[0];
  const pointer = (type, y) => bar.dispatchEvent({ type, pointerId: 5, isPrimary: true, clientY: y });
  pointer('pointerdown', 160); pointer('pointermove', 110);
  assert.equal(r.canvas.style.transform, 'translateY(-140px)', '50px thumb travel moves 100px of panel');
  pointer('pointermove', -500); assert.equal(r.canvas.style.transform, 'translateY(0px)');
  pointer('pointercancel', -500); pointer('pointermove', 500);
  assert.equal(r.canvas.style.transform, 'translateY(0px)');
  pointer('pointerdown', 50); r.layout('replacement'); pointer('pointermove', 100);
  assert.equal(r.canvas.style.transform, 'translateY(0px)');
  pointer('pointerdown', 50); r.window.setFontGesture(true); pointer('pointermove', 100); r.window.setFontGesture(false);
  assert.equal(r.canvas.style.transform, 'translateY(0px)');
  r.pointer('pointerdown', 100, 100); r.pointer('pointermove', 180, 105);
  assert.equal(r.canvas.style.transform, 'translateY(0px)', 'horizontal gestures remain browser panning');
  assert.deepEqual(r.messages, []);
});

test('content-based scrollbar preserves manual offset as output grows and removes trailing blank range', () => {
  const r = touchRenderer(), t = r.terminals[0];
  t.buffer.active = normalBuffer(Array(18).fill('line')); t.render();
  r.window.setViewport({ version: 1, width: 807, logicalHeight: 480, visibleHeight: 240, imeVisible: true });
  const bar = r.body.children[0], thumb = bar.children[0];
  assert.equal(r.canvas.style.transform, 'translateY(-120px)');
  assert.equal(thumb.style.height, '160px');
  r.drag(100, 140);
  assert.equal(r.canvas.style.transform, 'translateY(-80px)');
  t.buffer.active = normalBuffer(Array(20).fill('line')); t.render();
  assert.equal(r.canvas.style.transform, 'translateY(-80px)', 'manual position survives output growth');
  t.buffer.active = normalBuffer(['prompt']); t.render();
  assert.equal(r.canvas.style.transform, '');
  assert.equal(bar.style.display, 'none');
  assert.equal(t.buffer.active.viewportY, 10);
  assert.deepEqual(r.messages, []);
});

test('native WebView waits for logical geometry before measuring its initial or transient bounds', () => {
  const r = imeRenderer({ nativeViewport: true });
  r.root.clientHeight = 240; r.observe(); r.window.refreshViewport();
  assert.deepEqual(r.messages, [], 'IME-sized DOM bounds cannot escape before native geometry arrives');
  r.window.setViewport({ version: 1, width: 1000, logicalHeight: 600, visibleHeight: 240, imeVisible: true });
  assert.deepEqual(r.messages.splice(0), [{ type: 'resize', columns: 100, rows: 30 }]);
  r.window.setViewport({ version: 2, width: 0, logicalHeight: 600, visibleHeight: 240, imeVisible: true });
  r.window.setViewport({ version: 2, width: 1000, logicalHeight: 100, visibleHeight: 240, imeVisible: true });
  r.observe();
  assert.deepEqual(r.messages, [], 'invalid bridge geometry leaves the current grid intact');
});
