// WebAudio output for mandrake-web.
//
// The game (mandrake-client's wasm build) owns the mixer (mandrake_audio::SharedAudio) and renders interleaved stereo
// f32 frames with `mix_audio`. This module pumps those frames into an `AudioContext`:
//   * AudioWorklet (preferred): the worklet only plays a ring of frames the main thread posts.
//   * ScriptProcessorNode (fallback): the callback calls `mix_audio` directly.
// Browsers keep an AudioContext suspended until a user gesture, so `M2WebAudio.attach` hooks the
// first pointer/key/touch event and resumes the context. No audio is generated here; every
// sample comes from the game's mixer.
//
// Usage (scripts/web/client.js):
//   const audio = await M2WebAudio.attach(game, { workletUrl: "./mandrake-audio-worklet.js" });

const CHUNK_FRAMES = 512;
const TARGET_AHEAD_FRAMES = 2560; // ~53 ms at 48 kHz of audio queued in the worklet
const PUMP_INTERVAL_MS = 20;
const MAX_FREE_BLOCKS = 16;

export class M2WebAudio {
  constructor(client, context, mode) {
    this.client = client;
    this.context = context;
    this.mode = mode; // "worklet" | "script-processor"
    this.node = null;
    this.timer = null;
    this.queuedFrames = 0;
    this.freeBlocks = [];
    this.removeUnlock = null;
    this.unlocked = context.state === "running";
  }

  /** Create the context, route the mixer into it and install the user-gesture unlock. */
  static async attach(client, options = {}) {
    const Ctx = window.AudioContext || window.webkitAudioContext;
    if (!Ctx) throw new Error("WebAudio is not supported in this browser");
    const context = new Ctx({ latencyHint: "interactive" });
    client.set_audio_sample_rate(context.sampleRate);

    let audio;
    if (context.audioWorklet && options.workletUrl) {
      try {
        await context.audioWorklet.addModule(options.workletUrl);
        audio = new M2WebAudio(client, context, "worklet");
        audio.startWorklet();
      } catch (e) {
        console.warn("AudioWorklet unavailable, using ScriptProcessor:", e);
      }
    }
    if (!audio) {
      audio = new M2WebAudio(client, context, "script-processor");
      audio.startScriptProcessor();
    }
    audio.installUnlock(options.unlockTarget || window);
    return audio;
  }

  startWorklet() {
    const node = new AudioWorkletNode(this.context, "m2-mixer-output", {
      numberOfInputs: 0,
      numberOfOutputs: 1,
      outputChannelCount: [2],
    });
    const chunkBytes = CHUNK_FRAMES * 2 * Float32Array.BYTES_PER_ELEMENT;
    node.port.onmessage = (ev) => {
      const data = ev.data;
      if (data instanceof Float32Array) {
        this.queuedFrames = Math.max(0, this.queuedFrames - (data.length >>> 1));
        if (data.byteLength === chunkBytes && this.freeBlocks.length < MAX_FREE_BLOCKS) {
          this.freeBlocks.push(data);
        }
      } else if (data && typeof data.consumed === "number") {
        this.queuedFrames = Math.max(0, this.queuedFrames - data.consumed);
      }
    };
    node.connect(this.context.destination);
    this.node = node;
    this.timer = setInterval(() => this.pump(), PUMP_INTERVAL_MS);
  }

  pump() {
    if (!this.node || this.context.state !== "running") return;
    const samples = CHUNK_FRAMES * 2;
    while (this.queuedFrames < TARGET_AHEAD_FRAMES) {
      let block = this.freeBlocks.pop();
      if (!block || block.byteLength === 0 || block.length !== samples) {
        block = new Float32Array(samples);
      }
      this.client.mix_audio(block);
      this.node.port.postMessage(block, [block.buffer]);
      this.queuedFrames += CHUNK_FRAMES;
    }
  }

  startScriptProcessor() {
    const node = this.context.createScriptProcessor(1024, 0, 2);
    let mix = new Float32Array(1024 * 2);
    node.onaudioprocess = (ev) => {
      const out = ev.outputBuffer;
      const frames = out.length;
      if (mix.length < frames * 2) mix = new Float32Array(frames * 2);
      const view = mix.subarray(0, frames * 2);
      this.client.mix_audio(view);
      const l = out.getChannelData(0);
      const r = out.getChannelData(1);
      for (let i = 0; i < frames; i++) {
        l[i] = view[2 * i];
        r[i] = view[2 * i + 1];
      }
    };
    node.connect(this.context.destination);
    this.node = node;
  }

  /** Resume the (autoplay-suspended) context on the first user gesture. */
  installUnlock(target) {
    const events = ["pointerdown", "keydown", "touchend", "click"];
    const remove = () => {
      for (const ev of events) target.removeEventListener(ev, unlock, true);
      this.removeUnlock = null;
    };
    const unlock = async () => {
      try {
        await this.context.resume();
      } catch (e) {
        console.warn("AudioContext resume failed:", e);
        return;
      }
      if (this.context.state === "running") {
        this.unlocked = true;
        remove();
      }
    };
    this.removeUnlock = remove;
    for (const ev of events) target.addEventListener(ev, unlock, true);
    if (this.unlocked) unlock();
  }

  close() {
    if (this.removeUnlock) this.removeUnlock();
    if (this.timer) {
      clearInterval(this.timer);
      this.timer = null;
    }
    if (this.node) {
      if (this.node.port) this.node.port.onmessage = null;
      this.node.disconnect();
      this.node = null;
    }
    this.freeBlocks.length = 0;
    this.queuedFrames = 0;
    return this.context.close();
  }
}
