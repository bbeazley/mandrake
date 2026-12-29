// Touch, Apple Pencil and on-screen keyboard controls for phones and tablets.
//
// Fingers:  one finger selects (tap, or drag a band) as the left mouse button does (right with
//           `Ord`); two fingers are the camera: drag them like a joystick to move that way (up is
//           forward, sideways also turns the camera that way), or pinch to zoom; a three-finger
//           tap clears the selection.
// Pencil:   the left mouse button, precisely, with hover moving the cursor. While it touches the
//           screen and briefly after, finger touches are ignored, so a resting palm does nothing.
// Buttons:  orbit, modifiers and unit commands, preset groups 1-5 (tap recalls, hold saves) and a
//           keyboard button that brings up the system keyboard for chat and text fields.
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
  stop: control('Space'),
  guard: control('KeyG'),
  shift: control('ShiftLeft', 'Shift', 1),
  clearSelection: control('Backquote'),
  presetModifier: control('AltLeft', 'Alt', 1),
};

export const PRESET_COUNT = 5;
export const presetKey = (n) => control(`Digit${n % 10}`);

// A finger is held back this long before it becomes a mouse press: long enough for a second
// finger to arrive (a camera gesture, not a click), or for the Pencil to show it was a palm.
const TAP_DEFER_MS = 110;
const TAP_SLOP_PX = 10;
const JOYSTICK_DEADZONE_PX = 22;
const PINCH_DEADZONE_PX = 18;
const PINCH_STEP_PX = 24;
const TRIPLE_TAP_MS = 600;
const TRIPLE_SLOP_PX = 30;
const PEN_PALM_MS = 450;
// The game reads the preset modifier and the number once a tick (30 a second): each is held
// long enough to be seen.
const PRESET_STEP_MS = 80;
const PRESET_SAVE_MS = 600;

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

  let mode = options.mode === 'ord' ? 'ord' : 'sel';
  // idle | pending (one finger, nothing sent yet) | single (a mouse button is down) |
  // multi (camera) | triple | cooldown (a gesture ended, waiting for every finger to lift)
  let state = 'idle';
  const pointers = new Map();

  let single = null; // { id, x0, y0, t0, button, buttons, last }
  let multiIds = null;
  let origin = null;
  let pinchAnchor = 0;
  let gesture = null; // null until it is a 'pan' or a 'zoom'
  let pinchAccum = 0;
  let triple = null; // { t0, moved }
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

  const enterMulti = () => {
    multiIds = [...pointers.keys()].slice(0, 2);
    const m = pairMetrics();
    origin = m ? { x: m.cx, y: m.cy } : null;
    pinchAnchor = m ? m.dist : 0;
    gesture = null;
    pinchAccum = 0;
    state = 'multi';
  };

  const leaveMulti = (out) => {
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
          single = { id, x0: x, y0: y, t0: now };
          state = 'pending';
          break;
        case 'pending':
          single = null;
          enterMulti();
          break;
        case 'single':
          releaseSingle(out);
          enterMulti();
          break;
        case 'multi':
          enterTriple(now, out);
          break;
        case 'cooldown':
          if (pointers.size === 2) enterMulti();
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

        if (gesture === null) {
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

        if (gesture === 'pan') {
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
        commitSingle(out);
        releaseSingle(out);
        pointers.delete(id);
        state = 'idle';
        return out;
      }

      if (state === 'single' && id === single.id) {
        if (p.x !== single.last.x || p.y !== single.last.y) {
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
        leaveMulti(out);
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
      leaveMulti(out);
      pointers.clear();
      triple = null;
      state = 'idle';
      return out;
    },
  };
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
  // for everything else. A Pencil tap sends both: the first to come wins.
  let last = { source: null, at: 0 };
  const toggle = (e, source) => {
    e.preventDefault();
    e.stopPropagation();
    const now = Date.now();
    const twin = last.source !== null && last.source !== source && now - last.at < 500;
    last = { source, at: now };
    if (twin) return;
    if (shown()) hide();
    else show();
  };
  button.addEventListener('touchend', (e) => toggle(e, 'touch'), { passive: false });
  button.addEventListener('pointerup', (e) => {
    if (e.pointerType !== 'touch') toggle(e, 'pointer');
  });
  button.addEventListener('pointerdown', (e) => {
    e.preventDefault();
    e.stopPropagation();
  });

  return {
    hide,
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
  doc = globalThis.document,
  win = globalThis.window,
}) {
  if (!enabled || !canvas || !doc || !win) {
    return { enabled: false, syncUi() {}, destroy() {} };
  }

  const gestures = createGestureController({
    mode: 'sel',
    turn: parseTwoFingerTurn(win.location?.search),
  });
  const heldKeys = new Map();
  let shiftLatched = false;
  let atkLatched = false;
  let controlsExpanded = true;
  let deadlineTimer = null;
  const timers = new Set();
  // The Pencil: down, and until when finger touches are taken for a palm.
  let penDown = false;
  let palmUntil = 0;
  const palms = new Set();

  const mods = () => ({
    shiftKey: shiftLatched || heldKeys.has(ACTION_KEYS.shift.code),
    ctrlKey: atkLatched || heldKeys.has(ACTION_KEYS.attackGround.code),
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

  const dispatchPointer = (action) => {
    const m = mods();
    canvas.dispatchEvent(new PointerEvent(action.event, {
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
    }));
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
      ctrlKey: m.ctrlKey,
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
        dispatchPointer(a);
      } else if (a.type === 'key') {
        if (a.event === 'keydown') pressKeySpec(a);
        else if (a.event === 'keyup') releaseKeySpec(a);
        else if (a.event === 'tap') {
          dispatchKey('keydown', a);
          dispatchKey('keyup', a);
        }
      } else if (a.type === 'wheel') {
        dispatchWheel(a.deltaY);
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

  const isActive = () => Boolean(isGameActive() && !isModalOpen());

  const releaseAllOverlayKeys = () => {
    runActions(gestures.reset());
    for (const t of timers) win.clearTimeout(t);
    timers.clear();
    for (const [, spec] of heldKeys) dispatchKey('keyup', spec);
    heldKeys.clear();
    shiftLatched = false;
    atkLatched = false;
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
  const keyboardBtn = makeBtn('⌨', 'Show the keyboard', 'touch-keyboard');
  const orbitLeftBtn = makeBtn('↶ Q', 'Orbit camera left', 'touch-orbit');
  const orbitRightBtn = makeBtn('E ↷', 'Orbit camera right', 'touch-orbit');
  topCluster.append(toggleBtn, keyboardBtn, orbitLeftBtn, orbitRightBtn);

  const bottomLeft = doc.createElement('div');
  bottomLeft.className = 'touch-cluster touch-bottom-left';

  const modeGroup = doc.createElement('div');
  modeGroup.className = 'touch-seg';
  const selBtn = makeBtn('Sel', 'Select mode (left click)', 'touch-seg-btn');
  const ordBtn = makeBtn('Ord', 'Order mode (right click)', 'touch-seg-btn');
  modeGroup.append(selBtn, ordBtn);

  const shiftBtn = makeBtn('Shift', 'Toggle Shift modifier', 'touch-mod');
  bottomLeft.append(modeGroup, shiftBtn);

  const bottomRight = doc.createElement('div');
  bottomRight.className = 'touch-cluster touch-bottom-right';

  const specBtn = makeBtn('Spec', 'Special ability (T)', 'touch-action');
  const atkBtn = makeBtn('Atk', 'Toggle Attack Ground (Ctrl)', 'touch-action');
  const stopBtn = makeBtn('Stop', 'Stop units (Space)', 'touch-action');
  const guardBtn = makeBtn('Guard', 'Guard units (G)', 'touch-action');
  bottomRight.append(specBtn, atkBtn, stopBtn, guardBtn);

  const presetCluster = doc.createElement('div');
  presetCluster.className = 'touch-cluster touch-presets';
  const presetButtons = [];
  for (let n = 1; n <= PRESET_COUNT; n++) {
    const b = makeBtn(String(n), `Preset group ${n}: tap to recall, hold to save`, 'touch-preset');
    presetButtons.push(b);
    presetCluster.append(b);
  }

  root.append(topCluster, bottomLeft, bottomRight, presetCluster);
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

  bindHoldButton(orbitLeftBtn, ACTION_KEYS.orbitLeft);
  bindHoldButton(orbitRightBtn, ACTION_KEYS.orbitRight);
  bindHoldButton(specBtn, ACTION_KEYS.special);
  bindHoldButton(stopBtn, ACTION_KEYS.stop);
  bindHoldButton(guardBtn, ACTION_KEYS.guard);

  // A preset button plays the game's own sequence: the preset modifier (Alt), then the number.
  // Let go of the number soon and the game recalls the group; hold it and it saves the selection
  // as the group. Each step is held long enough for a game tick to see it.
  const bindPresetButton = (btn, n) => {
    const digit = presetKey(n);
    let activeId = null;
    let pressedAt = 0;
    let digitDown = false;
    let releaseWanted = false;
    let savedTimer = null;

    const finish = () => {
      releaseKeySpec(digit);
      digitDown = false;
      later(PRESET_STEP_MS / 2, () => releaseKeySpec(ACTION_KEYS.presetModifier));
    };
    const release = (e) => {
      if (activeId === null || (e?.pointerId !== undefined && e.pointerId !== activeId)) return;
      activeId = null;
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
      releaseWanted = false;
      pressKeySpec(ACTION_KEYS.presetModifier);
      later(PRESET_STEP_MS, () => {
        if (!heldKeys.has(ACTION_KEYS.presetModifier.code)) return;
        pressKeySpec(digit);
        digitDown = true;
        pressedAt = performance.now();
        if (releaseWanted) later(PRESET_STEP_MS, finish);
      });
      savedTimer = later(PRESET_STEP_MS + PRESET_SAVE_MS, () => {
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

  const syncButtonStates = () => {
    const mode = gestures.getMode();
    selBtn.classList.toggle('is-active', mode === 'sel');
    selBtn.setAttribute('aria-pressed', String(mode === 'sel'));
    ordBtn.classList.toggle('is-active', mode === 'ord');
    ordBtn.setAttribute('aria-pressed', String(mode === 'ord'));

    shiftBtn.classList.toggle('is-active', shiftLatched);
    shiftBtn.setAttribute('aria-pressed', String(shiftLatched));
    atkBtn.classList.toggle('is-active', atkLatched);
    atkBtn.setAttribute('aria-pressed', String(atkLatched));

    toggleBtn.textContent = controlsExpanded ? 'Hide' : 'Touch';
    toggleBtn.setAttribute('aria-expanded', String(controlsExpanded));
    toggleBtn.setAttribute('aria-label', controlsExpanded ? 'Hide touch controls' : 'Show touch controls');
    orbitLeftBtn.hidden = !controlsExpanded;
    orbitRightBtn.hidden = !controlsExpanded;
    bottomLeft.hidden = !controlsExpanded;
    bottomRight.hidden = !controlsExpanded;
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
    if (controlsExpanded) releaseAllOverlayKeys();
    controlsExpanded = !controlsExpanded;
  });

  bindTap(selBtn, () => gestures.setMode('sel'));
  bindTap(ordBtn, () => gestures.setMode('ord'));

  bindTap(shiftBtn, () => {
    shiftLatched = !shiftLatched;
    if (shiftLatched) pressKeySpec(ACTION_KEYS.shift);
    else releaseKeySpec(ACTION_KEYS.shift);
  });

  bindTap(atkBtn, () => {
    atkLatched = !atkLatched;
    if (atkLatched) pressKeySpec(ACTION_KEYS.attackGround);
    else releaseKeySpec(ACTION_KEYS.attackGround);
  });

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
      observer?.disconnect();
      keyboard.destroy();
      canvas.removeEventListener('pointerdown', onCanvasPointerDown, pointerOpts);
      canvas.removeEventListener('pointermove', onCanvasPointerMove, pointerOpts);
      canvas.removeEventListener('pointerup', onCanvasPointerUp, pointerOpts);
      canvas.removeEventListener('pointercancel', onCanvasPointerCancel, pointerOpts);
      canvas.removeEventListener('touchstart', onCanvasTouchBlock, pointerOpts);
      canvas.removeEventListener('touchmove', onCanvasTouchBlock, pointerOpts);
      canvas.removeEventListener('touchend', onCanvasTouchBlock, pointerOpts);
      canvas.removeEventListener('touchcancel', onCanvasTouchBlock, pointerOpts);
      doc.removeEventListener('visibilitychange', onVisibilityChange);
      win.removeEventListener('blur', onBlur);
      root.remove();
    },
  };
}
