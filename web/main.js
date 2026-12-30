// The thread of the page. It never waits, so that it can always start a worker for the program,
// which runs in web/worker.js. See src/sys/web.rs for the other side.
const $ = (id) => document.getElementById(id);
const view = $('view'), open = $('open'), folder = $('folder'), online = $('online');
const SETTINGS = 'runescape-cache-studio settings';

function problem(text) {
  $('problem').textContent = text;
  $('problem').hidden = false;
  $('start').hidden = false;
}
function broken(text) {
  console.error(text);
  open.disabled = online.disabled = true;
  open.textContent = 'Stopped';
  problem('Something went wrong and the program stopped. Reload the page to start again. ' + text.split('\n')[0]);
}

let module, memory, app, opened = false;
const picks = [];
const idle = [];

/** Gives work to a worker that has nothing to do, or to a new one. */
function work(message) {
  let w = idle.pop();
  if (!w) {
    w = new Worker('worker.js', { type: 'module' });
    w.onmessage = ({ data }) => hear(data, w);
    // It never began, for example because the site was updated meanwhile.
    w.onerror = (e) => broken(e.message || 'a part of the page could not be loaded');
  }
  w.postMessage({ module, memory, ...message });
}

function hear(m, from) {
  switch (m.what) {
    case 'thread': return work({ what: 'thread', work: m.work });
    case 'free': return idle.push(from);
    case 'died': console.error(m.text); return from.terminate();
    case 'broken': return broken(m.text);
    case 'memory': memory = m.memory; return;
    case 'ready': listen(); controllers(); open.disabled = false; open.textContent = 'Open your RuneScape folder (fast)'; online.disabled = false; archive('look'); return;
    case 'readers': { const files = picks.shift(); return m.readers.forEach((picked) => work({ what: 'reader', picked, files })); };
    case 'log': return console.log(m.text);
    case 'cursor': view.style.cursor = m.name; return;
    case 'settings':
      try { localStorage.setItem(SETTINGS, m.text); } catch { /* private windows may not keep anything */ }
      return;
    case 'copy': return void navigator.clipboard?.writeText(m.text).catch(() => {});
    case 'open': if (/^https?:/.test(m.url)) window.open(m.url, '_blank', 'noopener'); return;
    case 'full': return void (m.on ? document.documentElement.requestFullscreen?.() : document.fullscreenElement && document.exitFullscreen())?.catch?.(() => {});
    case 'lock': return void (m.on ? view.requestPointerLock?.() : document.exitPointerLock?.())?.catch?.(() => {});
    case 'sound': return void sound(m.player);
    case 'loud': loud = m.on; return hush();
    case 'folder': return folder.click();
    case 'save': {
      const a = document.createElement('a');
      a.href = URL.createObjectURL(new Blob([m.data]));
      a.download = m.name;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 60000);
    }
  }
}

folder.onchange = () => {
  // Only the folder itself, not what is below it.
  const all = [...folder.files].filter((f) => (f.webkitRelativePath.match(/\//g) ?? []).length <= 1 && /^js5-\d+\.jcache$/.test(f.name));
  const name = folder.files[0]?.webkitRelativePath.split('/')[0] || 'RuneScape';
  folder.value = '';
  if (!all.length) return (opened ? alert : problem)(`There are no js5-*.jcache files in "${name}". Please choose the folder that has them.`);
  use(name, all);
};
function use(name, all) {
  picks.push(all);
  opened = true;
  $('problem').hidden = true;
  $('start').hidden = true;
  view.focus();
  app.postMessage({ what: 'picked', name, names: all.map((f) => f.name), sizes: all.map((f) => f.size) });
}
open.onclick = () => folder.click();

// ---------------------------------------------------------------- the archive

// A whole cache of the OpenRS2 Archive, kept by the browser. See web/archive.js.
const KEEP = 'Download the OpenRS2 cache (slow)';
let have = null, loading = null;
function archive(what) {
  const w = new Worker('archive.js', { type: 'module' });
  w.onmessage = ({ data }) => heard(data, w);
  w.onerror = (e) => { w.terminate(); finish(); problem(e.message || 'a part of the page could not be loaded'); };
  w.postMessage(what);
  return w;
}
const stay = (e) => e.preventDefault();
function finish() {
  loading = null;
  $('loading').hidden = true;
  $('buttons').hidden = false;
  removeEventListener('beforeunload', stay);
}
function show(saved) {
  have = saved;
  online.textContent = saved ? `Open the downloaded cache of ${saved.date} (fast)` : KEEP;
  $('again').hidden = true;
  $('wipe').hidden = !saved;
}
function heard(m, from) {
  switch (m.what) {
    case 'saved': return show(m.saved);
    case 'newer': $('again').textContent = `Download the newer one of ${m.date} instead (slow)`; $('again').hidden = false; return;
    case 'progress': {
      const now = performance.now(), l = loading;
      if (!l) return;
      l.seen.push([now, m.done]);
      if (l.seen.length > 60) l.seen.shift();
      const [t, d] = l.seen[0], speed = ((m.done - d) / (now - t)) * 1000;
      $('bar').value = m.done / m.size;
      const left = speed > 0 ? Math.ceil((m.size - m.done) / speed / 60) : 0;
      $('far').textContent = `${(m.done / 1e9).toFixed(1)} of ${(m.size / 1e9).toFixed(1)} GB` + (speed > 0 ? `, ${(speed / 1e6).toFixed(1)} MB/s, about ${left > 90 ? (left / 60).toFixed(1) + ' hours' : left + ' min'} left` : '');
      return;
    }
    case 'done': from.terminate(); finish(); archive('look'); return void archive('open');
    case 'failed': from.terminate(); finish(); archive('tidy'); return problem(`The download stopped: ${m.text.replace(/\.$/, '')}.`);
    case 'problem': from.terminate(); return problem(`The downloaded cache: ${m.text}.`);
    case 'files':
      from.terminate();
      // Held for as long as this page is open, so that no other tab removes the files.
      navigator.locks.request('openrs2', { mode: 'shared' }, () => new Promise(() => {}));
      return use(m.name, m.files);
  }
}
async function fetchAll() {
  $('problem').hidden = true;
  $('buttons').hidden = true;
  $('loading').hidden = false;
  $('bar').removeAttribute('value');
  $('far').textContent = 'Starting...';
  addEventListener('beforeunload', stay);
  const mine = (loading = { seen: [] });
  // Otherwise some browsers allow less room, or throw it away when the disk gets full.
  await navigator.storage?.persist?.().catch(() => {});
  if (loading === mine) mine.worker = archive('download');
}
online.onclick = () => (have ? void archive('open') : fetchAll());
$('again').onclick = fetchAll;
$('wipe').onclick = () => { if (confirm('Delete the downloaded cache? Getting it back means the whole download again.')) archive('wipe'); };
$('stop').onclick = () => { loading?.worker?.terminate(); finish(); archive('tidy'); };

// ---------------------------------------------------------- mouse and keyboard

const bits = (e) => (e.altKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.shiftKey ? 4 : 0) | (e.metaKey ? 8 : 0);
const send = (what, a = 0, b = 0, number = 0, mods = 0, text = '') => app.postMessage({ what: 'event', args: [what, a, b, number, mods, text] });
const size = () => {
  const s = devicePixelRatio || 1;
  return [Math.round(innerWidth * s), Math.round(innerHeight * s), s, !!document.fullscreenElement];
};

function listen() {
  const resized = () => app.postMessage({ what: 'size', size: size() });
  resized();
  addEventListener('resize', resized);
  document.addEventListener('fullscreenchange', resized);
  // Pointer events tell only about the first button that goes down and the last one that goes up.
  let held = 0;
  const buttons = (e, now) => {
    [[1, 0], [4, 1], [2, 2], [8, 3], [16, 4]].forEach(([bit, number]) => {
      if ((held ^ now) & bit) send(now & bit ? 'down' : 'up', e.clientX, e.clientY, number, bits(e));
    });
    held = now;
  };
  view.addEventListener('pointermove', (e) => {
    buttons(e, e.buttons);
    if (document.pointerLockElement !== view) send('move', e.clientX, e.clientY, 0, bits(e));
    if (e.movementX || e.movementY) send('motion', e.movementX, e.movementY, 0, bits(e));
  });
  view.addEventListener('pointerdown', (e) => {
    view.focus();
    view.setPointerCapture(e.pointerId);
    buttons(e, e.buttons);
    e.preventDefault();
  });
  view.addEventListener('pointerup', (e) => buttons(e, e.buttons));
  view.addEventListener('pointercancel', (e) => buttons(e, 0));
  view.addEventListener('pointerleave', () => send('leave'));
  view.addEventListener('contextmenu', (e) => e.preventDefault());
  view.addEventListener('wheel', (e) => {
    send('wheel', e.deltaX, e.deltaY, e.deltaMode, bits(e));
    e.preventDefault();
  }, { passive: false });
  addEventListener('focus', () => send('focus', 0, 0, 1));
  addEventListener('blur', () => send('focus', 0, 0, 0));
  view.addEventListener('keydown', (e) => {
    const command = e.ctrlKey || e.metaKey, k = e.key.toLowerCase();
    // Those come as events of their own, and these belong to the browser.
    if (command && 'cxv'.includes(k)) return;
    if (/^F(5|12)$/.test(e.key) || (command && ['r', 't', 'w', 'n', 'l', '+', '-', '=', '0'].includes(k)) || (command && e.shiftKey && k === 'i')) return;
    send('key', 0, 0, e.repeat ? 1 : 0, bits(e), e.key + '\n' + e.code);
    if ([...e.key].length === 1 && !command) send('text', 0, 0, 0, bits(e), e.key);
    e.preventDefault();
  });
  view.addEventListener('keyup', (e) => send('release', 0, 0, 0, bits(e), e.key + '\n' + e.code));
  document.addEventListener('copy', (e) => { send('copy'); e.preventDefault(); });
  document.addEventListener('cut', (e) => { send('cut'); e.preventDefault(); });
  document.addEventListener('paste', (e) => {
    const t = e.clipboardData?.getData('text');
    if (t) send('paste', 0, 0, 0, 0, t);
    e.preventDefault();
  });
}

// ----------------------------------------------------------------- controllers

/** Sticks, triggers and buttons (as bits) in the browser's standard order. */
function read(p) {
  const sony = /054c|playstation|dualsense|dualshock/i.test(p.id);
  let b = p.buttons.map((x) => x.pressed), a = p.axes, pull = [6, 7].map((i) => p.buttons[i]?.value ?? 0);
  if (p.mapping !== 'standard' && sony && a.length >= 8) {
    // As Linux gives them, when the browser does not know this controller.
    pull = [(a[2] + 1) / 2, (a[5] + 1) / 2];
    b = [0, 1, 3, 2, 4, 5, 6, 7, 8, 9, 11, 12].map((i) => b[i]).concat(a[7] < -0.5, a[7] > 0.5, a[6] < -0.5, a[6] > 0.5);
    a = [a[0], a[1], a[3], a[4]];
  }
  const held = b.slice(0, 16).reduce((n, on, i) => n | (on ? 1 << i : 0), 0);
  // Tiny changes while nobody touches it are not worth a new picture.
  return { sony, held, axes: [0, 1, 2, 3].map((i) => a[i] ?? 0).concat(pull).map((v) => Math.round(v * 100) / 100) };
}
const pads = new Map();
let current = null, polling = false;
function poll() {
  const all = [...navigator.getGamepads()].filter((p) => p?.connected);
  if (current !== null && !all.some((p) => p.index === current)) {
    // Gone while a stick was held: nothing goes on moving.
    app.postMessage({ what: 'pad', axes: [0, 0, 0, 0, 0, 0], held: 0, pressed: 0, sony: false });
    pads.delete(current);
    current = null;
  }
  for (const p of all) {
    const now = read(p), was = pads.get(p.index) ?? { held: 0, axes: [] };
    pads.set(p.index, now);
    const pressed = now.held & ~was.held;
    // The one used last counts.
    if (pressed || now.axes.some((v, i) => Math.abs(v) > 0.5 && Math.abs(was.axes[i] ?? 0) <= 0.5)) current = p.index;
    if (p.index === current && (now.held !== was.held || now.axes.some((v, i) => v !== was.axes[i]))) app.postMessage({ what: 'pad', pressed, ...now });
  }
  polling = all.length > 0;
  if (polling) requestAnimationFrame(poll);
}
function controllers() {
  // Browsers show a controller only after one of its buttons was pressed on this page.
  const begin = () => { if (!polling) { polling = true; poll(); } };
  addEventListener('gamepadconnected', begin);
  if (navigator.getGamepads) begin();
}

// ----------------------------------------------------------------------- sound

let speaker = null, loud = false;
const output = () => (speaker ??= new AudioContext());
/** Rests while nothing plays. */
const hush = () => void (loud ? speaker?.resume() : speaker?.suspend())?.catch(() => {});
/** Makes an output, and has a worker fill it for this player. */
async function sound(player) {
  let made = null;
  try {
    made = output();
    await made.audioWorklet.addModule('sound.js');
    // Two counters and a third of a second or so, in stereo.
    const ring = new SharedArrayBuffer(8 + 16384 * 2 * 4);
    const node = new AudioWorkletNode(made, 'ring', { numberOfInputs: 0, outputChannelCount: [2], processorOptions: { ring } });
    node.connect(made.destination);
    work({ what: 'sound', player, ring, rate: made.sampleRate });
  } catch (e) {
    console.error(e);
    made?.close().catch(() => {});
    speaker = null;
    app.postMessage({ what: 'mute', player });
  }
}
// Some browsers allow sound only from within a click or a key, and remember that for an output
// that began there. The program asks a moment too late for them, so it is made ahead.
for (const what of ['pointerup', 'keydown']) addEventListener(what, () => {
  if (!opened || speaker && (!loud || speaker.state === 'running')) return;
  try {
    output().resume().then(hush, () => {});
  } catch { /* told when something shall be played */ }
}, true);

// ---------------------------------------------------------------------- start

async function start() {
  if (!self.crossOriginIsolated) return problem('This page was served without the headers that threads need (see web/_headers).');
  if (!view.transferControlToOffscreen) return problem('This browser is too old for this page. Please use a current one.');
  module = await WebAssembly.compileStreaming(fetch('studio_bg.wasm'));
  app = new Worker('worker.js', { type: 'module' });
  app.onmessage = ({ data }) => hear(data, app);
  app.onerror = (e) => broken(e.message || 'the program could not be loaded');
  let settings = null;
  try { settings = localStorage.getItem(SETTINGS); } catch { /* as above */ }
  const canvas = view.transferControlToOffscreen();
  app.postMessage({ what: 'app', module, canvas, settings, cores: navigator.hardwareConcurrency || 4, size: size() }, [canvas]);
}
start().catch((e) => broken(String(e?.stack ?? e)));
