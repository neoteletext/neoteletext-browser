// The script-side half of the API `nt`'s shared core (script-api.md
// sections 3, 4 and 10; work package F2). It is the body of one function
// that the host runs first in each context's realm, with the tables OP,
// EV, INFO, PROP, POINTER_ACTION, KEY_BIT, DISPATCH, CAUSE, HANDLE, KINDS,
// MIDI and BOUND written in front of it by the host (ops.rs), and the
// sound's device layer (sound.js) after it, so nothing here
// is a global unless it is put on globalThis by name.
//
// It is not trusted: it runs in the script's own realm, and a script can
// change the objects it uses. It only turns the API's objects into flat
// host calls, whole numbers and at most one string or typed array each.
// Every check that matters is the host's, in Rust.

const host = globalThis.__host;
const setDispatch = globalThis.__setDispatch;
const setRejection = globalThis.__setRejection;
delete globalThis.__host;
delete globalThis.__setDispatch;
delete globalThis.__setRejection;
// No shared memory and no threads (departures D13 and D14; DEC-7282 item
// 11): the build has no Atomics, and SharedArrayBuffer is taken away.
delete globalThis.SharedArrayBuffer;
delete globalThis.Atomics;

const TICKS_PER_SECOND = BOUND.TICKS_PER_SECOND;

// What the context is and where it is, read from the host on first use
// and never at the top level, so that the prelude's run holds nothing of
// one page and the script host can start a context from a snapshot taken
// after it (DEC-7699 item 8, TODO-7704 step 3). Each answer is the same
// for the context's whole life.
function once(read) {
  let known = false;
  let value;
  return function () {
    if (!known) {
      value = read();
      known = true;
    }
    return value;
  };
}
const isPage = once(() => host(OP.INFO, INFO.LEVEL) === 2);
// The renderer of the page context's own page; the channel context's
// changes with the page shown, and is read each time (pageNow).
const ownRenderer = once(() => host(OP.INFO, INFO.PAGE_RENDERER));

function domException(message, name) {
  return new DOMException(message, name);
}

// Events (DOM) ----------------------------------------------------------------

// The event types only the host raises: a script cannot dispatch one.
const HOST_TYPES = new Set([
  "keydown", "keyup", "text", "pointerdown", "pointerup", "pointermove", "pointerenter", "pointerleave", "pointercancel",
  "wheel", "focus", "blur", "visibilitychange", "tick", "navigate", "pageshow", "pagehide", "close", "sharedchange",
  "painted", "cycleend", "cue", "ended", "refused", "degraded", "fault", "error", "unhandledrejection",
]);
// The host's kind of event behind each type a thing can be listened to
// for, so that the host is told which things have listeners (LISTEN).
const KIND_OF_TYPE = {
  keydown: EV.KEY_DOWN, keyup: EV.KEY_UP, text: EV.TEXT,
  pointerdown: EV.POINTER, pointerup: EV.POINTER, pointermove: EV.POINTER, pointerenter: EV.POINTER, pointerleave: EV.POINTER, pointercancel: EV.POINTER,
  wheel: EV.WHEEL, focus: EV.FOCUS, blur: EV.BLUR, visibilitychange: EV.VISIBILITY, tick: EV.TICK, navigate: EV.NAVIGATE,
  pageshow: EV.PAGE_SHOW, pagehide: EV.PAGE_HIDE, close: EV.CLOSE, sharedchange: EV.SHARED, painted: EV.PAINTED, cycleend: EV.CYCLE_END,
  cue: EV.SOUND_CUE, ended: EV.SOUND_ENDED, refused: EV.SOUND_REFUSED, degraded: EV.SOUND_REFUSED, fault: EV.FAULT,
};

const trustedEvents = new WeakSet();
const listenersOf = new WeakMap(); // target -> Map(type -> array of records)
const handleOf = new WeakMap(); // target -> the host's handle for it
const parentOf = new WeakMap(); // thing -> the thing its events go to next
const things = new Map(); // handle -> thing
const listenCounts = new Map(); // "handle:kind" -> listeners
let currentScope = null;
// What the dispatch running now has seen: a listener ran; one threw.
let dispatching = { handled: false, threw: false };

class Event {
  #type;
  #cancelable;
  #bubbles;
  #canceled = false;
  #target = null;
  #currentTarget = null;
  #stop = false;
  #stopNow = false;
  #phase = 0;
  #untargeted = false;
  #time;
  constructor(type, init) {
    if (arguments.length < 1) throw new TypeError("an event has a type");
    this.#type = String(type);
    this.#cancelable = !!(init && init.cancelable);
    this.#bubbles = !!(init && init.bubbles);
    this.#time = performanceNow();
  }
  get type() { return this.#type; }
  get target() { return this.#untargeted ? null : this.#target; }
  get currentTarget() { return this.#currentTarget; }
  get srcElement() { return this.#untargeted ? null : this.#target; }
  get cancelable() { return this.#cancelable; }
  get bubbles() { return this.#bubbles; }
  get composed() { return false; }
  get defaultPrevented() { return this.#canceled; }
  get returnValue() { return !this.#canceled; }
  get isTrusted() { return trustedEvents.has(this); }
  get eventPhase() { return this.#phase; }
  get timeStamp() { return this.#time; }
  get cancelBubble() { return this.#stop; }
  set cancelBubble(value) { if (value) this.#stop = true; }
  preventDefault() { if (this.#cancelable) this.#canceled = true; }
  stopPropagation() { this.#stop = true; }
  stopImmediatePropagation() { this.#stop = true; this.#stopNow = true; }
  composedPath() { return this.#currentTarget ? [this.#currentTarget] : []; }
  // The dispatcher's own way in; a script cannot name these.
  static #begin(event, target) { event.#target = target; event.#stop = false; event.#stopNow = false; }
  static #at(event, node, phase) { event.#currentTarget = node; event.#phase = phase; }
  static #stopped(event, now) { return now ? event.#stopNow : event.#stop; }
  static #isDispatching(event) { return event.#phase !== 0; }
  static #untarget(event) { event.#untargeted = true; }
  static {
    eventInternals = { begin: Event.#begin, at: Event.#at, stopped: Event.#stopped, isDispatching: Event.#isDispatching, untarget: Event.#untarget };
  }
}
var eventInternals;
Event.NONE = 0;
Event.CAPTURING_PHASE = 1;
Event.AT_TARGET = 2;
Event.BUBBLING_PHASE = 3;

// An event class whose instances carry the fields `names` from their
// init dictionary, read-only.
function eventClass(name, names, Base) {
  const Class = class extends (Base || Event) {
    constructor(type, init) {
      super(type, init);
      for (const field of names) {
        Object.defineProperty(this, field, { value: init && field in init ? init[field] : FIELD_DEFAULTS[field], enumerable: true });
      }
    }
  };
  Object.defineProperty(Class, "name", { value: name });
  return Class;
}
const FIELD_DEFAULTS = {
  key: "", repeat: false, shiftKey: false, ctrlKey: false, altKey: false, metaKey: false, lost: false,
  data: "", detail: null, pointerId: 0, pointerType: "mouse", isPrimary: true, button: 0, buttons: 0, x: 0, y: 0, localX: 0, localY: 0,
  things: Object.freeze([]), deltaX: 0, deltaY: 0, tick: 0, missed: 0, destination: null, cause: "script", message: "", error: undefined,
  promise: undefined, reason: undefined,
};
const CustomEvent = eventClass("CustomEvent", ["detail"]);
// No `code`, `location` or `keyCode` (departure D18).
const KeyboardEvent = eventClass("KeyboardEvent", ["key", "repeat", "shiftKey", "ctrlKey", "altKey", "metaKey", "lost"]);
// No pressure, size, tilt, screen or client coordinates (departure D19).
const PointerEvent = eventClass("PointerEvent", ["pointerId", "pointerType", "isPrimary", "button", "buttons", "x", "y", "localX", "localY", "things"]);
// The pointer event's fields and the amounts (section 4.2).
const WheelEvent = eventClass("WheelEvent", ["deltaX", "deltaY", "pointerId", "pointerType", "isPrimary", "button", "buttons", "x", "y", "localX", "localY", "things"]);
const NtTextEvent = eventClass("NtTextEvent", ["data"]);
const NtTickEvent = eventClass("NtTickEvent", ["tick", "missed"]);
const NtNavigateEvent = eventClass("NtNavigateEvent", ["destination", "cause"]);
const ErrorEvent = eventClass("ErrorEvent", ["message", "error"]);
const PromiseRejectionEvent = eventClass("PromiseRejectionEvent", ["promise", "reason"]);

// Tells the host that a thing has gained or lost its last listener for a
// kind of event.
function countListener(target, type, by) {
  const handle = handleOf.get(target);
  const kind = KIND_OF_TYPE[type];
  if (handle === undefined || kind === undefined) return;
  const key = handle + ":" + kind;
  const before = listenCounts.get(key) || 0;
  const after = before + by;
  if (after <= 0) listenCounts.delete(key);
  else listenCounts.set(key, after);
  if (before === 0 && after > 0) host(OP.LISTEN, handle, kind, 1);
  if (before > 0 && after <= 0) host(OP.LISTEN, handle, kind, 0);
}

function removeRecord(target, type, record) {
  if (record.removed) return;
  record.removed = true;
  const byType = listenersOf.get(target);
  const list = byType && byType.get(type);
  if (!list) return;
  const index = list.indexOf(record);
  if (index >= 0) list.splice(index, 1);
  countListener(target, type, -1);
}

// A renderer's thing about to be removed (section 3.9, `remove`; section
// 3.3, a scope's end): every listener on it goes first, while the host
// still knows its handle, so that the host is told of each kind it no
// longer has a listener for. Told after, the host would answer the
// handle it had let go with a TypeError (TODO-7955).
function removeListeners(target) {
  const byType = listenersOf.get(target);
  if (byType) for (const [type, list] of Array.from(byType)) for (const record of list.slice()) removeRecord(target, type, record);
  listenersOf.delete(target);
}

// A renderer's thing the host has removed already, and with it what the
// host held of its listeners (a control declared again elsewhere, the
// channel context's things when the page goes): its listeners are only
// forgotten here, and the host is told nothing.
function forgetListeners(target) {
  const byType = listenersOf.get(target);
  if (byType) for (const list of byType.values()) for (const record of list) record.removed = true;
  listenersOf.delete(target);
  const handle = handleOf.get(target);
  if (handle !== undefined) for (const key of Array.from(listenCounts.keys())) if (key.startsWith(handle + ":")) listenCounts.delete(key);
}

class EventTarget {
  addEventListener(type, callback, options) {
    if (callback === null || callback === undefined) return;
    if (typeof callback !== "function" && typeof callback !== "object") throw new TypeError("a listener is a function or an object with handleEvent");
    type = String(type);
    const once = !!(options && typeof options === "object" && options.once);
    const signal = options && typeof options === "object" ? options.signal : undefined;
    if (signal !== undefined && signal !== null) {
      if (!(signal instanceof AbortSignal)) throw new TypeError("signal is an AbortSignal");
      if (signal.aborted) return;
    }
    let byType = listenersOf.get(this);
    if (!byType) listenersOf.set(this, (byType = new Map()));
    let list = byType.get(type);
    if (!list) byType.set(type, (list = []));
    if (list.some((record) => record.callback === callback)) return;
    const record = { callback, once, removed: false };
    // The host is told first: if it refuses (a bound), nothing was added.
    countListener(this, type, 1);
    list.push(record);
    if (signal) onAbort(signal, () => removeRecord(this, type, record));
    if (currentScope) currentScope.listeners.push([this, type, record]);
  }
  removeEventListener(type, callback) {
    type = String(type);
    const byType = listenersOf.get(this);
    const list = byType && byType.get(type);
    if (!list) return;
    const record = list.find((one) => one.callback === callback);
    if (record) removeRecord(this, type, record);
  }
  dispatchEvent(event) {
    if (!(event instanceof Event)) throw new TypeError("dispatchEvent takes an Event");
    // A script cannot forge the host's events (section 3.3).
    if (HOST_TYPES.has(event.type)) throw new TypeError("'" + event.type + "' is an event only the host raises");
    if (eventInternals.isDispatching(event)) throw domException("the event is being dispatched", "InvalidStateError");
    return fire(this, event, event.bubbles);
  }
}

// Calls the listeners of `event` on `target`, then outwards by the
// target's parents when it bubbles. There is no capture phase. A listener
// that throws is reported and the rest still run, as DOM says.
function fire(target, event, bubbles) {
  eventInternals.begin(event, target);
  let node = target;
  let first = true;
  while (node) {
    const byType = listenersOf.get(node);
    const list = byType && byType.get(event.type);
    if (list && list.length) {
      eventInternals.at(event, node, first ? Event.AT_TARGET : Event.BUBBLING_PHASE);
      for (const record of list.slice()) {
        if (record.removed) continue;
        if (record.once) removeRecord(node, event.type, record);
        dispatching.handled = true;
        try {
          if (typeof record.callback === "function") record.callback.call(node, event);
          else record.callback.handleEvent(event);
        } catch (error) {
          report(error);
        }
        if (eventInternals.stopped(event, true)) break;
      }
    }
    if (!bubbles || eventInternals.stopped(event, false)) break;
    node = parentOf.get(node);
    first = false;
  }
  eventInternals.at(event, null, Event.NONE);
  return !event.defaultPrevented;
}

function trusted(event) {
  trustedEvents.add(event);
  return event;
}

// Errors (sections 3.8 and 4.2; departure D26) ---------------------------------

const globalTarget = new EventTarget();
let reporting = false;

function describe(value) {
  try {
    if (value instanceof Error) {
      const stack = typeof value.stack === "string" ? "\n" + value.stack : "";
      return value.name + ": " + value.message + stack;
    }
    if (typeof value === "string") return value;
    const json = JSON.stringify(value);
    return json === undefined ? String(value) : json;
  } catch (error) {
    try { return String(value); } catch (again) { return "a value that cannot be described"; }
  }
}

function logLine(level, text) {
  host(OP.LOG, level, text.length > BOUND.MAX_LOG_CHARS ? text.slice(0, BOUND.MAX_LOG_CHARS) : text);
}

// An exception nobody caught: an `error` event on globalThis, then the
// log unless a listener cancelled it. It counts as a failure either way.
function report(error) {
  dispatching.threw = true;
  if (reporting) {
    logLine(4, "uncaught while reporting an error: " + describe(error));
    return;
  }
  reporting = true;
  let quiet = false;
  try {
    const event = trusted(new ErrorEvent("error", { cancelable: true, message: describe(error), error }));
    quiet = !fire(globalTarget, event, false);
  } finally {
    reporting = false;
  }
  if (!quiet) logLine(4, "uncaught: " + describe(error));
}

setRejection(function (promise, reason) {
  const event = trusted(new PromiseRejectionEvent("unhandledrejection", { cancelable: true, promise, reason }));
  const before = dispatching;
  dispatching = { handled: false, threw: false };
  try {
    return !fire(globalTarget, event, false);
  } finally {
    dispatching = before;
  }
});

// AbortController and AbortSignal (DOM) ----------------------------------------

const signalState = new WeakMap(); // signal -> { aborted, reason, steps }
const MAKE = Symbol("make");

class AbortSignal extends EventTarget {
  constructor(token) {
    if (token !== MAKE) throw new TypeError("an AbortSignal is made by an AbortController");
    super();
    signalState.set(this, { aborted: false, reason: undefined, steps: [] });
  }
  get aborted() { return signalState.get(this).aborted; }
  get reason() { return signalState.get(this).reason; }
  throwIfAborted() { const state = signalState.get(this); if (state.aborted) throw state.reason; }
  static abort(reason) {
    const signal = new AbortSignal(MAKE);
    abortSignal(signal, reason);
    return signal;
  }
  // Rounded up to ticks (departure D16).
  static timeout(milliseconds) {
    const signal = new AbortSignal(MAKE);
    setTimer(() => abortSignal(signal, domException("the operation timed out", "TimeoutError")), milliseconds, [], false);
    return signal;
  }
  static any(signals) {
    const result = new AbortSignal(MAKE);
    for (const signal of signals) {
      if (!(signal instanceof AbortSignal)) throw new TypeError("any takes AbortSignals");
      if (signal.aborted) { abortSignal(result, signal.reason); return result; }
    }
    for (const signal of signals) onAbort(signal, () => abortSignal(result, signal.reason));
    return result;
  }
}

function onAbort(signal, step) {
  signalState.get(signal).steps.push(step);
}

function abortSignal(signal, reason) {
  const state = signalState.get(signal);
  if (state.aborted) return;
  state.aborted = true;
  state.reason = reason === undefined ? domException("the signal was aborted", "AbortError") : reason;
  const steps = state.steps;
  state.steps = [];
  for (const step of steps) step();
  fire(signal, trusted(new Event("abort")), false);
}

class AbortController {
  #signal = new AbortSignal(MAKE);
  get signal() { return this.#signal; }
  abort(reason) { abortSignal(this.#signal, reason); }
}

// Time and chance (section 3.3; departures D12 to D16) -------------------------

function performanceNow() {
  return (host(OP.NOW) * 1000) / TICKS_PER_SECOND;
}

const timers = new Map(); // the host's number -> { callback, args, repeat }

function setTimer(callback, delay, args, repeat) {
  // A string is never compiled: there is no timer that evaluates text.
  if (typeof callback !== "function") throw new TypeError("a timer's handler is a function");
  // HTML's timeout is a WebIDL long: ToInt32, then a negative delay is 0
  // (HTML, timer initialization steps 4 and 5).
  let milliseconds = Number(delay) | 0;
  if (milliseconds < 0) milliseconds = 0;
  // Rounded up to whole ticks; the least is one tick (departure D12).
  let ticks = Math.ceil((milliseconds * TICKS_PER_SECOND) / 1000);
  if (ticks < 1) ticks = 1;
  const id = host(OP.TIMER, ticks, repeat ? 1 : 0);
  timers.set(id, { callback, args, repeat });
  if (currentScope) currentScope.timers.push(id);
  return id;
}

function clearTimer(id) {
  if (typeof id === "number" && timers.delete(id)) host(OP.CANCEL, id);
}

function define(name, value) {
  Object.defineProperty(globalThis, name, { value, writable: true, configurable: true, enumerable: false });
}

define("setTimeout", function setTimeout(callback, delay, ...args) { return setTimer(callback, delay, args, false); });
define("setInterval", function setInterval(callback, delay, ...args) { return setTimer(callback, delay, args, true); });
define("clearTimeout", function clearTimeout(id) { clearTimer(id); });
define("clearInterval", function clearInterval(id) { clearTimer(id); });
const timeOrigin = once(() => Number(host(OP.INFO, INFO.ORIGIN)));
define("performance", Object.freeze({
  // It advances once a tick (departure D13).
  now() { return performanceNow(); },
  // An accessor, as the web's Performance has it.
  get timeOrigin() { return timeOrigin(); },
}));

function inspect(value) {
  return typeof value === "string" ? value : describe(value);
}
function logger(level) {
  return function (...values) { logLine(level, values.map(inspect).join(" ")); };
}
define("console", Object.freeze({ debug: logger(0), log: logger(1), info: logger(2), warn: logger(3), error: logger(4) }));

// JSON-representable values, Date, Map, Set, ArrayBuffer and typed arrays;
// no transfer list (departure D17).
function structuredCloneOf(value, seen) {
  if (value === null || (typeof value !== "object" && typeof value !== "function")) {
    if (typeof value === "symbol") throw domException("a symbol cannot be cloned", "DataCloneError");
    return value;
  }
  if (typeof value === "function") throw domException("a function cannot be cloned", "DataCloneError");
  if (seen.has(value)) return seen.get(value);
  let copy;
  if (value instanceof Date) {
    copy = new Date(value.getTime());
    seen.set(value, copy);
  } else if (value instanceof ArrayBuffer) {
    copy = value.slice(0);
    seen.set(value, copy);
  } else if (ArrayBuffer.isView(value)) {
    const buffer = structuredCloneOf(value.buffer, seen);
    copy = value instanceof DataView ? new DataView(buffer, value.byteOffset, value.byteLength) : new value.constructor(buffer, value.byteOffset, value.length);
    seen.set(value, copy);
  } else if (value instanceof Map) {
    copy = new Map();
    seen.set(value, copy);
    for (const [key, item] of value) copy.set(structuredCloneOf(key, seen), structuredCloneOf(item, seen));
  } else if (value instanceof Set) {
    copy = new Set();
    seen.set(value, copy);
    for (const item of value) copy.add(structuredCloneOf(item, seen));
  } else if (Array.isArray(value)) {
    copy = new Array(value.length);
    seen.set(value, copy);
    for (const key of Object.keys(value)) copy[key] = structuredCloneOf(value[key], seen);
  } else {
    const prototype = Object.getPrototypeOf(value);
    if (prototype !== Object.prototype && prototype !== null) throw domException("the object cannot be cloned", "DataCloneError");
    copy = {};
    seen.set(value, copy);
    for (const key of Object.keys(value)) copy[key] = structuredCloneOf(value[key], seen);
  }
  return copy;
}
define("structuredClone", function structuredClone(value, options) {
  if (options && options.transfer && options.transfer.length) throw domException("nothing can be transferred", "DataCloneError");
  return structuredCloneOf(value, new Map());
});

const INTEGER_ARRAYS = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, BigInt64Array, BigUint64Array];
const HEX = Array.from({ length: 256 }, (_, byte) => (byte + 256).toString(16).slice(1));
// The Web Cryptography standard's two, from the context's cryptographic
// generator, never from Math.random's (departure D15).
define("crypto", Object.freeze({
  getRandomValues(array) {
    if (!INTEGER_ARRAYS.some((Type) => array instanceof Type)) throw domException("getRandomValues takes an integer typed array", "TypeMismatchError");
    if (array.byteLength > BOUND.MAX_RANDOM_BYTES) throw domException("getRandomValues gives at most 65536 bytes a call", "QuotaExceededError");
    new Uint8Array(array.buffer, array.byteOffset, array.byteLength).set(host(OP.RANDOM, array.byteLength));
    return array;
  },
  randomUUID() {
    const bytes = host(OP.RANDOM, 16);
    // Version 4, variant 1 (RFC 9562 section 5.4).
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let text = "";
    for (let index = 0; index < 16; index++) {
      if (index === 4 || index === 6 || index === 8 || index === 10) text += "-";
      text += HEX[bytes[index]];
    }
    return text;
  },
}));

// Scopes (section 3.3) ----------------------------------------------------------

// A scope made inside another is one of the things made during it, so it
// ends with it: the scopes inside first, deepest first, then its own.
function endScope(record) {
  if (record.ended) return;
  record.ended = true;
  while (record.inner.length > 0) endScope(record.inner.pop());
  if (record.outer && !record.outer.ended) record.outer.inner.splice(record.outer.inner.indexOf(record), 1);
  for (const [target, type, listener] of record.listeners) removeRecord(target, type, listener);
  for (const id of record.timers) timers.delete(id);
  for (const end of record.ends) end();
  // The host removes everything of the scope it holds: its timers, and
  // the things later parts of the API add.
  host(OP.SCOPE_END, record.id);
}

class Scope {
  #record;
  constructor(record) { this.#record = record; }
  end() { endScope(this.#record); }
}

// nt (section 3.3) ----------------------------------------------------------------

function utf8Length(text) {
  let bytes = 0;
  for (const character of text) {
    const point = character.codePointAt(0);
    bytes += point < 0x80 ? 1 : point < 0x800 ? 2 : point < 0x10000 ? 3 : 4;
  }
  return bytes;
}

function whole(value, fallback, name) {
  if (value === undefined) return fallback;
  if (typeof value !== "number" || !Number.isInteger(value)) throw new TypeError(name + " is a whole number");
  return value;
}

function destinationOf(target) {
  const page = /^([1-8][0-9A-Fa-f]{2})(?:\/([0-9A-Fa-f]{4}))?$/.exec(target);
  return Object.freeze(page ? { url: null, number: page[1].toUpperCase(), subpage: page[2] ? page[2].toUpperCase() : null } : { url: target, number: null, subpage: null });
}

const CAUSE_NAMES = { [CAUSE.SCRIPT]: "script", [CAUSE.LINK]: "link", [CAUSE.KEY]: "key", [CAUSE.BROWSER]: "browser" };
// A renderer by the code the messages give it (protocol::script::Renderer).
const RENDERER_NAMES = { 1: "teletext", 2: "regis", 3: "naplps" };

function pageNow() {
  const number = host(OP.INFO, INFO.PAGE_NUMBER);
  if (number === undefined) return null;
  const subpage = host(OP.INFO, INFO.PAGE_SUBPAGE);
  const url = host(OP.INFO, INFO.PAGE_URL);
  // The query of the address the page was opened at, without its `?`,
  // which the decoder puts on the page's address (TODO-7851).
  const mark = url.indexOf("?");
  const page = {
    number,
    subpage: subpage === undefined ? null : subpage,
    url,
    query: mark < 0 ? "" : url.slice(mark + 1),
    renderer: host(OP.INFO, INFO.PAGE_RENDERER),
  };
  Object.defineProperty(page, "title", {
    enumerable: true,
    get() { return host(OP.INFO, INFO.PAGE_TITLE); },
    // Only the page context may; the host refuses the channel context's.
    set(value) { host(OP.TITLE, String(value)); },
  });
  return Object.freeze(page);
}
// The page context's page never changes; the channel context's is the
// page shown now, read when it is asked for.
const ownPage = once(pageNow);

const channel = once(() => Object.freeze({ url: host(OP.INFO, INFO.CHANNEL_URL), title: host(OP.INFO, INFO.CHANNEL_TITLE) }));
const version = once(() => host(OP.INFO, INFO.VERSION));

const keys = Object.freeze({
  down(name) { return host(OP.KEY_STATE, 0, String(name)) === 1; },
  pressed(name) { return host(OP.KEY_STATE, 1, String(name)) === 1; },
});

const shared = Object.freeze({
  get(key) {
    const text = host(OP.SHARED_GET, String(key));
    return text === undefined ? undefined : JSON.parse(text);
  },
  set(key, value) {
    key = String(key);
    const json = JSON.stringify(value);
    if (json === undefined) throw new TypeError("a shared value is something JSON can hold");
    host(OP.SHARED_SET, utf8Length(key), key + json);
  },
  delete(key) { host(OP.SHARED_DELETE, String(key)); },
  keys() { return JSON.parse(host(OP.SHARED_KEYS)); },
});

// Sound files and streams (section 3.5.8). A load's and a stream's
// numbers are the host's; events 23 and 24 answer them.
const STREAM_PAUSED = 1;
const LOAD_RESULT = { LOADED: 0, FAILED: 1, REFUSED: 2, BOUND: 3, CANCELLED: 4 };
const STREAM_STATE = { METADATA: 1, PLAYING: 2, WAITING: 3, PAUSED: 4, SEEKED: 5, PROGRESS: 6, ENDED: 7, FAILED: 8, STOPPED: 9, RATE_CHANGED: 10 };
const STREAM_CONTROL = { PLAY: 1, PAUSE: 2, SEEK: 3, STOP: 4, GAIN: 5, RATE: 6 };
const STATE_SCALE = 256;
const loading = new Map(); // load -> { name, resolve, reject, promise }
const loadedFiles = new Map(); // name -> SoundFile
const streamsOpen = new Map(); // stream -> SoundStream

class SoundFile {
  #load;
  #byLabel;
  constructor(name, load, sounds) {
    this.#load = load;
    this.#byLabel = new Map(sounds.map((one) => [one.label, one.handle]));
    Object.defineProperty(this, "name", { value: name, enumerable: true });
    Object.defineProperty(this, "sounds", { value: Object.freeze(sounds.map((one) => Object.freeze(one))), enumerable: true });
    Object.freeze(this);
  }
  handle(label) { return this.#byLabel.get(String(label)); }
  release() {
    if (loadedFiles.get(this.name) !== this) return;
    loadedFiles.delete(this.name);
    host(OP.SOUND_RELEASE, this.#load);
  }
}

// A playback rate as the host carries it, in whole hundredths (section
// 3.5.9; DEC-8300 item 5): a number that is not finite is a TypeError,
// and the host refuses one past MIN_STREAM_RATE or MAX_STREAM_RATE.
function streamRate(value) {
  if (typeof value !== "number" || !Number.isFinite(value)) throw new TypeError("a playback rate is a finite number");
  return Math.round(value * BOUND.STREAM_RATE_UNIT);
}

class SoundStream extends EventTarget {
  #id;
  #closed = false;
  #gain;
  #rate;
  // The decoded spans' peaks the decoder reported (event 26), -1 where
  // none was, and the milliseconds a span covers (section 3.5.9; DEC-8300
  // item 7): at most STREAM_PEAK_SPANS, in the script's own memory.
  #peaks = null;
  #spanMs = 0;
  #seekTo = null;
  #state = { label: "", duration: NaN, currentTime: 0, buffered: 0, paused: true, ended: false };
  constructor(id, name, gain, paused, rate) {
    super();
    this.#id = id;
    this.#gain = gain;
    this.#rate = rate;
    this.#state.paused = paused;
    Object.defineProperty(this, "name", { value: name, enumerable: true });
  }
  get label() { return this.#state.label; }
  get duration() { return this.#state.duration; }
  get currentTime() { return this.#state.currentTime; }
  get buffered() { return this.#state.buffered; }
  get paused() { return this.#state.paused; }
  get ended() { return this.#state.ended; }
  get gain() { return this.#gain; }
  set gain(value) {
    const gain = whole(value, undefined, "gain");
    this.#open();
    host(OP.STREAM_CONTROL, this.#id, STREAM_CONTROL.GAIN, gain);
    this.#gain = gain;
  }
  get playbackRate() { return this.#rate / BOUND.STREAM_RATE_UNIT; }
  // Section 3.5.9: count values for the span from `from` to `to`, each the
  // highest decoded peak in its share, -1 where none of it was decoded; a
  // share narrower than a span reads its span's.
  peaks(from, to, count) {
    const duration = this.#state.duration;
    if (Number.isNaN(duration)) throw domException("the stream's duration is not known until loadedmetadata", "InvalidStateError");
    const start = whole(from, undefined, "from");
    const end = whole(to, undefined, "to");
    const shares = whole(count, undefined, "count");
    if (shares < 1 || shares > BOUND.MAX_STREAM_PEAKS) throw new RangeError("MAX_STREAM_PEAKS: peaks gives 1 to " + BOUND.MAX_STREAM_PEAKS + " values, not " + shares);
    if (start < 0 || start >= end || end > duration) throw new RangeError("a span of peaks is from 0 to before its end, which is at most the duration " + duration + ", not " + start + " to " + end);
    const out = new Int16Array(shares).fill(-1);
    const held = this.#peaks;
    if (held === null) return out;
    const width = (end - start) / shares;
    for (let share = 0; share < shares; share += 1) {
      const first = Math.floor((start + share * width) / this.#spanMs);
      const last = Math.max(first, Math.ceil((start + (share + 1) * width) / this.#spanMs) - 1);
      let best = -1;
      for (let span = first; span <= last && span < held.length; span += 1) best = Math.max(best, held[span]);
      out[share] = best;
    }
    return out;
  }
  set playbackRate(value) {
    const rate = streamRate(value);
    this.#open();
    host(OP.STREAM_CONTROL, this.#id, STREAM_CONTROL.RATE, rate);
    this.#rate = rate;
  }
  #open() {
    if (this.#closed) throw domException("the stream was stopped or failed", "InvalidStateError");
  }
  play() {
    this.#open();
    host(OP.STREAM_CONTROL, this.#id, STREAM_CONTROL.PLAY, 0);
    this.#state.paused = false;
    this.#state.ended = false;
  }
  pause() {
    this.#open();
    host(OP.STREAM_CONTROL, this.#id, STREAM_CONTROL.PAUSE, 0);
    this.#state.paused = true;
  }
  seek(milliseconds) {
    this.#open();
    let place = Math.max(0, whole(milliseconds, undefined, "a place"));
    if (!Number.isNaN(this.#state.duration)) place = Math.min(place, this.#state.duration);
    host(OP.STREAM_CONTROL, this.#id, STREAM_CONTROL.SEEK, place);
    this.#state.currentTime = place;
    this.#state.ended = false;
  }
  stop() {
    if (this.#closed) return;
    this.#closed = true;
    streamsOpen.delete(this.#id);
    host(OP.STREAM_CONTROL, this.#id, STREAM_CONTROL.STOP, 0);
  }
  // The decoder's peaks of the stream (event 26): kept, the higher of two
  // reports of one span, then the stream's progress.
  static fed(stream, first, spanMs, bytes) {
    const duration = stream.#state.duration;
    if (stream.#peaks === null || stream.#spanMs !== spanMs) {
      const spans = Number.isNaN(duration) ? BOUND.STREAM_PEAK_SPANS : Math.ceil(duration / spanMs);
      stream.#peaks = new Int16Array(Math.min(BOUND.STREAM_PEAK_SPANS, Math.max(1, spans))).fill(-1);
      stream.#spanMs = spanMs;
    }
    const held = stream.#peaks;
    for (let index = 0; index < bytes.length && first + index < held.length; index += 1) {
      held[first + index] = Math.max(held[first + index], bytes[index]);
    }
  }
  // The decoder's report of the stream (event 24).
  static reported(stream, state, position, duration, buffered, label) {
    const held = stream.#state;
    held.currentTime = position;
    held.buffered = buffered;
    if (duration >= 0) held.duration = duration;
    let type = null;
    switch (state) {
      case STREAM_STATE.METADATA: held.label = label || ""; type = "loadedmetadata"; break;
      case STREAM_STATE.PLAYING: held.paused = false; held.ended = false; type = "playing"; break;
      case STREAM_STATE.WAITING: type = "waiting"; break;
      case STREAM_STATE.PAUSED: held.paused = true; type = "pause"; break;
      case STREAM_STATE.SEEKED: held.paused = false; type = "seeked"; break;
      case STREAM_STATE.PROGRESS: type = "timeupdate"; break;
      case STREAM_STATE.ENDED: held.ended = true; held.paused = true; type = "ended"; break;
      case STREAM_STATE.FAILED: stream.#closed = true; streamsOpen.delete(stream.#id); type = "error"; break;
      case STREAM_STATE.STOPPED: stream.#closed = true; streamsOpen.delete(stream.#id); break;
      case STREAM_STATE.RATE_CHANGED: type = "ratechange"; break;
      default: break;
    }
    return type;
  }
}

// Well-formed UTF-8, as the decoder writes a label, as text: the core
// has no TextDecoder of its own (that is the web part's).
function utf8Text(bytes) {
  let text = "";
  for (let at = 0; at < bytes.length;) {
    const first = bytes[at];
    const extra = first >= 0xf0 ? 3 : first >= 0xe0 ? 2 : first >= 0xc0 ? 1 : 0;
    let point = extra === 0 ? first : first & (0x3f >> extra);
    for (let more = 1; more <= extra; more += 1) point = (point << 6) | (bytes[at + more] & 0x3f);
    text += String.fromCodePoint(point);
    at += extra + 1;
  }
  return text;
}

function soundLoaded(load, result, count, payload) {
  const pending = loading.get(load);
  if (!pending) return 0;
  loading.delete(load);
  if (result === LOAD_RESULT.LOADED) {
    const bytes = payload ? new Uint8Array(payload) : new Uint8Array(0);
    const sounds = [];
    let at = 0;
    // Each sound: its handle, its duration (four bytes), its codec, its
    // variant, whether it is local, then its label's length and its label.
    const FIXED = 9;
    for (let index = 0; index < count && at + FIXED <= bytes.length; index += 1) {
      const handle = bytes[at];
      const duration = ((bytes[at + 1] << 24) | (bytes[at + 2] << 16) | (bytes[at + 3] << 8) | bytes[at + 4]) >>> 0;
      const kind = devices.kindName(bytes[at + 5], bytes[at + 6]);
      const local = bytes[at + 7] === 1;
      const length = bytes[at + 8];
      const label = utf8Text(bytes.subarray(at + FIXED, at + FIXED + length));
      at += FIXED + length;
      sounds.push({ handle, label, duration, kind, local });
    }
    const file = new SoundFile(pending.name, load, sounds);
    loadedFiles.set(pending.name, file);
    pending.resolve(file);
  } else if (result === LOAD_RESULT.BOUND) {
    pending.reject(new RangeError((payload || "a bound") + ": the sound file was not loaded"));
  } else if (result === LOAD_RESULT.CANCELLED) {
    pending.reject(domException("the load was released, or its context ended", "AbortError"));
  } else {
    pending.reject(new TypeError("the sound file " + pending.name + " could not be loaded"));
  }
  return DISPATCH.HANDLED;
}

function streamPeaks(id, first, spanMs, payload) {
  const stream = streamsOpen.get(id);
  if (!stream || spanMs <= 0) return 0;
  SoundStream.fed(stream, first, spanMs, payload ? new Uint8Array(payload) : new Uint8Array(0));
  dispatching = { handled: false, threw: false };
  fire(stream, trusted(new Event("progress")), false);
  return (dispatching.handled ? DISPATCH.HANDLED : 0) | (dispatching.threw ? DISPATCH.THREW : 0);
}

function streamState(first, position, duration, buffered, label) {
  const stream = streamsOpen.get(first % STATE_SCALE);
  if (!stream) return 0;
  const type = SoundStream.reported(stream, Math.floor(first / STATE_SCALE), position, duration, buffered, label);
  if (type === null) return 0;
  dispatching = { handled: false, threw: false };
  fire(stream, trusted(new Event(type)), false);
  return (dispatching.handled ? DISPATCH.HANDLED : 0) | (dispatching.threw ? DISPATCH.THREW : 0);
}

// The port the device layer reaches the host through (sound.js; rdm
// TODO-7883): the only place it meets the script host's operations.
const soundPort = Object.freeze({
  kinds: KINDS,
  midi: MIDI,
  bounds: BOUND,
  synth6581Addresses: synth6581_ADDRESS,
  synth80Presets: synth80_PRESET_TONES,
  play(channel, sound, gain, flags, fade, duck, at) { return host(OP.SOUND_PLAY, channel, sound, gain, flags, fade, duck, at); },
  stop(channel, fade, at) { host(OP.SOUND_STOP, channel, fade, at); },
  gain(channel, gain, fade, at) { host(OP.SOUND_GAIN, channel, gain, fade, at); },
  start(channel, code, variant, gain, fade, duck, option, split, at, setup) {
    return host(OP.SYNTH_START, channel, code, variant, gain, fade, duck, option, split, at, setup);
  },
  send(local, messages, at) {
    const [first, ...more] = messages;
    if (more.length === 0) return host(OP.SYNTH_MIDI, local, first[0], first[1], first[2], at);
    const rest = new Uint8Array(more.length * 3);
    more.forEach((message, index) => {
      for (const [place, value] of message.entries()) {
        if (!Number.isInteger(value) || value < 0 || value > 0xff) throw new RangeError("MAX_MIDI_DATA: a MIDI data byte is 0 to " + BOUND.MAX_MIDI_DATA);
        rest[index * 3 + place] = value;
      }
    });
    return host(OP.SYNTH_MIDI, local, first[0], first[1], first[2], at, rest);
  },
  note(local, channel, key, velocity, length, at) { host(OP.SYNTH_NOTE, local, channel, key, velocity, length, at); },
  message(local, form, channel, at, bytes) { host(OP.SYNTH_SYSEX, local, form, channel, at, bytes); },
  end(local, fade, at) { host(OP.SYNTH_STOP, local, fade, at); },
  clear(local) { host(OP.SOUND_CLEAR, local); },
  watch(list) { host(OP.SOUND_WATCH, list); },
  watched(index) { return host(OP.SOUND_WATCH, index); },
  used() { return host(OP.SOUND_BUDGET); },
  pack(code, variant, bytes) { return host(OP.PATCH_PACK, code, variant, bytes); },
  unpack(code, variant, bytes) { return host(OP.PATCH_UNPACK, code, variant, bytes); },
  now: performanceNow,
  hidden() { return host(OP.INFO, INFO.HIDDEN) === 1; },
  // The clocks' pump runs at every tick, outside any scope: one scope's
  // end must not stop the clocks of the others (section 3.5.3).
  every(callback) {
    const id = host(OP.TIMER, 1, 1);
    timers.set(id, { callback, args: [], repeat: true });
    return id;
  },
  cancel(timer) { clearTimer(timer); },
  kindOfSound(handle) {
    for (const file of loadedFiles.values()) for (const one of file.sounds) if (one.handle === handle) return one.kind;
    return null;
  },
});
const devices = soundDevices(soundPort);

// The audio API's limits card (section 3.5.15; DEC-8301 item 6).
const soundLimits = Object.freeze(Object.assign({}, AU_LIMITS));

class NtSound extends EventTarget {
  get channels() { return devices.channels; }
  get limits() { return soundLimits; }
  get kinds() { return devices.kinds; }
  get budget() { return devices.budget; }
  get patch() { return devices.patch; }
  clock(options) { return devices.clock(options); }
  load(name) {
    const text = String(name);
    const held = loadedFiles.get(text);
    if (held) return Promise.resolve(held);
    for (const pending of loading.values()) if (pending.name === text) return pending.promise;
    let load;
    try {
      load = host(OP.SOUND_LOAD, text);
    } catch (error) {
      return Promise.reject(error);
    }
    const pending = { name: text };
    pending.promise = new Promise((resolve, reject) => { pending.resolve = resolve; pending.reject = reject; });
    loading.set(load, pending);
    return pending.promise;
  }
  stream(channel, name, options) {
    const o = options || {};
    const text = String(name);
    const gain = whole(o.gain, BOUND.MAX_GAIN, "gain");
    const paused = !!o.paused;
    const rate = o.playbackRate === undefined ? BOUND.STREAM_RATE_UNIT : streamRate(o.playbackRate);
    const id = host(OP.STREAM_OPEN, whole(channel, undefined, "channel"), Math.max(0, whole(o.from, 0, "from")), gain, paused ? STREAM_PAUSED : 0, rate, text);
    const stream = new SoundStream(id, text, gain, paused, rate);
    streamsOpen.set(id, stream);
    return stream;
  }
}
const sound = new NtSound();
handleOf.set(sound, HANDLE.SOUND);
Object.freeze(sound);

// The renderer of the page shown: the context's own page's for the page
// context, which never changes, and whichever is shown now for the
// channel context.
function renderer() {
  return isPage() ? ownRenderer() : host(OP.INFO, INFO.PAGE_RENDERER);
}
// A page context has the API of its own page's renderer and no other; a
// channel context has teletext's and ReGIS's for whatever page is shown,
// where the host refuses its calls while that page is not of their
// renderer (section 3.1: renderer state belongs to the page).
function teletextNow() {
  return !isPage() || ownRenderer() === "teletext" ? teletextApi : undefined;
}
function regisNow() {
  if (isPage() && ownRenderer() !== "regis") return undefined;
  if (core.regisListen) core.regisListen();
  return core.regis;
}
// The components are the page context's; on a ReGIS page they are the
// host's drawings, whose commit may be refused as a script's may.
function uiNow() {
  if (!isPage()) return undefined;
  if (ownRenderer() === "regis" && core.regisListen) core.regisListen();
  return uiApi;
}

// The text tools (section 3.10; operations 400 to 402): runs of one
// character set, widths in the renderer's own unit and line breaks, with
// offsets in UTF-16 code units, worked out by the host with the
// renderer's own encoder.
const text = Object.freeze({
  runs(string, options) {
    // Section 10.2's document: the text and, of the options, the
    // language alone (runs are the teletext encoder's).
    const document = { text: String(string) };
    if (options !== undefined) {
      if (options === null || typeof options !== "object") throw new TypeError("the options are an object");
      for (const name of Object.keys(options)) if (name !== "language") throw new TypeError("runs' options have no member " + JSON.stringify(name) + "; they have language");
      if (options.language !== undefined) document.language = options.language;
    }
    const bytes = host(OP.TEXT_RUNS, JSON.stringify(document));
    return new Int32Array(bytes.slice().buffer);
  },
  measure(strings, options) {
    const list = Array.from(strings, String);
    const bytes = host(OP.TEXT_MEASURE, JSON.stringify(options === undefined ? { strings: list } : { strings: list, options }));
    // A copy starts at offset 0, aligned for the wider array; WebAssembly
    // is little-endian, as the host writes the numbers.
    return new Float64Array(bytes.slice().buffer);
  },
  wrap(string, width, options) {
    const document = { text: String(string), width: Number(width) };
    if (options !== undefined) document.options = options;
    const bytes = host(OP.TEXT_WRAP, JSON.stringify(document));
    return new Int32Array(bytes.slice().buffer);
  },
});

class Nt extends EventTarget {
  get version() { return version(); }
  get level() { return isPage() ? "page" : "channel"; }
  get hidden() { return host(OP.INFO, INFO.HIDDEN) === 1; }
  get channel() { return channel(); }
  get page() { return isPage() ? ownPage() : pageNow(); }
  get keys() { return keys; }
  get pointer() {
    const [dotX, dotY, buttons, inside, handle] = host(OP.POINTER_STATE).split(",").map(Number);
    // Section 3.4: in the renderer's own coordinates, as section 4.4 gives
    // them; on a NAPLPS page the unit screen's point, y up, not the host's
    // dot (TODO-7969 did this for the events). A pointer the host has no
    // place for is all zero, as section 3.4 says.
    const known = inside === 1 || dotX !== 0 || dotY !== 0;
    const { x, y } = known && renderer() === "naplps" ? naplpsUnitPlace(dotX, dotY, null) : { x: dotX, y: dotY };
    return { x, y, buttons, inside: inside === 1, target: things.get(handle) || null };
  }
  get shared() { return shared; }
  get sound() { return sound; }
  get text() { return text; }
  get naplps() { return naplpsNow(); }
  get teletext() { return teletextNow(); }
  get ui() { return uiNow(); }
  get regis() { return regisNow(); }
  now() { return host(OP.NOW); }
  navigate(target) {
    if (typeof target !== "string") throw new TypeError("a navigation's target is a string");
    // The script's own handlers hear it first and may cancel it.
    const event = trusted(new NtNavigateEvent("navigate", { cancelable: true, destination: destinationOf(target), cause: "script" }));
    if (fire(this, event, false)) host(OP.NAVIGATE, target);
  }
  scope(fn) {
    if (typeof fn !== "function") throw new TypeError("scope takes a function");
    const outer = currentScope;
    const record = { id: host(OP.SCOPE_BEGIN), listeners: [], timers: [], ends: [], inner: [], outer, ended: false };
    if (outer) outer.inner.push(record);
    currentScope = record;
    try {
      fn();
    } finally {
      currentScope = outer;
      host(OP.SCOPE_LEAVE, record.id);
    }
    return new Scope(record);
  }
  budget() { return JSON.parse(host(OP.BUDGET)); }
  log(...values) { logLine(1, values.map(inspect).join(" ")); }
}
const nt = new Nt();
handleOf.set(nt, HANDLE.NT);
Object.freeze(Nt.prototype);
Object.freeze(nt);
Object.defineProperty(globalThis, "nt", { value: nt, enumerable: true });

// globalThis hears `error` and `unhandledrejection`, as a worker's global
// does (departure D26).
define("addEventListener", function addEventListener(type, callback, options) { globalTarget.addEventListener(type, callback, options); });
define("removeEventListener", function removeEventListener(type, callback) { globalTarget.removeEventListener(type, callback); });
define("dispatchEvent", function dispatchEvent(event) { return globalTarget.dispatchEvent(event); });
define("reportError", function reportError(error) { report(error); });
for (const [name, value] of Object.entries({
  Event, EventTarget, CustomEvent, KeyboardEvent, PointerEvent, WheelEvent, NtTextEvent, NtTickEvent, NtNavigateEvent, ErrorEvent, PromiseRejectionEvent,
  AbortController, AbortSignal,
})) {
  define(name, value);
}

// The host's events (section 10.3) ---------------------------------------------

const POINTER_TYPES = {
  [POINTER_ACTION.DOWN]: "pointerdown", [POINTER_ACTION.UP]: "pointerup", [POINTER_ACTION.MOVE]: "pointermove",
  [POINTER_ACTION.ENTER]: "pointerenter", [POINTER_ACTION.LEAVE]: "pointerleave", [POINTER_ACTION.CANCEL]: "pointercancel",
};
const POINTER_KINDS = ["mouse", "touch", "pen", "mouse"];

function withFields(event, fields) {
  for (const name of Object.keys(fields)) Object.defineProperty(event, name, { value: fields[name], enumerable: true });
  return event;
}

function keyEvent(type, bits, key, cancelable) {
  const last = !!(bits & KEY_BIT.REPEAT_OR_LOST);
  return new KeyboardEvent(type, {
    cancelable, key,
    shiftKey: !!(bits & KEY_BIT.SHIFT), ctrlKey: !!(bits & KEY_BIT.CTRL), altKey: !!(bits & KEY_BIT.ALT), metaKey: !!(bits & KEY_BIT.META),
    repeat: type === "keydown" && last, lost: type === "keyup" && last,
  });
}

// One event from the host: builds the DOM event, dispatches it, and
// answers with the DISPATCH bits.
function dispatch(kind, a, b, c, d, payload) {
  let event = null;
  let target = nt;
  let bubbles = false;
  let ui = null;
  switch (kind) {
    case EV.TICK:
      event = new NtTickEvent("tick", { tick: a, missed: b });
      break;
    case EV.KEY_DOWN:
      event = keyEvent("keydown", a, payload, true);
      ui = core.ui.key(kind, a, b, payload);
      break;
    case EV.KEY_UP:
      event = keyEvent("keyup", a, payload, false);
      break;
    case EV.TEXT:
      event = new NtTextEvent("text", { data: payload });
      ui = core.ui.key(kind, a, b, payload);
      break;
    case EV.POINTER: {
      const action = a & 15;
      const type = POINTER_TYPES[action];
      if (!type) return 0;
      // What was hit may be a part of a component, which is then the
      // target (section 8).
      if (!things.has(d) && d !== HANDLE.NT) ui = core.ui.pointer(d, action);
      const thing = things.get(d) || (ui && ui.target) || null;
      const more = payload || [];
      const under = [];
      if (thing) under.push(thing);
      for (let index = 4; index < more.length; index++) {
        const other = things.get(more[index]);
        if (other) under.push(other);
      }
      // Section 4.4: each renderer's own coordinates, the same at every
      // target on the event's path; on a NAPLPS page the unit screen's
      // point, y up, not the host's dot (TODO-7969).
      const place = renderer() === "naplps" ? naplpsUnitPlace(b, c, thing) : { x: b, y: c, localX: more[2] | 0, localY: more[3] | 0 };
      event = new PointerEvent(type, {
        cancelable: action === POINTER_ACTION.DOWN || action === POINTER_ACTION.UP,
        pointerId: more[0] | 0, buttons: more[1] | 0, localX: place.localX, localY: place.localY,
        button: (a >> 4) & 15, pointerType: POINTER_KINDS[(a >> 8) & 3], isPrimary: !!(a & 1024), x: place.x, y: place.y, things: Object.freeze(under),
      });
      // Section 4.2: on a teletext page the pointer's place is a cell,
      // which the event also names as its row and column.
      if (renderer() === "teletext") {
        Object.defineProperty(event, "row", { value: c, enumerable: true });
        Object.defineProperty(event, "column", { value: b, enumerable: true });
      }
      if (thing) target = thing;
      // Presses, releases and moves go outwards from the thing to nt;
      // enter, leave and cancel are the thing's alone.
      bubbles = action === POINTER_ACTION.DOWN || action === POINTER_ACTION.UP || action === POINTER_ACTION.MOVE;
      break;
    }
    case EV.WHEEL: {
      const thing = things.get(c) || null;
      // Section 4.2: the pointer event's fields, its place in the
      // renderer's own coordinates as a pointer event has it (section 4.4),
      // and the amounts in wheel steps with their fractions, sent in
      // 1/120ths of a step (TODO-7978 item 2).
      const [pointerId, dotX, dotY, localX, localY] = payload || [];
      const place = renderer() === "naplps" ? naplpsUnitPlace(dotX | 0, dotY | 0, thing) : { x: dotX | 0, y: dotY | 0, localX: localX | 0, localY: localY | 0 };
      event = new WheelEvent("wheel", {
        deltaX: a / BOUND.WHEEL_UNITS_PER_LINE, deltaY: b / BOUND.WHEEL_UNITS_PER_LINE,
        pointerId: pointerId | 0, pointerType: "mouse", isPrimary: true, x: place.x, y: place.y, localX: place.localX, localY: place.localY,
        things: Object.freeze(thing ? [thing] : []),
      });
      if (renderer() === "teletext") {
        Object.defineProperty(event, "row", { value: dotY | 0, enumerable: true });
        Object.defineProperty(event, "column", { value: dotX | 0, enumerable: true });
      }
      if (thing) target = thing;
      bubbles = true;
      break;
    }
    case EV.FOCUS:
      event = new Event("focus");
      break;
    case EV.BLUR:
      event = new Event("blur");
      break;
    case EV.VISIBILITY:
      event = new Event("visibilitychange");
      break;
    case EV.TIMER: {
      const timer = timers.get(a);
      if (!timer) return 0;
      if (!timer.repeat) timers.delete(a);
      dispatching.handled = true;
      try {
        timer.callback(...timer.args);
      } catch (error) {
        report(error);
      }
      return DISPATCH.HANDLED | (dispatching.threw ? DISPATCH.THREW : 0);
    }
    case EV.NAVIGATE:
      event = new NtNavigateEvent("navigate", { cancelable: a !== CAUSE.BROWSER, destination: destinationOf(payload || ""), cause: CAUSE_NAMES[a] || "browser" });
      break;
    case EV.PAGE_SHOW:
      event = withFields(new Event("pageshow"), {
        page: Object.freeze({ number: (a + 0x1000).toString(16).slice(1).toUpperCase(), subpage: b <= 0 ? null : (b + 0x10000).toString(16).slice(1).toUpperCase(), url: payload || "", renderer: RENDERER_NAMES[c] || "teletext" }),
      });
      break;
    case EV.PAGE_HIDE:
      // What a renderer's part drew for the channel context goes with
      // the page (section 3.1), before a listener hears of it.
      for (const hidden of core.pageHides) hidden();
      {
        // Section 4.2: the same fields as pageshow. The host holds the
        // page shown until the next is, so this is the page left.
        const left = pageNow();
        event = withFields(new Event("pagehide"), {
          page: Object.freeze({
            number: (a + 0x1000).toString(16).slice(1).toUpperCase(), subpage: b <= 0 ? null : (b + 0x10000).toString(16).slice(1).toUpperCase(),
            url: left ? left.url : "", renderer: left ? left.renderer : "teletext",
          }),
        });
      }
      break;
    case EV.CLOSE:
      event = new Event("close");
      break;
    case EV.SHARED:
      event = withFields(new Event("sharedchange"), { key: payload });
      break;
    case EV.PAINTED:
    case EV.CYCLE_END:
      target = things.get(a);
      if (!target) return 0;
      event = new Event(kind === EV.PAINTED ? "painted" : "cycleend");
      break;
    case EV.SOUND_CUE:
      target = sound;
      event = withFields(new Event("cue"), { channel: a, cue: b });
      break;
    case EV.SOUND_ENDED:
      target = sound;
      event = withFields(new Event("ended"), { channel: a });
      break;
    case EV.SOUND_REFUSED: {
      // Event 25 (section 3.5.10): a refusal, or a step of the render
      // budget's ladder; a start refused or a device stopped is no longer live.
      const reported = devices.reported(a, b, c);
      target = sound;
      event = withFields(new Event(reported.type), reported.fields);
      break;
    }
    case EV.SOUND_LOADED:
      return soundLoaded(a, b, c, payload);
    case EV.STREAM_STATE:
      return streamState(a, b, c, d, payload);
    case EV.STREAM_PEAKS:
      return streamPeaks(a, b, c, payload);
    case EV.FAULT:
      event = withFields(new Event("fault"), { code: a, bound: payload || "" });
      break;
    default:
      // A renderer's own events (its part of the prelude).
      if (core.dispatchMore.has(kind)) return core.dispatchMore.get(kind)(a, b, c, d, payload);
      // The network's events, 30 to 41 (work package W2, web/sockets.js).
      return webDispatch(kind, a, b, c, d, payload);
  }
  // The channel context is given the page's input with the same fields
  // and a target of null (section 4.5): things are the page context's.
  if (!isPage() && (kind === EV.KEY_DOWN || kind === EV.KEY_UP || kind === EV.TEXT || kind === EV.POINTER || kind === EV.WHEEL)) eventInternals.untarget(event);
  // A focused component hears a key first, then nt.
  if (ui && ui.target && kind !== EV.POINTER) { target = ui.target; bubbles = true; }
  fire(target, trusted(event), bubbles);
  // What a component does with the event is the event's default action
  // (section 8): taken only when no listener cancelled it. A key a
  // component used is not also the browser's.
  const used = ui ? ui.settle(event.defaultPrevented) : false;
  return (event.defaultPrevented || used ? DISPATCH.CANCELLED : 0) | (dispatching.handled ? DISPATCH.HANDLED : 0) | (dispatching.threw ? DISPATCH.THREW : 0);
}

setDispatch(function (kind, a, b, c, d, payload) {
  dispatching = { handled: false, threw: false };
  // Between callbacks no scope is open and no error is being reported. A
  // callback QuickJS interrupted (INTERRUPT_TIME_LIMIT, REQ-7744) ran no
  // `finally`, so what one would have put back is put back here.
  currentScope = null;
  reporting = false;
  return dispatch(kind, a, b, c, d, payload);
});

// What the renderers' and components' parts of the prelude build on: a
// thing is registered with its handle and the thing its events go to next.
const core = {
  host, things, handleOf, parentOf, nt, EventTarget, Event, fire, trusted, withFields, whole, report, listenCounts,
  dispatchMore: new Map(),
  scopeEnds(end) { if (currentScope) currentScope.ends.push(end); },
  pageHides: [],
  // The components' part of the prelude replaces this: what a key, typed
  // text or the pointer is offered to.
  ui: { key() { return null; }, pointer() { return null; } },
};

// Host-run animation (script-api.md section 3.9), shared by every
// renderer: each `NtAnimation` by the id the host gave it, until the
// host tells of its end (event 50, ANIMATION_END, section 10.3), which
// resolves `finished` with `completed`. `finished` never rejects.
const runningAnimations = new Map(); // id -> { resolve, state }
core.animation = function (id) {
  let resolve;
  const finished = new Promise((done) => { resolve = done; });
  const held = { resolve, state: "running" };
  runningAnimations.set(id, held);
  return Object.freeze({
    get playState() { return held.state; },
    finished,
    // Ends it where it stands (section 3.9); its end is told as any other.
    cancel() {
      if (held.state !== "running") return;
      held.state = "cancelled";
      host(OP.ANIMATION_CANCEL, id);
    },
  });
};
core.dispatchMore.set(EV.ANIMATION_END, function (id, completed) {
  const held = runningAnimations.get(id);
  if (held === undefined) return 0;
  runningAnimations.delete(id);
  // Cancelled or replaced, it did not complete.
  if (held.state === "running") held.state = completed === 1 ? "finished" : "cancelled";
  held.resolve(Object.freeze({ completed: completed === 1 }));
  return DISPATCH.HANDLED;
});
