// What every worker runs: the one with the window, those that read files, and all threads.
import init, * as studio from './studio.js';

// Firefox leaves the message out of the stack.
const told = (e) => (e?.stack && !e.stack.includes(e.message) ? `${e}\n${e.stack}` : String(e?.stack ?? e));
let ready;
const started = (m) => (ready ??= init({ module_or_path: m.module, memory: m.memory, thread_stack_size: 4 << 20 }).catch((e) => {
  // Its work would never be done, and others would wait for it forever.
  self.postMessage({ what: 'broken', text: 'a part of the page could not be loaded: ' + e });
  throw e;
}));
self.onmessage = async ({ data: m }) => {
  try {
    if (m.what === 'app') {
      const wasm = await init({ module_or_path: m.module });
      // Everybody else works in the same memory.
      self.postMessage({ what: 'memory', memory: wasm.memory });
      studio.app_start(m.canvas, m.settings ?? undefined, m.cores);
      studio.app_size(...m.size);
      const draw = () => {
        try {
          studio.app_frame();
        } catch (e) {
          self.postMessage({ what: 'broken', text: told(e) });
          return;
        }
        requestAnimationFrame(draw);
      };
      requestAnimationFrame(draw);
      self.postMessage({ what: 'ready' });
    } else if (m.what === 'thread' || m.what === 'reader' || m.what === 'sound') {
      await started(m);
      if (m.what === 'thread') studio.thread_run(m.work);
      else if (m.what === 'sound') studio.sound_run(m.player, m.ring, m.rate);
      else studio.reader_run(m.picked, m.files);
      self.postMessage({ what: 'free' });
    } else if (m.what === 'event') studio.app_event(...m.args);
    else if (m.what === 'pad') studio.app_pad(m.axes, m.held, m.pressed, m.sony);
    else if (m.what === 'mute') studio.app_mute(m.player);
    else if (m.what === 'size') studio.app_size(...m.size);
    else if (m.what === 'picked') self.postMessage({ what: 'readers', readers: [...studio.app_picked(m.name, m.names, m.sizes)] });
  } catch (e) {
    self.postMessage({ what: ['thread', 'reader', 'sound'].includes(m.what) ? 'died' : 'broken', text: told(e) });
  }
};
