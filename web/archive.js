// Downloads a whole cache of the OpenRS2 Archive into the storage of the browser, in a worker of its
// own. There each index becomes NUMBER.pack, its files one after the other as they came, and
// NUMBER.list, with 16 bytes for each: number and length (u32), place (f64). Read by `Packs` in
// src/sys/web.rs.
const ARCHIVE = 'https://archive.openrs2.org/caches';
// The same textures as 52 in other formats. The program can still ask for single ones.
const LEAVE = new Set([53, 54, 55]);
const KEPT = 0.65;
const STATE = 'state.json';
const tell = (what, more) => self.postMessage({ what, ...more });
const gb = (n) => (n / 1e9).toFixed(1) + ' GB';

const home = async (create) => (await navigator.storage.getDirectory()).getDirectoryHandle('openrs2', { create });
const wipe = async () => (await navigator.storage.getDirectory()).removeEntry('openrs2', { recursive: true }).catch((e) => { if (e.name !== 'NotFoundError') throw e; });

/** The newest complete English cache of the live game. */
async function newest() {
  const r = await fetch(ARCHIVE + '.json');
  if (!r.ok) throw new Error(`the OpenRS2 Archive answered with ${r.status}`);
  const whole = (c) => c.groups > 0 && c.valid_groups === c.groups && c.valid_indexes === c.indexes;
  const all = (await r.json()).filter((c) => c.scope === 'runescape' && c.game === 'runescape' && c.environment === 'live' && c.language === 'en' && c.timestamp && whole(c));
  if (!all.length) throw new Error('the OpenRS2 Archive has no complete cache');
  const c = all.reduce((a, b) => (a.timestamp > b.timestamp ? a : b));
  return { id: c.id, size: c.size, date: new Date(c.timestamp).toLocaleDateString('en-GB', { day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' }) };
}

/** What is here in full, or null. */
async function saved() {
  try {
    return JSON.parse(await (await (await home(false)).getFileHandle(STATE)).getFile().then((f) => f.text()));
  } catch {
    return null;
  }
}

class Pack {
  static async make(dir, index) {
    const p = new Pack();
    Object.assign(p, { dir, index, list: [], at: 0, buffer: new Uint8Array(4 << 20), used: 0 });
    p.file = await (await dir.getFileHandle(index + '.pack', { create: true })).createSyncAccessHandle();
    p.file.truncate(0);
    return p;
  }
  begin(id, length) {
    this.list.push([id, length, this.at + this.used]);
  }
  add(part) {
    while (part.length) {
      const n = Math.min(part.length, this.buffer.length - this.used);
      this.buffer.set(part.subarray(0, n), this.used);
      this.used += n;
      part = part.subarray(n);
      if (this.used === this.buffer.length) this.flush();
    }
  }
  flush() {
    if (this.file.write(this.buffer.subarray(0, this.used), { at: this.at }) !== this.used) throw new Error('the browser has no more room');
    this.at += this.used;
    this.used = 0;
  }
  async end() {
    this.flush();
    this.file.flush();
    this.file.close();
    const d = new DataView(new ArrayBuffer(this.list.length * 16));
    this.list.forEach(([id, length, at], i) => {
      d.setUint32(i * 16, id, true);
      d.setUint32(i * 16 + 4, length, true);
      d.setFloat64(i * 16 + 8, at, true);
    });
    const f = await (await this.dir.getFileHandle(this.index + '.list', { create: true })).createSyncAccessHandle();
    f.truncate(0);
    f.write(new Uint8Array(d.buffer), { at: 0 });
    f.flush();
    f.close();
  }
}

/** Fails when that much more cannot be stored. Browsers may tell a made-up limit (Brave does), so
 * this really asks for a file of that size, which takes no time and no space on the disk. */
async function room(size) {
  const root = await navigator.storage.getDirectory();
  const f = await (await root.getFileHandle('room', { create: true })).createSyncAccessHandle();
  try {
    f.truncate(size);
  } catch {
    const old = await saved();
    throw new Error(`the browser has no room for ${gb(size)}. ` + (old ? 'Delete the older cache first' : 'Free some space on the disk, leave private browsing, or open your RuneScape folder instead'));
  } finally {
    f.close();
    await root.removeEntry('room');
  }
}

async function download() {
  const c = await newest();
  await room(c.size * KEPT);
  const r = await fetch(`${ARCHIVE}/runescape/${c.id}/flat-file.tar.gz`, { cache: 'no-store' });
  if (!r.ok) throw new Error(`the OpenRS2 Archive answered with ${r.status}`);
  await wipe();
  const dir = await home(true);
  const from = r.body.pipeThrough(new DecompressionStream('gzip')).getReader();
  const packs = new Map(), head = new Uint8Array(512), text = new TextDecoder();
  // Of a tar: what is known of the next header, what is left of a file, and what fills up its last block.
  let known = 0, left = 0, fill = 0, to = null, whole = false, done = 0, files = 0, told = 0;
  for (;;) {
    const { value, done: end } = await from.read();
    if (end) break;
    for (let p = 0; p < value.length && !whole;) {
      if (left || fill) {
        const n = Math.min(left || fill, value.length - p);
        if (left) {
          to?.add(value.subarray(p, p + n));
          left -= n;
          done += n;
        } else fill -= n;
        p += n;
        continue;
      }
      const n = Math.min(512 - known, value.length - p);
      head.set(value.subarray(p, p + n), known);
      known += n;
      p += n;
      if (known < 512) continue;
      known = 0;
      if (!head[0]) { whole = true; break; }
      left = parseInt(text.decode(head.subarray(124, 136)).replace(/\0.*$/, '').trim() || '0', 8);
      if (!Number.isFinite(left)) throw new Error('the download cannot be read');
      fill = (512 - (left % 512)) % 512;
      const m = text.decode(head.subarray(0, 100)).match(/(?:^|\/)(\d+)\/(\d+)\.dat\0*$/);
      to = null;
      if (!m || LEAVE.has(+m[1])) continue;
      if (!packs.has(m[1])) packs.set(m[1], await Pack.make(dir, m[1]));
      to = packs.get(m[1]);
      to.begin(+m[2], left);
      files++;
    }
    const now = performance.now();
    if (now - told > 500) {
      told = now;
      tell('progress', { done, size: c.size });
    }
  }
  if (!whole || !files) throw new Error('the download ended too early');
  for (const p of packs.values()) await p.end();
  const f = await (await dir.getFileHandle(STATE, { create: true })).createSyncAccessHandle();
  f.truncate(0);
  f.write(new TextEncoder().encode(JSON.stringify(c)), { at: 0 });
  f.close();
  tell('done');
}

async function open() {
  const s = await saved(), dir = await home(false), files = [];
  if (!s) throw new Error('it is not complete');
  for await (const [name, h] of dir.entries()) if (/^\d+\.(pack|list)$/.test(name)) files.push(await h.getFile());
  tell('files', { files, name: `OpenRS2 Archive, ${s.date}` });
}

/** Not while another tab uses what is stored. */
async function alone(f) {
  // A worker that was just ended may hold it a moment longer.
  for (let i = 0; ; i++) {
    const r = await navigator.locks.request('openrs2', { ifAvailable: true }, async (l) => l && [await f()]);
    if (r) return r[0];
    if (i === 10) throw new Error('another tab is using it. Close that one first');
    await new Promise((ok) => setTimeout(ok, 200));
  }
}
self.onmessage = async ({ data: what }) => {
  try {
    if (what === 'look') {
      const s = await saved();
      tell('saved', { saved: s });
      const n = s && (await newest().catch(() => null));
      if (n && n.id !== s.id) tell('newer', { date: n.date });
    } else if (what === 'open') await open();
    else if (what === 'wipe') {
      await alone(wipe);
      tell('saved', { saved: null });
    } else if (what === 'tidy') {
      // What is left of a download that did not end. A cache that is complete stays.
      if (!(await saved())) await alone(wipe);
      tell('saved', { saved: await saved() });
    } else if (what === 'download') {
      try {
        await alone(download);
      } catch (e) {
        // Files that are still open cannot be removed; the page asks again with a new worker.
        tell('failed', { text: e.name === 'QuotaExceededError' ? 'the browser has no more room' : e.message });
      }
    }
  } catch (e) {
    tell('problem', { text: e.message });
  }
};
