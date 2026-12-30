// Runs where the browser makes sound, which must never wait. It plays what the program has put
// into a ring of shared memory. See `sound_run` in src/sys/web.rs for the other side.
registerProcessor('ring', class extends AudioWorkletProcessor {
  constructor({ processorOptions: { ring } }) {
    super();
    // Frames written and read so far, then the frames, left and right in turn.
    this.count = new Int32Array(ring, 0, 2);
    this.data = new Float32Array(ring, 8);
    this.room = this.data.length / 2;
  }
  process(_, [out]) {
    const { count, data, room } = this;
    const [left, right = left] = out, at = Atomics.load(count, 1);
    // What is missing stays silent.
    const n = Math.min(left.length, (Atomics.load(count, 0) - at) | 0);
    for (let i = 0; i < n; i++) {
      const k = (((at + i) >>> 0) % room) * 2;
      left[i] = data[k];
      right[i] = data[k + 1];
    }
    Atomics.store(count, 1, (at + n) | 0);
    return true;
  }
});
