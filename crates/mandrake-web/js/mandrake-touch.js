// Touch, Apple Pencil and on-screen keyboard controls for phones and tablets.
//
// Fingers:  one finger selects (tap, or drag a band) as the left mouse button does (right with
//           `Ord`); with units selected a drag from the ground is a gesture (move there, facing the
//           way it went) unless it closes into a lasso. Two fingers are the camera: with the
//           game's touch camera they hold the ground, and on lifting it orbits to face the way it
//           went (a camera and arrow show which way while they are down); without it, a joystick.
//           Zoom is on buttons, never a pinch. A three-finger tap clears the selection.
// Pencil:   the left mouse button, precisely, with hover moving the cursor. While it touches the
//           screen and briefly after, finger touches are ignored, so a resting palm does nothing.
// Buttons:  full screen (where the browser allows it and the page is not already an app), a thumb
//           stick that pans the camera, zoom, Shift and Ctrl (each: a tap holds it for the
//           next click; held, it is down while the button is), unit commands (scatter among them),
//           Detach (with the teammates to give the units to as big buttons, when the game asks)
//           and formations, Follow (the camera keeps the units
//           selected then where they are on the screen; a camera drag moves where), preset groups
//           1-5 (tap recalls, double tap recalls and centres the camera, hold saves), a keyboard
//           button that brings up the system keyboard, and Whisper and Yell, which start a chat
//           message and bring it up.
// A second finger tap soon after one, near it, is put where the first was, so the game sees a
// double click (Myth's few pixels of slack are too few for a finger).
//
// Keys the overlay presses for the game carry no text (`key: 'Unidentified'`), so they work the
// game's controls by their physical code but never type into a text field.

const control = (code, key = 'Unidentified', location = 0) => ({ code, key, location });

export const PAN_KEYS = {
  forward: control('KeyW'),
  backward: control('KeyS'),
  left: control('KeyZ'),
  right: control('KeyX'),
  turnLeft: control('KeyA'),
  turnRight: control('KeyD'),
  orbitLeft: control('KeyQ'),
  orbitRight: control('KeyE'),
};

export const ACTION_KEYS = {
  orbitLeft: control('KeyQ'),
  orbitRight: control('KeyE'),
  special: control('KeyT'),
  attackGround: control('ControlLeft', 'Control', 1),
  center: control('KeyH'),
  scatter: control('KeyB'),
  detach: control('Backslash'),
  chat: control('KeyY'),
  stop: control('Space'),
  guard: control('KeyG'),
  shift: control('ShiftLeft', 'Shift', 1),
  clearSelection: control('Backquote'),
  scores: control('F7'),
  presetModifier: control('AltLeft', 'Alt', 1),
};

export const PRESET_COUNT = 5;
// Myth II's formations, on the number keys without the preset modifier: 1 is the first, 0 the
// tenth.
export const FORMATIONS = [
  'Short Line', 'Long Line', 'Loose Line', 'Staggered Line', 'Box',
  'Rabble', 'Shallow Encirclement', 'Deep Encirclement', 'Vanguard', 'Circle',
];
export const presetKey = (n) => control(`Digit${n % 10}`);

// A finger is held back this long before it becomes a mouse press: long enough for a second
// finger to arrive (a camera gesture, not a click), or for the Pencil to show it was a palm.
const TAP_DEFER_MS = 110;
const TAP_SLOP_PX = 10;
const JOYSTICK_DEADZONE_PX = 22;
const PINCH_DEADZONE_PX = 18;
const PINCH_STEP_PX = 24;
const TRIPLE_TAP_MS = 600;
// A tap this soon after a tap's release, this near it, is the second click of a double click.
// Myth takes a double click within 9 ticks (300 ms) of the first press, so the second press goes
// to the game as the finger touches, not as it lifts.
const DOUBLE_TAP_MS = 320;
const DOUBLE_TAP_SLOP_PX = 28;
const TRIPLE_SLOP_PX = 30;
const PEN_PALM_MS = 450;
// The game reads the preset modifier and the number once a tick (30 a second): each is held
// long enough to be seen.
const PRESET_STEP_MS = 80;
const PRESET_SAVE_MS = 600;
// A tap on the scores button toggles them (Shift+F7); held longer, they show while it is held.
const SCORES_TAP_MS = 250;
// A second tap on a preset button this soon after the first also centres the camera on it.
const PRESET_DOUBLE_MS = 400;
// A held zoom button turns the wheel a notch this often.
const ZOOM_REPEAT_MS = 110;
// Ctrl let go sooner than this was a tap (attack ground with the next click); later, a hold.
const CTRL_TAP_MS = 300;
// A drag is a lasso when it comes back near its start, around a shape of at least this size.
const LASSO_MIN_SIZE_PX = 50;
// ...and its end is within this share of its size of its start (or LASSO_GAP_PX), having gone at
// least LASSO_LENGTH times its size.
const LASSO_GAP = 0.55;
const LASSO_GAP_PX = 60;
const LASSO_LENGTH = 1.6;
// The thumb stick: its knob goes this far from the middle; less than STICK_DEADZONE of that pans
// nothing.
const STICK_RADIUS_PX = 42;
const STICK_DEADZONE = 0.12;
const LASSO_POINT_STEP_PX = 6;
const LASSO_MAX_POINTS = 240;

export function parseTouchEnabled(search, isCoarse) {
  const params = new URLSearchParams(search ?? '');
  if (params.has('touch')) {
    const v = params.get('touch');
    if (v === '1' || v === 'true') return true;
    if (v === '0' || v === 'false') return false;
  }
  return Boolean(isCoarse);
}

/// How a sideways two-finger drag rotates the camera: `turn` (in place, A/D), `orbit` (around a
/// point ahead, Q/E) or `none` (strafe only). `?twofinger=` on the page's URL chooses it.
export function parseTwoFingerTurn(search) {
  const v = new URLSearchParams(search ?? '').get('twofinger');
  return v === 'orbit' || v === 'none' ? v : 'turn';
}

/// The finger gestures as mouse, key and wheel actions; pure, so it can be tested without a page.
/// `now` is a millisecond clock; `poll(now)` is called at `nextDeadline()`.
export function createGestureController(options = {}) {
  const tapDefer = options.tapDefer ?? TAP_DEFER_MS;
  const tapSlop = options.tapSlop ?? TAP_SLOP_PX;
  const deadzone = options.joystickDeadzone ?? JOYSTICK_DEADZONE_PX;
  const pinchDeadzone = options.pinchDeadzone ?? PINCH_DEADZONE_PX;
  const pinchStep = options.pinchStep ?? PINCH_STEP_PX;
  const turn = options.turn === 'orbit' || options.turn === 'none' ? options.turn : 'turn';
  // With the game's touch camera the fingers hold the ground (camera actions); without it they
  // are a joystick on the movement keys.
  const engineCamera = Boolean(options.engineCamera);

  let mode = options.mode === 'ord' ? 'ord' : 'sel';
  // idle | pending (one finger, nothing sent yet) | single (a mouse button is down) |
  // multi (camera) | triple | cooldown (a gesture ended, waiting for every finger to lift)
  let state = 'idle';
  const pointers = new Map();

  let single = null; // { id, x0, y0, t0, button, buttons, last, still }
  let lastTap = null; // { x, y, t }: where the last tap was and when it lifted
  let multiIds = null;
  let origin = null;
  let pinchAnchor = 0;
  let gesture = null; // null until it is a 'pan' or a 'zoom'
  let pinchAccum = 0;
  let triple = null; // { t0, moved }
  let travel = 0; // how far the fingers' midpoint went, against how far they spread
  let spreadTotal = 0;
  let lastMid = null;
  const heldPan = new Map();

  const buttonForMode = () => (mode === 'ord' ? { button: 2, buttons: 2 } : { button: 0, buttons: 1 });

  const pointer = (event, x, y, button, buttons) => ({ type: 'pointer', event, x, y, button, buttons });

  const pairMetrics = () => {
    if (!multiIds) return null;
    const a = pointers.get(multiIds[0]);
    const b = pointers.get(multiIds[1]);
    if (!a || !b) return null;
    return { cx: (a.x + b.x) / 2, cy: (a.y + b.y) / 2, dist: Math.hypot(b.x - a.x, b.y - a.y) };
  };

  const syncPan = (desired, out) => {
    for (const [code, spec] of heldPan) {
      if (!desired.has(code)) {
        out.push({ type: 'key', event: 'keyup', ...spec });
        heldPan.delete(code);
      }
    }
    for (const [code, spec] of desired) {
      if (!heldPan.has(code)) {
        out.push({ type: 'key', event: 'keydown', ...spec });
        heldPan.set(code, spec);
      }
    }
  };
  const releasePan = (out) => syncPan(new Map(), out);

  // The press a pending finger turns into, at where it first touched.
  const commitSingle = (out) => {
    const { button, buttons } = buttonForMode();
    single.button = button;
    single.buttons = buttons;
    single.last = { x: single.x0, y: single.y0 };
    // winit reads its cached cursor position on pointerdown: move there first.
    out.push(pointer('pointermove', single.x0, single.y0, -1, 0));
    out.push(pointer('pointerdown', single.x0, single.y0, button, buttons));
    state = 'single';
  };

  const releaseSingle = (out) => {
    if (state === 'single' && single?.last) {
      out.push(pointer('pointerup', single.last.x, single.last.y, single.button, 0));
    }
    single = null;
  };

  const enterMulti = (out) => {
    multiIds = [...pointers.keys()].slice(0, 2);
    const m = pairMetrics();
    origin = m ? { x: m.cx, y: m.cy } : null;
    pinchAnchor = m ? m.dist : 0;
    gesture = null;
    pinchAccum = 0;
    travel = 0;
    spreadTotal = 0;
    lastMid = origin;
    state = 'multi';
    if (engineCamera && m) out.push({ type: 'camera', phase: 0, x: m.cx, y: m.cy });
  };

  // `face`: the drag ended as a drag (orbit to face the way it went), not as a pinch or a tap.
  const leaveMulti = (out, face = false) => {
    if (engineCamera && multiIds) {
      const dragged = face && travel > spreadTotal;
      out.push({ type: 'camera', phase: dragged ? 1 : 2, x: 0, y: 0 });
    }
    releasePan(out);
    multiIds = null;
    origin = null;
    gesture = null;
    pinchAccum = 0;
  };

  const enterTriple = (now, out) => {
    leaveMulti(out);
    for (const p of pointers.values()) {
      p.x0 = p.x;
      p.y0 = p.y;
    }
    triple = { t0: now, moved: false };
    state = 'triple';
  };

  // Every finger has lifted: the gesture is over.
  const settle = (now, out) => {
    if (pointers.size > 0) return;
    if (state === 'triple' && triple && !triple.moved && now - triple.t0 <= TRIPLE_TAP_MS) {
      out.push({ type: 'key', event: 'tap', ...ACTION_KEYS.clearSelection });
    }
    triple = null;
    state = 'idle';
  };

  return {
    getMode: () => mode,
    getState: () => state,
    hasActivePointers: () => pointers.size > 0,
    getHeldPanCodes: () => [...heldPan.keys()],

    setMode(next) {
      mode = next === 'ord' ? 'ord' : 'sel';
      return mode;
    },

    nextDeadline: () => (state === 'pending' && single ? single.t0 + tapDefer : null),

    poll(now) {
      const out = [];
      if (state === 'pending' && single && now >= single.t0 + tapDefer) {
        const p = pointers.get(single.id);
        commitSingle(out);
        if (p && (p.x !== single.x0 || p.y !== single.y0)) {
          single.last = { x: p.x, y: p.y };
          out.push(pointer('pointermove', p.x, p.y, -1, single.buttons));
        }
      }
      return out;
    },

    down(id, x, y, now = 0) {
      const out = [];
      pointers.set(id, { x, y, x0: x, y0: y });
      switch (state) {
        case 'idle':
          if (lastTap && now - lastTap.t <= DOUBLE_TAP_MS
              && Math.hypot(x - lastTap.x, y - lastTap.y) <= DOUBLE_TAP_SLOP_PX) {
            // The second tap of a double: pressed now, where the first was, and held still there
            // until the finger moves off.
            single = { id, x0: lastTap.x, y0: lastTap.y, t0: now, still: true };
            lastTap = null;
            commitSingle(out);
            break;
          }
          lastTap = null;
          single = { id, x0: x, y0: y, t0: now };
          state = 'pending';
          break;
        case 'pending':
          single = null;
          enterMulti(out);
          break;
        case 'single':
          releaseSingle(out);
          enterMulti(out);
          break;
        case 'multi':
          enterTriple(now, out);
          break;
        case 'cooldown':
          if (pointers.size === 2) enterMulti(out);
          break;
        default:
          break;
      }
      return out;
    },

    move(id, x, y, now = 0) {
      const out = [];
      const p = pointers.get(id);
      if (!p) return out;
      p.x = x;
      p.y = y;

      if (state === 'pending' && id === single.id) {
        if (Math.hypot(x - single.x0, y - single.y0) >= tapSlop) {
          commitSingle(out);
          single.last = { x, y };
          out.push(pointer('pointermove', x, y, -1, single.buttons));
        }
        return out;
      }

      if (state === 'single' && id === single.id) {
        if (single.still) {
          if (Math.hypot(x - p.x0, y - p.y0) < tapSlop) return out;
          single.still = false;
        }
        single.last = { x, y };
        out.push(pointer('pointermove', x, y, -1, single.buttons));
        return out;
      }

      if (state === 'triple') {
        if (Math.hypot(x - p.x0, y - p.y0) >= TRIPLE_SLOP_PX) triple.moved = true;
        return out;
      }

      if (state === 'multi') {
        const m = pairMetrics();
        if (!m || !origin) return out;
        const dx = m.cx - origin.x;
        const dy = m.cy - origin.y;
        const spread = m.dist - pinchAnchor;

        if (engineCamera) {
          // The game keeps the ground under the fingers. A pinch does not zoom (the zoom buttons
          // do, so it never happens by accident); it only keeps the drag from orbiting.
          if (lastMid) travel += Math.hypot(m.cx - lastMid.x, m.cy - lastMid.y);
          lastMid = { x: m.cx, y: m.cy };
          out.push({ type: 'camera', phase: 0, x: m.cx, y: m.cy });
          // How far apart the fingers have gone from where they started, at most: a drag's own
          // wobble (one finger moving before the other) comes back; a pinch does not.
          spreadTotal = Math.max(spreadTotal, Math.abs(spread));
        } else if (gesture === null) {
          if (Math.abs(spread) >= pinchDeadzone && Math.abs(spread) >= Math.hypot(dx, dy)) {
            gesture = 'zoom';
            pinchAccum = spread > 0 ? spread - pinchDeadzone : spread + pinchDeadzone;
            pinchAnchor = m.dist;
          } else if (Math.abs(dx) >= deadzone || Math.abs(dy) >= deadzone) {
            gesture = 'pan';
          }
        } else if (gesture === 'zoom') {
          pinchAccum += spread;
          pinchAnchor = m.dist;
        }

        if (!engineCamera && gesture === 'pan') {
          // A joystick: the keys stay down while the fingers are away from where they started.
          const desired = new Map();
          const add = (spec) => desired.set(spec.code, spec);
          if (dy <= -deadzone) add(PAN_KEYS.forward);
          else if (dy >= deadzone) add(PAN_KEYS.backward);
          if (dx <= -deadzone) {
            add(PAN_KEYS.left);
            if (turn === 'turn') add(PAN_KEYS.turnLeft);
            if (turn === 'orbit') add(PAN_KEYS.orbitLeft);
          } else if (dx >= deadzone) {
            add(PAN_KEYS.right);
            if (turn === 'turn') add(PAN_KEYS.turnRight);
            if (turn === 'orbit') add(PAN_KEYS.orbitRight);
          }
          syncPan(desired, out);
        }

        while (gesture === 'zoom' && Math.abs(pinchAccum) >= pinchStep) {
          const zoomIn = pinchAccum > 0;
          out.push({ type: 'wheel', deltaY: zoomIn ? -1 : 1 });
          pinchAccum += zoomIn ? -pinchStep : pinchStep;
        }
      }
      return out;
    },

    up(id, x, y, now = 0) {
      const out = [];
      const p = pointers.get(id);
      if (!p) return out;
      if (Number.isFinite(x) && Number.isFinite(y)) {
        p.x = x;
        p.y = y;
      }

      if (state === 'pending' && id === single.id) {
        // A tap: the whole click at once, where the finger first touched.
        const at = { x: single.x0, y: single.y0, t: now };
        commitSingle(out);
        releaseSingle(out);
        pointers.delete(id);
        state = 'idle';
        lastTap = at;
        return out;
      }

      if (state === 'single' && id === single.id) {
        if (single.still) {
          // A double tap's second: let go where it was pressed.
        } else if (p.x !== single.last.x || p.y !== single.last.y) {
          out.push(pointer('pointermove', p.x, p.y, -1, single.buttons));
          single.last = { x: p.x, y: p.y };
        }
        releaseSingle(out);
        pointers.delete(id);
        state = 'idle';
        return out;
      }

      pointers.delete(id);
      if (state === 'multi') {
        leaveMulti(out, true);
        state = 'cooldown';
      }
      settle(now, out);
      return out;
    },

    cancel(id, now = 0) {
      const out = [];
      if (!pointers.has(id)) return out;
      if (state === 'pending' && id === single.id) {
        // The system took the touch (a palm, a system gesture) before it became a press.
        single = null;
        pointers.delete(id);
        state = 'idle';
        return out;
      }
      if (state === 'single' && id === single.id) {
        releaseSingle(out);
        pointers.delete(id);
        state = 'idle';
        return out;
      }
      pointers.delete(id);
      if (state === 'multi') {
        leaveMulti(out);
        state = 'cooldown';
      }
      if (state === 'triple' && triple) triple.moved = true;
      settle(now, out);
      return out;
    },

    /// Drops every finger: a pending one silently, a pressed one with its release.
    reset() {
      const out = [];
      if (state === 'single') releaseSingle(out);
      single = null;
      lastTap = null;
      leaveMulti(out);
      pointers.clear();
      triple = null;
      state = 'idle';
      return out;
    },
  };
}

/// Does a drawn path (CSS pixels) close into a lasso, rather than a band's straight drag?
export function isLassoPath(points) {
  if (points.length < 8) return false;
  let [l, t, r, b] = [Infinity, Infinity, -Infinity, -Infinity];
  let length = 0;
  for (let i = 0; i < points.length; i++) {
    const [x, y] = points[i];
    l = Math.min(l, x); t = Math.min(t, y); r = Math.max(r, x); b = Math.max(b, y);
    if (i > 0) length += Math.hypot(x - points[i - 1][0], y - points[i - 1][1]);
  }
  const size = Math.hypot(r - l, b - t);
  if (size < LASSO_MIN_SIZE_PX) return false;
  const [sx, sy] = points[0];
  const [ex, ey] = points[points.length - 1];
  const gap = Math.hypot(ex - sx, ey - sy);
  return gap <= Math.max(LASSO_GAP_PX, size * LASSO_GAP) && length >= size * LASSO_LENGTH;
}

// --- The on-screen keyboard -----------------------------------------------------------------

const SHIFTED_PUNCT = { '!': '1', '@': '2', '#': '3', $: '4', '%': '5', '^': '6', '&': '7', '*': '8',
  '(': '9', ')': '0', _: '-', '+': '=', '{': '[', '}': ']', '|': '\\', ':': ';', '"': "'", '<': ',',
  '>': '.', '?': '/', '~': '`' };
const PUNCT_CODES = { '-': 'Minus', '=': 'Equal', '[': 'BracketLeft', ']': 'BracketRight',
  '\\': 'Backslash', ';': 'Semicolon', "'": 'Quote', ',': 'Comma', '.': 'Period', '/': 'Slash',
  '`': 'Backquote' };

/// The key event a typed character makes on a US keyboard: its `code` (empty for characters that
/// have none) and whether Shift is down. The game types the event's `key`.
export function keyForChar(ch) {
  if (ch === ' ') return { key: ' ', code: 'Space', shift: false };
  if (/^[a-z]$/.test(ch)) return { key: ch, code: `Key${ch.toUpperCase()}`, shift: false };
  if (/^[A-Z]$/.test(ch)) return { key: ch, code: `Key${ch}`, shift: true };
  if (/^[0-9]$/.test(ch)) return { key: ch, code: `Digit${ch}`, shift: false };
  if (ch in PUNCT_CODES) return { key: ch, code: PUNCT_CODES[ch], shift: false };
  if (ch in SHIFTED_PUNCT) {
    const base = SHIFTED_PUNCT[ch];
    const code = /[0-9]/.test(base) ? `Digit${base}` : PUNCT_CODES[base];
    return { key: ch, code, shift: true };
  }
  return { key: ch, code: '', shift: false };
}

const NAMED_KEY_CODES = {
  Backspace: 'Backspace', Enter: 'Enter', Tab: 'Tab', Escape: 'Escape', Delete: 'Delete',
  ArrowUp: 'ArrowUp', ArrowDown: 'ArrowDown', ArrowLeft: 'ArrowLeft', ArrowRight: 'ArrowRight',
  Home: 'Home', End: 'End', PageUp: 'PageUp', PageDown: 'PageDown',
};

// The text box stays this, so the keyboard's delete key always has something to delete (iOS
// sends nothing for a delete in an empty box).
const KEYBOARD_SENTINEL = ' ';

function installKeyboard({ canvas, doc, win, button }) {
  const ta = doc.createElement('textarea');
  ta.className = 'touch-keyboard-input';
  ta.setAttribute('aria-label', 'Type to the game');
  for (const [k, v] of Object.entries({
    autocapitalize: 'off', autocomplete: 'off', autocorrect: 'off', spellcheck: 'false',
    enterkeyhint: 'send', inputmode: 'text',
  })) ta.setAttribute(k, v);
  ta.tabIndex = -1;
  ta.value = KEYBOARD_SENTINEL;
  doc.body.append(ta);

  const forwarded = new Set();
  // Opened for a chat message (Whisper, Yell): the keyboard goes once it is sent.
  let closeOnEnter = false;
  const entered = () => {
    if (!closeOnEnter) return;
    closeOnEnter = false;
    win.setTimeout(hide, 0);
  };
  // The last key sent from a keydown: a browser that also sends it as input is not obeyed twice.
  let lastKeyChar = null;
  let lastKeyAt = 0;

  const send = (type, key, code, shift = false, location = 0) => {
    canvas.dispatchEvent(new KeyboardEvent(type, {
      bubbles: true, cancelable: true, key, code, location, shiftKey: shift,
    }));
  };
  const tap = (key, code, shift = false) => {
    send('keydown', key, code, shift);
    send('keyup', key, code, shift);
    if (key === 'Enter') entered();
  };
  const typeText = (text) => {
    for (const ch of text ?? '') {
      if (ch === '\n' || ch === '\r') {
        tap('Enter', 'Enter');
      } else {
        const k = keyForChar(ch);
        tap(k.key, k.code, k.shift);
      }
    }
  };
  const resetBox = () => {
    ta.value = KEYBOARD_SENTINEL;
    ta.setSelectionRange(ta.value.length, ta.value.length);
  };

  // A hardware keyboard, or a soft keyboard that names its keys: forward the key as it is.
  const onKeyDown = (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.ctrlKey || e.metaKey) return;
    const named = NAMED_KEY_CODES[e.key];
    if (named || e.key.length === 1) {
      e.preventDefault();
      if (e.key === 'Escape' && !e.repeat) {
        hide();
        return;
      }
      const k = named ? { key: e.key, code: e.code || named, shift: e.shiftKey } : keyForChar(e.key);
      forwarded.add(k.code || k.key);
      lastKeyChar = named ? e.key : k.key;
      lastKeyAt = performance.now();
      canvas.dispatchEvent(new KeyboardEvent('keydown', {
        bubbles: true, cancelable: true, key: k.key, code: e.code || k.code,
        location: e.location, repeat: e.repeat, shiftKey: e.shiftKey || k.shift,
      }));
    }
  };
  const onKeyUp = (e) => {
    const named = NAMED_KEY_CODES[e.key];
    const k = named ? { key: e.key, code: e.code || named } : keyForChar(e.key);
    const id = k.code || k.key;
    if (!forwarded.delete(id)) return;
    e.preventDefault();
    send('keyup', k.key, e.code || k.code, e.shiftKey);
    if (k.key === 'Enter') entered();
  };
  // What a soft keyboard types without naming keys: predictions, dictation, paste.
  const echoOf = (key) => {
    const echo = lastKeyChar === key && performance.now() - lastKeyAt < 80;
    if (echo) lastKeyChar = null;
    return echo;
  };
  const onBeforeInput = (e) => {
    switch (e.inputType) {
      case 'insertText':
        if (echoOf(e.data)) {
          e.preventDefault();
          break;
        }
      // falls through
      case 'insertReplacementText':
      case 'insertFromPaste':
      case 'insertFromDrop':
        typeText(e.data ?? e.dataTransfer?.getData('text/plain') ?? '');
        e.preventDefault();
        break;
      case 'insertLineBreak':
      case 'insertParagraph':
        if (!echoOf('Enter')) tap('Enter', 'Enter');
        e.preventDefault();
        break;
      case 'deleteContentBackward':
      case 'deleteWordBackward':
        if (!echoOf('Backspace')) tap('Backspace', 'Backspace');
        e.preventDefault();
        break;
      default:
        break;
    }
  };
  // Browsers that ignore preventDefault on beforeinput (composition): read what landed.
  const onInput = () => {
    if (ta.value === KEYBOARD_SENTINEL) return;
    if (ta.value.startsWith(KEYBOARD_SENTINEL)) typeText(ta.value.slice(KEYBOARD_SENTINEL.length));
    else if (ta.value.length < KEYBOARD_SENTINEL.length) tap('Backspace', 'Backspace');
    resetBox();
  };
  const onCompositionEnd = (e) => {
    typeText(e.data);
    resetBox();
  };

  // The game must not see the canvas lose focus to the text box: it would let go of everything.
  const onBlurCapture = (e) => {
    if (e.target === canvas && e.relatedTarget === ta) e.stopImmediatePropagation();
  };
  const onTextBlur = (e) => {
    closeOnEnter = false;
    button.classList.remove('is-active');
    button.setAttribute('aria-pressed', 'false');
    forwarded.clear();
    if (e.relatedTarget === canvas) return;
    if (doc.visibilityState === 'visible') canvas.focus({ preventScroll: true });
    else canvas.dispatchEvent(new FocusEvent('blur'));
  };
  const onTextFocus = () => {
    button.classList.add('is-active');
    button.setAttribute('aria-pressed', 'true');
    resetBox();
  };

  ta.addEventListener('keydown', onKeyDown);
  ta.addEventListener('keyup', onKeyUp);
  ta.addEventListener('beforeinput', onBeforeInput);
  ta.addEventListener('input', onInput);
  ta.addEventListener('compositionend', onCompositionEnd);
  ta.addEventListener('focus', onTextFocus);
  ta.addEventListener('blur', onTextBlur);
  win.addEventListener('blur', onBlurCapture, true);

  const shown = () => doc.activeElement === ta;
  function show() {
    // iOS raises its keyboard only for a focus inside the tap's own handler.
    ta.focus({ preventScroll: true });
    resetBox();
  }
  function hide() {
    if (shown()) canvas.focus({ preventScroll: true });
  }

  // touchend for iOS (the overlay's buttons cancel touchstart, so no click follows); pointerup
  // for everything else. A Pencil tap sends both: the first to come wins. `onTap` runs in the
  // tap's own handler, where iOS lets a focus raise the keyboard.
  const bindTapButton = (btn, onTap) => {
    let last = { source: null, at: 0 };
    const fire = (e, source) => {
      e.preventDefault();
      e.stopPropagation();
      const now = Date.now();
      const twin = last.source !== null && last.source !== source && now - last.at < 500;
      last = { source, at: now };
      if (!twin) onTap();
    };
    btn.addEventListener('touchend', (e) => fire(e, 'touch'), { passive: false });
    btn.addEventListener('pointerup', (e) => {
      if (e.pointerType !== 'touch') fire(e, 'pointer');
    });
    btn.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      e.stopPropagation();
    });
  };
  bindTapButton(button, () => {
    if (shown()) hide();
    else show();
  });

  return {
    hide,
    bindTapButton,
    /// A button that starts a chat message (`start`, which presses the game's keys) and brings
    /// up the keyboard for it, closing it again once the message is sent.
    bindChatButton(btn, start) {
      bindTapButton(btn, () => {
        start();
        show();
        closeOnEnter = true;
      });
    },
    destroy() {
      win.removeEventListener('blur', onBlurCapture, true);
      ta.remove();
    },
  };
}

// --- The overlay ----------------------------------------------------------------------------

export function installTouchControls({
  canvas,
  enabled,
  isGameActive = () => true,
  isModalOpen = () => false,
  // The game's touch hooks, if this build has them: touchCamera(phase, x, y) and setLasso(points),
  // both in the canvas's physical pixels.
  engine = null,
  doc = globalThis.document,
  win = globalThis.window,
}) {
  if (!enabled || !canvas || !doc || !win) {
    return { enabled: false, syncUi() {}, destroy() {} };
  }

  const engineCamera = typeof engine?.touchCamera === 'function';
  const engineLasso = typeof engine?.setLasso === 'function';
  const engineGesture = typeof engine?.setGestureDrag === 'function';
  const engineFollow = typeof engine?.setFollow === 'function' && typeof engine?.following === 'function';
  const enginePreview = typeof engine?.cameraPreview === 'function';
  const gestures = createGestureController({
    mode: 'sel',
    turn: parseTwoFingerTurn(win.location?.search),
    engineCamera,
  });
  const dpr = () => win.devicePixelRatio || 1;
  const heldKeys = new Map();
  // Shift and Ctrl (attack ground): `armed`, a tap holds the key until the next click is let go;
  // `held`, the button is held down, and the key with it, for every click until it is let go.
  const shiftMod = { spec: ACTION_KEYS.shift, armed: false, held: false };
  const ctrlMod = { spec: ACTION_KEYS.attackGround, armed: false, held: false };
  const modifiers = [shiftMod, ctrlMod];
  const modDown = (m) => m.armed || m.held;
  let following = false;
  let controlsExpanded = true;
  let deadlineTimer = null;
  const timers = new Set();
  // The Pencil: down, and until when finger touches are taken for a palm.
  let penDown = false;
  let palmUntil = 0;
  const palms = new Set();

  const mods = () => ({
    shiftKey: heldKeys.has(ACTION_KEYS.shift.code),
    ctrlKey: heldKeys.has(ACTION_KEYS.attackGround.code),
    altKey: heldKeys.has(ACTION_KEYS.presetModifier.code),
  });

  const dispatchKey = (eventType, spec) => {
    const m = mods();
    const down = eventType === 'keydown';
    canvas.dispatchEvent(new KeyboardEvent(eventType, {
      bubbles: true,
      cancelable: true,
      code: spec.code,
      key: spec.key,
      location: spec.location ?? 0,
      repeat: false,
      shiftKey: spec.code === ACTION_KEYS.shift.code ? down : m.shiftKey,
      ctrlKey: spec.code === ACTION_KEYS.attackGround.code ? down : m.ctrlKey,
      altKey: spec.code === ACTION_KEYS.presetModifier.code ? down : m.altKey,
    }));
  };

  // `finger`: the press is a finger's, whose drags from the ground are gestures (see the game's
  // set_touch_gesture_drag); the Pencil's are Myth's mouse.
  const dispatchPointer = (action, finger = false) => {
    if (action.event === 'pointerdown' && engineGesture) {
      try { engine.setGestureDrag(finger); } catch {}
    }
    trackLasso(action);
    const m = mods();
    const init = {
      bubbles: true,
      cancelable: true,
      pointerId: 1,
      pointerType: 'mouse',
      isPrimary: true,
      clientX: action.x,
      clientY: action.y,
      button: action.button,
      buttons: action.buttons,
      shiftKey: m.shiftKey,
      ctrlKey: m.ctrlKey,
      altKey: m.altKey,
    };
    // winit reads a move from its coalesced events where the browser has them, and a page's own
    // event has none unless it is given them: without this the game never sees a drag.
    if (action.event === 'pointermove') init.coalescedEvents = [new PointerEvent('pointermove', init)];
    canvas.dispatchEvent(new PointerEvent(action.event, init));
    for (const m of modifiers) {
      if (action.event === 'pointerup' && m.armed && !m.held) {
        // The game reads the key once a tick: it stays down a moment past the release.
        m.armed = false;
        later(PRESET_STEP_MS, () => {
          if (!modDown(m)) releaseKeySpec(m.spec);
        });
        syncButtonStates();
      }
    }
  };

  const dispatchWheel = (deltaY) => {
    const m = mods();
    canvas.dispatchEvent(new WheelEvent('wheel', {
      bubbles: true,
      cancelable: true,
      deltaX: 0,
      deltaY,
      deltaMode: 1,
      shiftKey: m.shiftKey,
      // Never Ctrl: a zoom while Ctrl waits for its click is still a zoom.
      ctrlKey: false,
    }));
  };

  const pressKeySpec = (spec) => {
    if (!heldKeys.has(spec.code)) {
      heldKeys.set(spec.code, spec);
      dispatchKey('keydown', spec);
    }
  };

  const releaseKeySpec = (spec) => {
    if (heldKeys.has(spec.code)) {
      heldKeys.delete(spec.code);
      dispatchKey('keyup', spec);
    }
  };

  const runActions = (actions) => {
    for (const a of actions) {
      if (a.type === 'pointer') {
        dispatchPointer(a, true);
      } else if (a.type === 'key') {
        if (a.event === 'keydown') pressKeySpec(a);
        else if (a.event === 'keyup') releaseKeySpec(a);
        else if (a.event === 'tap') {
          dispatchKey('keydown', a);
          dispatchKey('keyup', a);
        }
      } else if (a.type === 'wheel') {
        dispatchWheel(a.deltaY);
      } else if (a.type === 'camera' && engineCamera) {
        try {
          engine.touchCamera(a.phase, a.x * dpr(), a.y * dpr());
        } catch {}
        showCameraPreview(a.phase === 0 ? { x: a.x, y: a.y } : null);
      }
    }
    scheduleDeadline();
  };

  function scheduleDeadline() {
    if (deadlineTimer !== null) {
      win.clearTimeout(deadlineTimer);
      deadlineTimer = null;
    }
    const at = gestures.nextDeadline();
    if (at === null) return;
    deadlineTimer = win.setTimeout(() => {
      deadlineTimer = null;
      runActions(gestures.poll(performance.now()));
    }, Math.max(0, at - performance.now()));
  }

  const later = (ms, fn) => {
    const t = win.setTimeout(() => {
      timers.delete(t);
      fn();
    }, ms);
    timers.add(t);
    return t;
  };

  // --- The lasso: a left-button drag that comes back round to its start ---
  const lassoCanvas = doc.createElement('canvas');
  lassoCanvas.className = 'touch-lasso';
  doc.body.append(lassoCanvas);
  const lassoCtx = lassoCanvas.getContext?.('2d') ?? null;
  let lassoPath = null; // CSS pixels, while the left button is down
  let lassoSent = false;
  let lassoFade = null;

  const sendLasso = (points) => {
    if (!engineLasso) return;
    try {
      const flat = new Float32Array(points.length * 2);
      points.forEach(([x, y], i) => {
        flat[i * 2] = x * dpr();
        flat[i * 2 + 1] = y * dpr();
      });
      engine.setLasso(flat);
    } catch {}
  };

  const drawLasso = (closed) => {
    if (!lassoCtx) return;
    const w = win.innerWidth;
    const h = win.innerHeight;
    if (lassoCanvas.width !== Math.round(w * dpr()) || lassoCanvas.height !== Math.round(h * dpr())) {
      lassoCanvas.width = Math.round(w * dpr());
      lassoCanvas.height = Math.round(h * dpr());
    }
    lassoCtx.setTransform(dpr(), 0, 0, dpr(), 0, 0);
    lassoCtx.clearRect(0, 0, w, h);
    if (!lassoPath || lassoPath.length < 2) return;
    lassoCtx.beginPath();
    lassoCtx.moveTo(lassoPath[0][0], lassoPath[0][1]);
    for (const [x, y] of lassoPath.slice(1)) lassoCtx.lineTo(x, y);
    if (closed) lassoCtx.closePath();
    lassoCtx.lineWidth = 2;
    lassoCtx.setLineDash(closed ? [] : [6, 5]);
    lassoCtx.strokeStyle = closed ? 'rgba(232, 200, 120, 0.95)' : 'rgba(232, 200, 120, 0.55)';
    if (closed) {
      lassoCtx.fillStyle = 'rgba(232, 200, 120, 0.12)';
      lassoCtx.fill();
    }
    lassoCtx.stroke();
  };

  function trackLasso(action) {
    if (!engineLasso) return;
    if (action.event === 'pointerdown' && action.button === 0) {
      if (lassoFade !== null) win.clearTimeout(lassoFade);
      lassoFade = null;
      lassoPath = [[action.x, action.y]];
      lassoSent = false;
      sendLasso([]);
      drawLasso(false);
      return;
    }
    if (!lassoPath) return;
    if (action.event === 'pointermove' && (action.buttons & 1)) {
      const [lx, ly] = lassoPath[lassoPath.length - 1];
      if (Math.hypot(action.x - lx, action.y - ly) < LASSO_POINT_STEP_PX) return;
      if (lassoPath.length >= LASSO_MAX_POINTS) {
        lassoPath = lassoPath.filter((_, i) => i % 2 === 0);
      }
      lassoPath.push([action.x, action.y]);
      const closed = isLassoPath(lassoPath);
      if (closed) {
        sendLasso(lassoPath);
        lassoSent = true;
      } else if (lassoSent) {
        sendLasso([]);
        lassoSent = false;
      }
      drawLasso(closed);
      return;
    }
    if (action.event === 'pointerup') {
      // The game takes the lasso with the release, and drops it itself.
      const closed = lassoSent;
      drawLasso(closed);
      lassoPath = null;
      lassoFade = win.setTimeout(() => {
        lassoFade = null;
        drawLasso(false);
      }, closed ? 250 : 0);
    }
  }

  // --- The camera preview: while two fingers hold the ground, a camera above them shows which
  // way it will face when they lift (gold, turned; grey when it will stay facing as it is) ---
  const previewCanvas = doc.createElement('canvas');
  previewCanvas.className = 'touch-lasso touch-camera-preview';
  doc.body.append(previewCanvas);
  const previewCtx = enginePreview ? previewCanvas.getContext?.('2d') ?? null : null;
  let previewAt = null; // the fingers' midpoint, CSS pixels
  let previewFrame = null;

  const drawCameraPreview = () => {
    previewFrame = null;
    if (!previewCtx) return;
    const w = win.innerWidth;
    const h = win.innerHeight;
    if (previewCanvas.width !== Math.round(w * dpr()) || previewCanvas.height !== Math.round(h * dpr())) {
      previewCanvas.width = Math.round(w * dpr());
      previewCanvas.height = Math.round(h * dpr());
    }
    const c = previewCtx;
    c.setTransform(dpr(), 0, 0, dpr(), 0, 0);
    c.clearRect(0, 0, w, h);
    if (!previewAt) return;
    let on = 0;
    let turn = 0;
    try { [on, turn] = engine.cameraPreview(); } catch {}
    if (on) drawCameraGlyph(c, previewAt.x, Math.max(60, previewAt.y - 110), turn);
    previewFrame = win.requestAnimationFrame?.(drawCameraPreview) ?? null;
  };

  // A camera at (x, y) seen from above, facing up the screen (the way it faces now), and an arrow
  // the way it will face: `turn` radians, left positive.
  const drawCameraGlyph = (c, x, y, turn) => {
    const turning = Math.abs(turn) > 1e-3;
    const gold = 'rgba(232, 200, 120, 0.95)';
    const grey = 'rgba(220, 220, 220, 0.7)';
    c.save();
    c.translate(x, y);
    c.lineCap = 'round';
    c.lineJoin = 'round';
    c.shadowColor = 'rgba(0, 0, 0, 0.6)';
    c.shadowBlur = 4;
    // Now: a short tick up the screen.
    c.strokeStyle = grey;
    c.lineWidth = 2;
    c.setLineDash([4, 4]);
    c.beginPath();
    c.moveTo(0, 0);
    c.lineTo(0, -44);
    c.stroke();
    c.setLineDash([]);
    if (turning) {
      // The swing, from now to then.
      c.beginPath();
      c.arc(0, 0, 30, -Math.PI / 2, -Math.PI / 2 - turn, turn > 0);
      c.stroke();
    }
    c.rotate(-turn);
    const colour = turning ? gold : grey;
    // The arrow.
    c.strokeStyle = colour;
    c.fillStyle = colour;
    c.lineWidth = 3;
    c.beginPath();
    c.moveTo(0, -16);
    c.lineTo(0, -58);
    c.stroke();
    c.beginPath();
    c.moveTo(0, -68);
    c.lineTo(-8, -54);
    c.lineTo(8, -54);
    c.closePath();
    c.fill();
    // The camera: a body and its lens toward the arrow.
    c.fillStyle = 'rgba(20, 20, 20, 0.8)';
    c.strokeStyle = colour;
    c.lineWidth = 2;
    c.beginPath();
    c.rect(-11, -8, 22, 18);
    c.fill();
    c.stroke();
    c.beginPath();
    c.moveTo(-5, -8);
    c.lineTo(-8, -16);
    c.lineTo(8, -16);
    c.lineTo(5, -8);
    c.closePath();
    c.fill();
    c.stroke();
    c.restore();
  };

  const showCameraPreview = (at) => {
    if (!previewCtx) return;
    previewAt = at;
    if (previewFrame === null) drawCameraPreview();
  };

  const isActive = () => Boolean(isGameActive() && !isModalOpen());

  const releaseAllOverlayKeys = () => {
    runActions(gestures.reset());
    for (const t of timers) win.clearTimeout(t);
    timers.clear();
    for (const [, spec] of heldKeys) dispatchKey('keyup', spec);
    heldKeys.clear();
    for (const m of modifiers) {
      m.armed = false;
      m.held = false;
    }
    resetStick();
    palms.clear();
    penDown = false;
    for (const b of presetButtons) b.classList.remove('is-active', 'is-saved');
    syncButtonStates();
  };

  const root = doc.createElement('div');
  root.id = 'touch-overlay';
  root.className = 'touch-overlay';
  root.hidden = true;

  const makeBtn = (label, ariaLabel, extraClass = '') => {
    const b = doc.createElement('button');
    b.type = 'button';
    b.className = extraClass ? `touch-btn ${extraClass}` : 'touch-btn';
    b.textContent = label;
    b.setAttribute('aria-label', ariaLabel);
    b.tabIndex = -1;
    b.addEventListener('touchstart', (e) => {
      e.preventDefault();
    }, { passive: false });
    // A mouse or Pencil press must not move focus either (it would close the keyboard).
    b.addEventListener('mousedown', (e) => e.preventDefault());
    b.addEventListener('contextmenu', (e) => e.preventDefault());
    return b;
  };

  const topCluster = doc.createElement('div');
  topCluster.className = 'touch-cluster touch-top-left';

  const toggleBtn = makeBtn('Hide', 'Hide touch controls', 'touch-toggle');
  const fullscreenBtn = makeBtn('⛶', 'Full screen', 'touch-fullscreen');
  const keyboardBtn = makeBtn('⌨', 'Show the keyboard', 'touch-keyboard');
  const whisperBtn = makeBtn('Whisper', 'Whisper to your team (Y)', 'touch-chat');
  const yellBtn = makeBtn('Yell', 'Yell to everyone (Shift+Y)', 'touch-chat');
  const scoresBtn = makeBtn('F7', 'Scores: tap to toggle, hold to show', 'touch-scores');
  const zoomInBtn = makeBtn('＋', 'Zoom in', 'touch-zoom');
  const zoomOutBtn = makeBtn('－', 'Zoom out', 'touch-zoom');
  topCluster.append(toggleBtn, fullscreenBtn, keyboardBtn, whisperBtn, yellBtn, zoomInBtn, zoomOutBtn, scoresBtn);

  const bottomLeft = doc.createElement('div');
  bottomLeft.className = 'touch-cluster touch-bottom-left';

  // The thumb stick: a ring and its knob.
  const stick = doc.createElement('div');
  stick.className = 'touch-stick';
  stick.setAttribute('aria-label', 'Pan the camera');
  const knob = doc.createElement('div');
  knob.className = 'touch-stick-knob';
  stick.append(knob);
  stick.addEventListener('touchstart', (e) => e.preventDefault(), { passive: false });
  stick.addEventListener('contextmenu', (e) => e.preventDefault());

  const shiftBtn = makeBtn('Shift', 'Shift: tap for the next click, hold for every click', 'touch-mod');
  const ctrlBtn = makeBtn('Ctrl', 'Ctrl: tap for the next click (attack ground), hold for every click', 'touch-ctrl');
  bottomLeft.append(stick, ctrlBtn, shiftBtn);

  const bottomRight = doc.createElement('div');
  bottomRight.className = 'touch-cluster touch-bottom-right';

  const specBtn = makeBtn('Spec', 'Special ability (T)', 'touch-action');
  const formBtn = makeBtn('Form', 'Formations', 'touch-action');
  const scatterBtn = makeBtn('Scatter', 'Scatter units (B)', 'touch-action');
  const stopBtn = makeBtn('Stop', 'Stop units (Space)', 'touch-action');
  const guardBtn = makeBtn('Guard', 'Guard units (G)', 'touch-action');
  const followBtn = makeBtn('Follow', 'Follow the selected units with the camera', 'touch-action touch-follow');
  followBtn.hidden = !engineFollow;
  const detachBtn = makeBtn('Detach', 'Detach units to a teammate (\\)', 'touch-action');
  bottomRight.append(specBtn, formBtn, scatterBtn, detachBtn, stopBtn, guardBtn, followBtn);

  // Detach's teammates, big, while the game asks which of them gets the units.
  const detachCluster = doc.createElement('div');
  detachCluster.className = 'touch-cluster touch-detach';
  detachCluster.hidden = true;

  // The formations, over the unit commands while Form is open.
  const formCluster = doc.createElement('div');
  formCluster.className = 'touch-cluster touch-formations';
  formCluster.hidden = true;
  const formButtons = FORMATIONS.map((name, i) => {
    const b = makeBtn(name, `Formation ${name} (${(i + 1) % 10})`, 'touch-formation');
    formCluster.append(b);
    return b;
  });

  const presetCluster = doc.createElement('div');
  presetCluster.className = 'touch-cluster touch-presets';
  const presetButtons = [];
  for (let n = 1; n <= PRESET_COUNT; n++) {
    const b = makeBtn(String(n), `Preset group ${n}: tap to recall, hold to save`, 'touch-preset');
    presetButtons.push(b);
    presetCluster.append(b);
  }

  root.append(topCluster, bottomLeft, bottomRight, formCluster, detachCluster, presetCluster);
  doc.body.append(root);

  const keyboard = installKeyboard({ canvas, doc, win, button: keyboardBtn });

  const bindHoldButton = (btn, spec) => {
    let activePointerId = null;
    let captured = false;
    const releaseForPointer = (e) => {
      if (activePointerId === null) return;
      if (e && e.pointerId !== undefined && e.pointerId !== activePointerId) return;
      const id = activePointerId;
      const wasCaptured = captured;
      activePointerId = null;
      captured = false;
      if (wasCaptured && e?.type !== 'lostpointercapture') {
        try {
          if (!btn.hasPointerCapture || btn.hasPointerCapture(id)) {
            btn.releasePointerCapture?.(id);
          }
        } catch {}
      }
      btn.classList.remove('is-active');
      releaseKeySpec(spec);
    };
    btn.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (!isActive() || activePointerId !== null) return;
      activePointerId = e.pointerId;
      captured = false;
      btn.classList.add('is-active');
      try {
        if (typeof btn.setPointerCapture === 'function') {
          btn.setPointerCapture(e.pointerId);
          captured = typeof btn.hasPointerCapture === 'function'
            ? btn.hasPointerCapture(e.pointerId)
            : true;
        }
      } catch {
        captured = false;
      }
      pressKeySpec(spec);
    });
    btn.addEventListener('pointerup', (e) => {
      e.preventDefault();
      e.stopPropagation();
      releaseForPointer(e);
    });
    btn.addEventListener('pointercancel', releaseForPointer);
    btn.addEventListener('lostpointercapture', releaseForPointer);
    btn.addEventListener('pointerleave', (e) => {
      if (!captured) releaseForPointer(e);
    });
  };

  bindHoldButton(specBtn, ACTION_KEYS.special);
  bindHoldButton(stopBtn, ACTION_KEYS.stop);
  bindHoldButton(guardBtn, ACTION_KEYS.guard);
  bindHoldButton(scatterBtn, ACTION_KEYS.scatter);

  // Full screen: the whole page, browser bars gone. Only from a tap's own handler (touchend),
  // which is where Safari allows it; not offered where it cannot be, or in a home-screen app,
  // which already is.
  const fsRoot = doc.documentElement;
  const fsElement = () => doc.fullscreenElement ?? doc.webkitFullscreenElement ?? null;
  const fsEnabled = Boolean(doc.fullscreenEnabled ?? doc.webkitFullscreenEnabled)
    && typeof (fsRoot.requestFullscreen ?? fsRoot.webkitRequestFullscreen) === 'function';
  const runningAsApp = Boolean(win.navigator?.standalone)
    || ['fullscreen', 'standalone'].some((m) => win.matchMedia?.(`(display-mode: ${m})`)?.matches);
  fullscreenBtn.hidden = !fsEnabled || runningAsApp;
  const syncFullscreen = () => {
    const on = fsElement() !== null;
    fullscreenBtn.classList.toggle('is-active', on);
    fullscreenBtn.setAttribute('aria-pressed', String(on));
    fullscreenBtn.setAttribute('aria-label', on ? 'Leave full screen' : 'Full screen');
  };
  keyboard.bindTapButton(fullscreenBtn, () => {
    try {
      if (fsElement()) {
        (doc.exitFullscreen ?? doc.webkitExitFullscreen)?.call(doc);
      } else {
        const p = (fsRoot.requestFullscreen ?? fsRoot.webkitRequestFullscreen).call(fsRoot);
        p?.catch?.(() => {});
      }
    } catch {}
  });
  doc.addEventListener('fullscreenchange', syncFullscreen);
  doc.addEventListener('webkitfullscreenchange', syncFullscreen);

  // Whisper and Yell: the chat key (with Shift for a yell), then the keyboard to type on.
  keyboard.bindChatButton(whisperBtn, () => {
    if (isActive()) tapKey(ACTION_KEYS.chat);
  });
  keyboard.bindChatButton(yellBtn, () => {
    if (!isActive()) return;
    pressKeySpec(ACTION_KEYS.shift);
    tapKey(ACTION_KEYS.chat);
    later(PRESET_STEP_MS, () => {
      if (!modDown(shiftMod)) releaseKeySpec(ACTION_KEYS.shift);
    });
  });

  // A preset button plays the game's own sequence: the preset modifier (Alt), then the number.
  // Let go of the number soon and the game recalls the group; hold it and it saves the selection
  // as the group. Each step is held long enough for a game tick to see it.
  // Each preset press, of any button: a press's late release of the modifier must not cut into
  // the next press's sequence (a quick double tap).
  let presetPresses = 0;
  const bindPresetButton = (btn, n) => {
    const digit = presetKey(n);
    let activeId = null;
    let pressedAt = 0;
    let digitDown = false;
    let releaseWanted = false;
    let savedTimer = null;
    let downAt = 0;
    let lastTapUp = -Infinity;
    let centreWanted = false;

    const finish = () => {
      releaseKeySpec(digit);
      digitDown = false;
      const press = presetPresses;
      later(PRESET_STEP_MS / 2, () => {
        if (press === presetPresses) releaseKeySpec(ACTION_KEYS.presetModifier);
      });
      if (centreWanted) {
        // The second tap of a double tap: the group is recalled again, then the camera goes to it.
        centreWanted = false;
        later(PRESET_STEP_MS * 1.5, () => tapKey(ACTION_KEYS.center));
      }
    };
    const release = (e) => {
      if (activeId === null || (e?.pointerId !== undefined && e.pointerId !== activeId)) return;
      activeId = null;
      const now = performance.now();
      if (now - downAt < PRESET_SAVE_MS) {
        centreWanted = now - lastTapUp < PRESET_DOUBLE_MS;
        lastTapUp = centreWanted ? -Infinity : now;
      } else {
        lastTapUp = -Infinity;
      }
      btn.classList.remove('is-active', 'is-saved');
      if (savedTimer !== null) {
        win.clearTimeout(savedTimer);
        timers.delete(savedTimer);
        savedTimer = null;
      }
      if (digitDown) {
        const heldFor = performance.now() - pressedAt;
        if (heldFor >= PRESET_STEP_MS * 2) finish();
        else later(PRESET_STEP_MS * 2 - heldFor, finish);
      } else {
        releaseWanted = true;
      }
    };
    btn.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (!isActive() || activeId !== null) return;
      activeId = e.pointerId;
      try { btn.setPointerCapture?.(e.pointerId); } catch {}
      btn.classList.add('is-active');
      pressedAt = performance.now();
      downAt = pressedAt;
      presetPresses++;
      releaseWanted = false;
      const begin = () => {
        pressKeySpec(ACTION_KEYS.presetModifier);
        later(PRESET_STEP_MS, () => {
          if (!heldKeys.has(ACTION_KEYS.presetModifier.code)) return;
          pressKeySpec(digit);
          digitDown = true;
          pressedAt = performance.now();
          if (releaseWanted) later(PRESET_STEP_MS, finish);
        });
      };
      // The game enters its preset mode as the modifier goes down: still down from the press
      // before (a quick double tap), it is let go first, for a tick.
      const fresh = !heldKeys.has(ACTION_KEYS.presetModifier.code);
      if (!fresh) releaseKeySpec(ACTION_KEYS.presetModifier);
      if (fresh) begin();
      else later(PRESET_STEP_MS / 2, begin);
      const lag = fresh ? 0 : PRESET_STEP_MS / 2;
      savedTimer = later(lag + PRESET_STEP_MS + PRESET_SAVE_MS, () => {
        savedTimer = null;
        if (activeId !== null) btn.classList.add('is-saved');
      });
    });
    btn.addEventListener('pointerup', (e) => {
      e.preventDefault();
      e.stopPropagation();
      release(e);
    });
    btn.addEventListener('pointercancel', release);
    btn.addEventListener('lostpointercapture', release);
  };
  presetButtons.forEach((b, i) => bindPresetButton(b, i + 1));

  // A key pressed for the game, held long enough for a tick to see it.
  function tapKey(spec) {
    pressKeySpec(spec);
    later(PRESET_STEP_MS, () => releaseKeySpec(spec));
  }

  // Zoom: a notch of the wheel at once, and one more each repeat while held.
  const bindZoomButton = (btn, deltaY) => {
    let activeId = null;
    let repeat = null;
    const stop = (e) => {
      if (activeId === null || (e?.pointerId !== undefined && e.pointerId !== activeId)) return;
      activeId = null;
      btn.classList.remove('is-active');
      if (repeat !== null) win.clearInterval(repeat);
      repeat = null;
    };
    btn.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (!isActive() || activeId !== null) return;
      activeId = e.pointerId;
      try { btn.setPointerCapture?.(e.pointerId); } catch {}
      btn.classList.add('is-active');
      dispatchWheel(deltaY);
      repeat = win.setInterval(() => {
        if (!isActive()) return stop();
        dispatchWheel(deltaY);
      }, ZOOM_REPEAT_MS);
    });
    btn.addEventListener('pointerup', (e) => {
      e.preventDefault();
      e.stopPropagation();
      stop(e);
    });
    btn.addEventListener('pointercancel', stop);
    btn.addEventListener('lostpointercapture', stop);
  };
  bindZoomButton(zoomInBtn, -1);
  bindZoomButton(zoomOutBtn, 1);

  // Scores: held, F7 shows them while it is down, as the key does; a tap toggles them on or off.
  {
    let activeId = null;
    let downAt = 0;
    const release = (e) => {
      if (activeId === null || (e?.pointerId !== undefined && e.pointerId !== activeId)) return;
      activeId = null;
      scoresBtn.classList.remove('is-active');
      releaseKeySpec(ACTION_KEYS.scores);
      if (performance.now() - downAt < SCORES_TAP_MS) {
        later(40, () => {
          pressKeySpec(ACTION_KEYS.shift);
          pressKeySpec(ACTION_KEYS.scores);
          later(PRESET_STEP_MS, () => {
            releaseKeySpec(ACTION_KEYS.scores);
            if (!modDown(shiftMod)) releaseKeySpec(ACTION_KEYS.shift);
          });
        });
      }
    };
    scoresBtn.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (!isActive() || activeId !== null) return;
      activeId = e.pointerId;
      try { scoresBtn.setPointerCapture?.(e.pointerId); } catch {}
      downAt = performance.now();
      scoresBtn.classList.add('is-active');
      pressKeySpec(ACTION_KEYS.scores);
    });
    scoresBtn.addEventListener('pointerup', (e) => {
      e.preventDefault();
      e.stopPropagation();
      release(e);
    });
    scoresBtn.addEventListener('pointercancel', release);
    scoresBtn.addEventListener('lostpointercapture', release);
  }

  const syncButtonStates = () => {
    shiftBtn.classList.toggle('is-active', modDown(shiftMod));
    shiftBtn.setAttribute('aria-pressed', String(modDown(shiftMod)));
    ctrlBtn.classList.toggle('is-active', modDown(ctrlMod));
    ctrlBtn.setAttribute('aria-pressed', String(modDown(ctrlMod)));
    followBtn.classList.toggle('is-active', following);
    followBtn.setAttribute('aria-pressed', String(following));
    formBtn.classList.toggle('is-active', !formCluster.hidden);

    toggleBtn.textContent = controlsExpanded ? 'Hide' : 'Touch';
    toggleBtn.setAttribute('aria-expanded', String(controlsExpanded));
    toggleBtn.setAttribute('aria-label', controlsExpanded ? 'Hide touch controls' : 'Show touch controls');
    scoresBtn.hidden = !controlsExpanded;
    whisperBtn.hidden = !controlsExpanded;
    yellBtn.hidden = !controlsExpanded;
    bottomLeft.hidden = !controlsExpanded;
    bottomRight.hidden = !controlsExpanded;
    if (!controlsExpanded) formCluster.hidden = true;
    if (!controlsExpanded) detachCluster.hidden = true;
    presetCluster.hidden = !controlsExpanded;
  };

  const bindTap = (btn, fn) => {
    btn.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (!isActive()) return;
      fn();
      syncButtonStates();
    });
    btn.addEventListener('pointerup', (e) => {
      e.preventDefault();
      e.stopPropagation();
    });
  };

  bindTap(toggleBtn, () => {
    if (controlsExpanded) {
      releaseAllOverlayKeys();
      if (following) setFollowing(false);
    }
    controlsExpanded = !controlsExpanded;
  });

  // Shift and Ctrl: a tap holds the key until the next click is let go (attack ground there,
  // for Ctrl), and a second tap takes it back; held, the key is down while the button is, for as
  // many clicks as are made.
  const bindModifierButton = (btn, m) => {
    let activeId = null;
    let downAt = 0;
    let wasArmed = false;
    let clicks = 0;
    const onClick = () => { clicks++; };
    const release = (e) => {
      if (activeId === null || (e?.pointerId !== undefined && e.pointerId !== activeId)) return;
      activeId = null;
      m.held = false;
      const tap = performance.now() - downAt < CTRL_TAP_MS && clicks === 0;
      canvas.removeEventListener('pointerup', onClick);
      if (tap && !wasArmed) {
        m.armed = true;
      } else {
        m.armed = false;
        // A click made while it was held is read a tick later: the key stays down that long.
        later(PRESET_STEP_MS, () => {
          if (!modDown(m)) releaseKeySpec(m.spec);
        });
      }
      syncButtonStates();
    };
    btn.addEventListener('pointerdown', (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (!isActive() || activeId !== null) return;
      activeId = e.pointerId;
      try { btn.setPointerCapture?.(e.pointerId); } catch {}
      downAt = performance.now();
      wasArmed = m.armed;
      m.armed = false;
      m.held = true;
      clicks = 0;
      // The game's own pointer events (the overlay's, sent to the canvas) count the clicks.
      canvas.addEventListener('pointerup', onClick);
      pressKeySpec(m.spec);
      syncButtonStates();
    });
    btn.addEventListener('pointerup', (e) => {
      e.preventDefault();
      e.stopPropagation();
      release(e);
    });
    btn.addEventListener('pointercancel', release);
    btn.addEventListener('lostpointercapture', release);
  };
  bindModifierButton(shiftBtn, shiftMod);
  bindModifierButton(ctrlBtn, ctrlMod);

  // The thumb stick pans the camera: with the game's hook as fast as it is pushed (the square of
  // it), else on the movement keys.
  const engineStick = typeof engine?.setPan === 'function';
  let stickId = null;
  const stickKeys = new Map();
  const stickPan = (x, y) => {
    if (engineStick) {
      try { engine.setPan(x, y); } catch {}
      return;
    }
    const want = new Map();
    if (y < -0.4) want.set(PAN_KEYS.forward.code, PAN_KEYS.forward);
    if (y > 0.4) want.set(PAN_KEYS.backward.code, PAN_KEYS.backward);
    if (x < -0.4) want.set(PAN_KEYS.left.code, PAN_KEYS.left);
    if (x > 0.4) want.set(PAN_KEYS.right.code, PAN_KEYS.right);
    for (const [code, spec] of stickKeys) if (!want.has(code)) { releaseKeySpec(spec); stickKeys.delete(code); }
    for (const [code, spec] of want) if (!stickKeys.has(code)) { pressKeySpec(spec); stickKeys.set(code, spec); }
  };
  const moveStick = (e) => {
    const r = stick.getBoundingClientRect();
    let dx = e.clientX - (r.left + r.width / 2);
    let dy = e.clientY - (r.top + r.height / 2);
    const d = Math.hypot(dx, dy);
    if (d > STICK_RADIUS_PX) {
      dx *= STICK_RADIUS_PX / d;
      dy *= STICK_RADIUS_PX / d;
    }
    knob.style.transform = `translate(${dx}px, ${dy}px)`;
    const push = Math.min(1, d / STICK_RADIUS_PX);
    if (push < STICK_DEADZONE) stickPan(0, 0);
    else stickPan(dx / STICK_RADIUS_PX, dy / STICK_RADIUS_PX);
  };
  function resetStick() {
    stickId = null;
    knob.style.transform = '';
    stick.classList.remove('is-active');
    stickPan(0, 0);
  }
  stick.addEventListener('pointerdown', (e) => {
    e.preventDefault();
    e.stopPropagation();
    if (!isActive() || stickId !== null) return;
    stickId = e.pointerId;
    try { stick.setPointerCapture?.(e.pointerId); } catch {}
    stick.classList.add('is-active');
    moveStick(e);
  });
  stick.addEventListener('pointermove', (e) => {
    if (e.pointerId !== stickId) return;
    e.preventDefault();
    e.stopPropagation();
    moveStick(e);
  });
  const stickUp = (e) => {
    if (e.pointerId !== stickId) return;
    e.preventDefault?.();
    resetStick();
  };
  stick.addEventListener('pointerup', stickUp);
  stick.addEventListener('pointercancel', stickUp);
  stick.addEventListener('lostpointercapture', stickUp);

  // Detach: the game's key; with more than one teammate the game asks which, and the overlay puts
  // them up as big buttons (the number keys underneath: 1 the first, Shift for the eleventh on).
  bindTap(detachBtn, () => tapKey(ACTION_KEYS.detach));
  const engineDetach = typeof engine?.detachChoices === 'function';
  let detachShown = '';
  const showDetachChoices = (names) => {
    const key = names.join('\n');
    if (key === detachShown) return;
    detachShown = key;
    detachCluster.replaceChildren();
    if (names.length === 0) {
      detachCluster.hidden = true;
      return;
    }
    const label = doc.createElement('div');
    label.className = 'touch-detach-label';
    label.textContent = 'Detach to';
    detachCluster.append(label);
    names.forEach((name, i) => {
      if (!name) return;
      const b = makeBtn(name, `Detach the selected units to ${name}`, 'touch-detach-choice');
      bindTap(b, () => {
        const shifted = i >= 10;
        const digit = presetKey(((shifted ? i - 10 : i) + 1) % 10);
        if (shifted) pressKeySpec(ACTION_KEYS.shift);
        tapKey(digit);
        if (shifted) later(PRESET_STEP_MS, () => { if (!modDown(shiftMod)) releaseKeySpec(ACTION_KEYS.shift); });
        detachCluster.hidden = true;
      });
      detachCluster.append(b);
    });
    detachCluster.hidden = !controlsExpanded;
  };
  const detachPoll = engineDetach ? win.setInterval(() => {
    let names = [];
    if (isActive()) {
      try { names = [...engine.detachChoices()]; } catch {}
    }
    showDetachChoices(names);
  }, 200) : null;

  // Follow: the camera keeps the units selected now where they are on the screen; the game stops
  // it when they are gone, and the button follows the game.
  let followPoll = null;
  const setFollowing = (on) => {
    following = on;
    try { engine.setFollow(on); } catch {}
    if (followPoll !== null) win.clearInterval(followPoll);
    followPoll = null;
    if (on) {
      followPoll = win.setInterval(() => {
        let still = false;
        try { still = Boolean(engine.following()); } catch {}
        if (!still) {
          following = false;
          win.clearInterval(followPoll);
          followPoll = null;
          syncButtonStates();
        }
      }, 300);
    }
  };
  if (engineFollow) bindTap(followBtn, () => setFollowing(!following));

  bindTap(formBtn, () => {
    formCluster.hidden = !formCluster.hidden;
  });
  formButtons.forEach((b, i) => bindTap(b, () => {
    tapKey(presetKey(i + 1));
    formCluster.hidden = true;
  }));

  // --- Fingers and the Pencil on the canvas ---

  const swallow = (e) => {
    e.preventDefault();
    e.stopImmediatePropagation();
  };

  // The Pencil is resent as the mouse, carrying the overlay's latched Shift and Attack Ground:
  // the game reads modifiers from every pointer event, so a bare pen event would drop them.
  const penButton = (b) => (b === 2 || b === 5 ? 2 : b === 1 ? 1 : 0);
  const penButtons = (bs) => ((bs & 1) ? 1 : 0) | ((bs & 2 || bs & 32) ? 2 : 0) | ((bs & 4) ? 4 : 0);

  const onPen = (e) => {
    swallow(e);
    if (e.type === 'pointerdown') {
      if (!penDown) {
        // The palm got there first: forget its touches before they become clicks.
        runActions(gestures.reset());
        palms.clear();
      }
      penDown = true;
    } else if (e.type === 'pointerup' || e.type === 'pointercancel') {
      penDown = false;
      palmUntil = performance.now() + PEN_PALM_MS;
    }
    const type = e.type === 'pointercancel' ? 'pointerup' : e.type;
    dispatchPointer({
      event: type,
      x: e.clientX,
      y: e.clientY,
      button: type === 'pointermove' ? -1 : penButton(e.button),
      buttons: type === 'pointerup' ? 0 : penButtons(e.buttons),
    });
  };

  const onCanvasPointerDown = (e) => {
    if (!isActive()) return;
    if (e.pointerType === 'pen') return onPen(e);
    if (e.pointerType !== 'touch') return;
    swallow(e);
    keyboard.hide();
    if (penDown || performance.now() < palmUntil) {
      palms.add(e.pointerId);
      return;
    }
    runActions(gestures.down(e.pointerId, e.clientX, e.clientY, performance.now()));
  };

  const onCanvasPointerMove = (e) => {
    if (!isActive()) return;
    if (e.pointerType === 'pen') return onPen(e);
    if (e.pointerType !== 'touch') return;
    swallow(e);
    if (palms.has(e.pointerId)) return;
    runActions(gestures.move(e.pointerId, e.clientX, e.clientY, performance.now()));
  };

  const onCanvasPointerUp = (e) => {
    if (!isActive()) return;
    if (e.pointerType === 'pen') return onPen(e);
    if (e.pointerType !== 'touch') return;
    swallow(e);
    if (palms.delete(e.pointerId)) return;
    runActions(gestures.up(e.pointerId, e.clientX, e.clientY, performance.now()));
  };

  const onCanvasPointerCancel = (e) => {
    if (!isActive()) return;
    if (e.pointerType === 'pen') return onPen(e);
    if (e.pointerType !== 'touch') return;
    swallow(e);
    if (palms.delete(e.pointerId)) return;
    runActions(gestures.cancel(e.pointerId, performance.now()));
  };

  // Block Safari/mobile scroll, zoom, and compatibility mouse events on the canvas.
  const onCanvasTouchBlock = (e) => {
    if (!isActive()) return;
    swallow(e);
  };

  const syncUi = () => {
    const active = isActive();
    root.hidden = !active;
    if (!active) {
      keyboard.hide();
      releaseAllOverlayKeys();
      // A game over: the next game's units are not these.
      if (following) setFollowing(false);
    } else {
      syncButtonStates();
    }
  };

  const onVisibilityChange = () => {
    if (doc.visibilityState !== 'visible') releaseAllOverlayKeys();
  };

  const onBlur = (e) => {
    // The canvas giving focus to the keyboard's text box is not the page losing focus.
    if (e.target === win) releaseAllOverlayKeys();
  };

  const pointerOpts = { capture: true, passive: false };
  canvas.addEventListener('pointerdown', onCanvasPointerDown, pointerOpts);
  canvas.addEventListener('pointermove', onCanvasPointerMove, pointerOpts);
  canvas.addEventListener('pointerup', onCanvasPointerUp, pointerOpts);
  canvas.addEventListener('pointercancel', onCanvasPointerCancel, pointerOpts);
  canvas.addEventListener('touchstart', onCanvasTouchBlock, pointerOpts);
  canvas.addEventListener('touchmove', onCanvasTouchBlock, pointerOpts);
  canvas.addEventListener('touchend', onCanvasTouchBlock, pointerOpts);
  canvas.addEventListener('touchcancel', onCanvasTouchBlock, pointerOpts);

  doc.addEventListener('visibilitychange', onVisibilityChange);
  win.addEventListener('blur', onBlur);

  let observer = null;
  if (typeof MutationObserver === 'function') {
    observer = new MutationObserver(syncUi);
    for (const id of ['landing', 'report-modal']) {
      const el = doc.getElementById(id);
      if (el) observer.observe(el, { attributes: true, attributeFilter: ['hidden'] });
    }
  }

  syncButtonStates();
  syncUi();

  return {
    enabled: true,
    syncUi,
    destroy() {
      releaseAllOverlayKeys();
      if (deadlineTimer !== null) win.clearTimeout(deadlineTimer);
      if (followPoll !== null) win.clearInterval(followPoll);
      if (detachPoll !== null) win.clearInterval(detachPoll);
      observer?.disconnect();
      keyboard.destroy();
      lassoCanvas.remove();
      previewCanvas.remove();
      if (previewFrame !== null) win.cancelAnimationFrame?.(previewFrame);
      canvas.removeEventListener('pointerdown', onCanvasPointerDown, pointerOpts);
      canvas.removeEventListener('pointermove', onCanvasPointerMove, pointerOpts);
      canvas.removeEventListener('pointerup', onCanvasPointerUp, pointerOpts);
      canvas.removeEventListener('pointercancel', onCanvasPointerCancel, pointerOpts);
      canvas.removeEventListener('touchstart', onCanvasTouchBlock, pointerOpts);
      canvas.removeEventListener('touchmove', onCanvasTouchBlock, pointerOpts);
      canvas.removeEventListener('touchend', onCanvasTouchBlock, pointerOpts);
      canvas.removeEventListener('touchcancel', onCanvasTouchBlock, pointerOpts);
      doc.removeEventListener('visibilitychange', onVisibilityChange);
      doc.removeEventListener('fullscreenchange', syncFullscreen);
      doc.removeEventListener('webkitfullscreenchange', syncFullscreen);
      win.removeEventListener('blur', onBlur);
      root.remove();
    },
  };
}
