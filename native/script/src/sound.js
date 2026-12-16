
// The model of `nt.sound`, version 3 as the central model revises it
// (script-api.md section 3.5; rdm DEC-7904, built by TODO-7831): devices
// in their own words over one set of capabilities, settings by name, time
// in milliseconds with `at`, the clock, and the mixer's channels.
//
// It is self-contained (rdm TODO-7883, DEC-7904 item 6 of section 3.5.1):
// it reaches the host only through the `port` it is given, and names
// nothing of the prelude around it, so that the same model can drive the
// instruments over another port, such as the page runner's. The port is:
//   kinds, midi, bounds          the tables: KINDS (section 3.5.6), MIDI's numbers, the bounds it names
//   synth80Presets               synth80's preset tones (S80-42)
//   play(channel, sound, gain, flags, fade, duck, at) => local id or 0
//   stop(channel, fade, at)      gain(channel, gain, fade, at)
//   start(channel, code, variant, gain, fade, duck, option, split, at, setup) => local id
//   send(local, messages, at)    channel voice messages [status, data1, data2], or real-time messages
//                                [status, 0, 0] (the arpeggiators' clock), all sent or none
//   note(local, part, key, velocity, length, at)
//   message(local, form, part, at, bytes)
//                                a system exclusive message (form 0), a patch (1), register writes (2), settings (3) or a preset tone (4)
//   end(local, fade, at)         clear(local)
//   watch(list) and watched(index)
//   used() => the step's sound commands; pack(code, variant, bytes) and unpack(code, variant, bytes)
//   now() => the step's time in milliseconds; hidden() => whether the tab is hidden
//   every(callback) => a timer of every tick; cancel(timer)
//   kindOfSound(handle) => a kind's name or null
// Every `at` it gives the port is in the wire's tenths of a millisecond.
// A port throws the API's errors itself. This layer checks only what it
// must to build a message; every check that matters is the port's.
//
// The settings' descriptions are the devices' core's generated tables
// (gap M3, TODO-7908): the name, the range, the positions, the start
// value, settable, inert, the group, the priority, the unit and the law.
// Where the core publishes a linear law, toUnit and fromUnit compute it;
// this layer keeps no law of its own.

function soundDevices(port) {
  "use strict";
  const KINDS_TABLE = port.kinds;
  const MIDI = port.midi;
  const BOUND = port.bounds;
  const synth6581_KINDS = ["synth6581", "synth8580"];
  const EFFECTS = ["tapeecho", "hallreverb", "bandvocoder", "graphicequaliser"];
  const synth53_KINDS = ["synth53", "synth52", "synth51"];
  const FORM = { SYSTEM_EXCLUSIVE: 0, PATCH: 1, REGISTERS: 2, SETTINGS: 3, PRESET: 4 };
  const SETUP = { PATCH: 1, CONTROL: 2, SETTING: 3, REGISTERS: 4 };
  const KEY_MODES = { whole: 0, dual: 1, split: 2 };
  const CLOCKS = { pal: 0, ntsc: 1 };
  // S6581-39: the chip's clocks in hertz.
  const CLOCK_HZ = { pal: 985248, ntsc: 1022727 };
  // S6581-28: the frequency register counts 2^24 steps a clock cycle.
  const synth6581_FREQUENCY_STEPS = 16777216;
  const DEFAULT_SPLIT = 60;
  // What a key is struck with when the script gives no velocity, and what a
  // release carries: MIDI 1.0's 64 for a sender without velocity
  // sensitivity, for a note on and its note off alike (MIDI 1.0 4.2,
  // "Velocity" and "Note-Off", printed page 10, PDF 42; script-api.md
  // section 3.5.7, "the host sends 64").
  const DEFAULT_VELOCITY = 64;
  const RELEASE_VELOCITY = 64;
  // S303-3 and S808-4 as section 3.5.7 writes them: 127 an accent, 64 none.
  const ACCENT_VELOCITY = 127;
  const PLAIN_VELOCITY = 64;
  // Keys' default note length in milliseconds (nt-audio.d.ts `note`).
  const DEFAULT_LENGTH_MS = 250;
  const DEFAULT_GATE = 0.5;
  const BEND_CENTRE = 8192;
  const BEND_MOST = 16383;
  const DATA_BITS = 7;
  const DATA_MASK = 0x7f;
  const BYTE = 0xff;
  const NULL_PARAMETER = 0x7f;
  const SYSTEM_EXCLUSIVE = 0xf0;
  // MIDI 1.0's controllers a device's own words send (Table 3).
  const CC = {
    BANK_SELECT: 0, MODULATION: 1, BREATH: 2, FOOT: 4, PORTAMENTO_TIME: 5, BALANCE: 8, BANK_SELECT_FINE: 32,
    MODULATION_FINE: 33, HOLD: 64, PORTAMENTO: 65, ALL_SOUND_OFF: 120, ALL_NOTES_OFF: 123,
  };
  // S8-15: synth8's PORTAMENTO SW, controller 118, a switch the
  // engine reads as on from 64 (synth8::patch::SWITCH_ON); on is sent as
  // the engine's own value for a switch on, off as 0. The panel's UPPER
  // ONLY position has no message in the engine, so it is not offered.
  const synth8_PORTAMENTO = { off: 0, on: MIDI.synth8_SWITCH_ON };
  // S106-41: synth106's portamento takes 3 × (v ÷ 127)² seconds an
  // octave at its PORTAMENTO knob's value v, the knob's top 127 being 3
  // seconds (the engine's synth106::law::PORTAMENTO_LONGEST_MILLISECONDS,
  // which this layer cannot link: the law is in the instrument's feature).
  const synth106_PORTAMENTO_LONGEST_MS = 3000;
  // S8-19: each assign mode as the API names it, and the position of the
  // setting `assign_mode` it is, which the host sends at its canonical
  // value (S8-21 item 4).
  const synth8_ASSIGN = { "poly-1": "poly_1", solo: "solo", unison: "unison", "poly-2": "poly_2" };
  // S80-47: synth80's coarse and fine tune.
  const synth80_TUNE = [93, 94];
  // S80-36's bank select values, and S53-13's: user groups 1 to 5 are 1 to
  // 5, factory groups 1 to 5 are 6 to 10.
  const synth80_BANKS = { "user 1": 0, "user 2": 1, factory: 2 };
  const synth53_FACTORY_OFFSET = 5;
  const synth53_PROGRAMS_A_BANK = 8;
  // S106-11: a program number's group of 64, bank of 8 and patch.
  const synth106_GROUP = 64;
  const synth106_BANK = 8;
  // S7-50: internal memories are programs 0 to 31, the cartridge's 32 to 63.
  const synth7_MEMORIES = 32;
  const MIDI_PARTS = 16;
  // MIDI 1.0's keys by letter, in semitones above C.
  const LETTERS = { C: 0, D: 2, E: 4, F: 5, G: 7, A: 9, B: 11 };
  const SEMITONES = 12;
  // RULE-27's values of a channel and RULE-28's classes, in their order.
  const CHANNEL_VALUES = ["playing", "level", "handle", "gain", "local"];
  const CLASSES = { program: 0, notes: 1, note: 2, velocity: 3, field: 4, envelopeStage: 5, envelopeLevel: 6, voices: 7, controller: 8, bend: 9 };
  const SPACE_SOUND = 5;
  const SPACE_SYNTH = 6;
  const TARGET_CHANNEL = 0;
  const TARGET_LOCAL = 1;
  const PART_SHIFT = 8;
  const WATCH_ITEM_INTS = 7;
  // The kinds' parts, pressure, presets and the velocity they act on
  // (section 3.5.6, the family documents' clauses cited there).
  const PARTS = {
    synth7: Array.from({ length: MIDI_PARTS }, (_, index) => String(index + 1)),
    synth8: ["upper", "lower"],
  };
  const PRESSURE = { synth7: "channel", synth80: "key and channel" };
  const WITH_VELOCITY = ["synth7", "synth80", "bandvocoder"];
  // S80-42: the preset tones in their order, each its tone's settings.
  const synth80_PRESET_TONES = port.synth80Presets;
  const synth80_PRESETS = Object.freeze(synth80_PRESET_TONES.map((preset) => preset.name));

  // ------------------------------------------------------------ values

  function isWhole(value) { return typeof value === "number" && Number.isInteger(value); }
  function int(value, fallback, name) {
    if (value === undefined) return fallback;
    if (!isWhole(value)) throw new TypeError(name + " is a whole number");
    return value;
  }
  function num(value, fallback, name) {
    if (value === undefined) return fallback;
    if (typeof value !== "number" || !Number.isFinite(value)) throw new TypeError(name + " is a number");
    return value;
  }
  function data(value, name) {
    const whole = int(value, undefined, name);
    if (whole < 0 || whole > DATA_MASK) throw new RangeError("MAX_MIDI_DATA: " + name + " is 0 to " + DATA_MASK);
    return whole;
  }
  function byte(value, name) {
    const whole = int(value, undefined, name);
    if (whole < 0 || whole > BYTE) throw new RangeError("MAX_MIDI_DATA: " + name + " is a byte here");
    return whole;
  }
  function bytesOf(value, name) {
    if (!(value instanceof Uint8Array)) throw new TypeError(name + " is a Uint8Array");
    return value;
  }
  function fadeOf(options) { return int(options && options.fade, BOUND.MIN_FADE_MS, "a fade"); }
  // Section 3.5.3: when after now, in milliseconds with fractions or a
  // clock's Step, carried to the wire's tenth of a millisecond.
  function atOf(options) {
    const given = options && options.at;
    if (given === undefined) return 0;
    const ms = num(given !== null && typeof given === "object" ? given.at : given, undefined, "at");
    if (ms < 0 || ms > BOUND.SCHEDULE_HORIZON_MS) {
      throw new RangeError("SCHEDULE_HORIZON_MS: a message is scheduled 0 to " + BOUND.SCHEDULE_HORIZON_MS + " milliseconds ahead, not " + ms);
    }
    return Math.round(ms * BOUND.AT_UNITS_PER_MS);
  }
  // A key by number, 0 to 127, or by name: "C4" is 60, "A4" 69.
  function keyOf(key) {
    if (typeof key === "number") return data(key, "a key");
    const match = typeof key === "string" && /^([A-G])([#b]?)(-1|[0-9])$/.exec(key);
    if (!match) throw new TypeError("a key is 0 to 127 or a name such as C4, F#3 or Bb2");
    const accidental = match[2] === "#" ? 1 : match[2] === "b" ? -1 : 0;
    return data((Number(match[3]) + 1) * SEMITONES + LETTERS[match[1]] + accidental, "a key");
  }
  function keysOf(keys) { return Array.isArray(keys) ? keys.map(keyOf) : [keyOf(keys)]; }
  function lengthOf(options, fallback) {
    const ms = num(options && options.length, fallback, "a note's length");
    if (!(ms > 0) || ms > BOUND.MOST_NOTE_LENGTH_MS) throw new RangeError("MOST_NOTE_LENGTH_MS: a note is held for more than 0 and at most " + BOUND.MOST_NOTE_LENGTH_MS + " milliseconds");
    return Math.max(1, Math.round(ms * BOUND.AT_UNITS_PER_MS));
  }
  function unknown(what, name) { return new TypeError("no " + what + " " + String(name)); }

  // ------------------------------------------------------------ the kinds' descriptions

  // A published linear law both ways (section 3.5.4): the amount, in the
  // law's unit, of a value, null where the value turns the control off;
  // and the value of the field's range whose amount is nearest a quantity.
  function lawOf(field) {
    const law = field.law;
    if (law === null) return {};
    const toUnit = (value) => {
      const whole = num(value, undefined, "a value");
      if (law.onFrom !== null && whole < law.onFrom) return null;
      const held = Math.min(law.high === null ? whole : law.high, Math.max(law.low === null ? whole : law.low, whole));
      return Math.floor((law.offset + held * law.numerator) / law.denominator) / law.fraction;
    };
    const fromUnit = (quantity) => {
      const wanted = num(quantity, undefined, "a quantity");
      let best = field.least;
      let distance = Infinity;
      for (let value = field.least; value <= field.greatest; value += 1) {
        const amount = toUnit(value);
        if (amount !== null && Math.abs(amount - wanted) < distance) {
          best = value;
          distance = Math.abs(amount - wanted);
        }
      }
      return best;
    };
    return { toUnit, fromUnit };
  }
  const KINDS = {};
  for (const kind of Object.keys(KINDS_TABLE)) {
    const table = KINDS_TABLE[kind];
    const settings = table.fields.map((field) => Object.freeze(Object.assign({
      name: field.name,
      least: field.least,
      greatest: field.greatest,
      positions: field.values,
      start: field.values.length > 0 ? positionValue(field, field.start) : field.start,
      settable: field.settable,
      inert: field.inert,
      group: field.group,
      priority: field.priority,
      unit: field.unit,
      law: field.law === null ? null : field.law.text,
    }, lawOf(field))));
    KINDS[kind] = Object.freeze({
      kind,
      code: table.code,
      variant: table.variant,
      document: table.document,
      settings: Object.freeze(settings),
      parts: Object.freeze(PARTS[kind] || []),
      pressure: PRESSURE[kind] || "none",
      presets: Object.freeze(kind === "synth80" ? synth80_PRESETS : []),
      drums: Object.freeze(table.drums.map((drum) => drum.name)),
    });
  }
  Object.freeze(KINDS);
  // A position named by a whole number in decimal (section 3.5.4).
  const NUMBER_NAME = /^(?:0|[1-9][0-9]*)$/u;
  function positionValue(field, index) {
    const name = field.values[index];
    if (name === "false") return false;
    if (name === "true") return true;
    return name;
  }
  function fieldNumber(kind, name) {
    const index = KINDS_TABLE[kind].fields.findIndex((field) => field.name === name);
    if (index < 0) throw unknown("setting of " + kind + " named", name);
    return index;
  }
  // A setting's value in the device's own scale: a number, a position's
  // name, or a boolean for a switch, whether its positions are named false
  // and true, it is a range of 0 to 1 (synth53's Poly-Mod destinations
  // and unison, S53-25), or its unit is a switch (its least off, its
  // greatest on).
  function settingValue(kind, number, value) {
    const field = KINDS_TABLE[kind].fields[number];
    if (typeof value === "boolean" && field.values.length === 0 && ((field.least === 0 && field.greatest === 1) || field.unit === "switch")) {
      return value ? field.greatest : field.least;
    }
    if (field.values.length > 0 && (typeof value === "string" || typeof value === "boolean" || typeof value === "number")) {
      const index = field.values.indexOf(String(value));
      if (index >= 0) return index;
      if (typeof value !== "number") throw new TypeError(field.name + " is one of " + field.values.join(", "));
      // Section 3.5.4: a selector whose positions are named by numbers
      // (the vocoder's band counts) takes no number but its names, so
      // that a place is never read as a count (`set("bands", 5)`).
      if (field.values.every((name) => NUMBER_NAME.test(name))) {
        throw new RangeError("FIELD_RANGE: " + field.name + " is one of " + field.values.join(", ") + ", not " + value);
      }
    }
    // A number in the field's own scale is taken to its nearest step, as a
    // knob turned to it is: a time computed from a tempo is rarely whole.
    const whole = Math.round(num(value, undefined, field.name));
    if (whole < field.least || whole > field.greatest) throw new RangeError("FIELD_RANGE: " + field.name + " is " + field.least + " to " + field.greatest + ", not " + value);
    return whole;
  }
  // Settings as the payload of form 3 and setup kind 3: a field number and
  // a value, each two bytes, big-endian.
  function settingsBytes(pairs) {
    const out = new Uint8Array(pairs.length * 4);
    pairs.forEach(([number, value], index) => {
      out[index * 4] = number >> 8;
      out[index * 4 + 1] = number & BYTE;
      out[index * 4 + 2] = value >> 8;
      out[index * 4 + 3] = value & BYTE;
    });
    return out;
  }
  function pairsOf(kind, settings, prefix) {
    if (settings === null || typeof settings !== "object") throw new TypeError("settings are an object of names and values");
    return Object.keys(settings).map((name) => {
      const number = fieldNumber(kind, prefix + name);
      return [number, settingValue(kind, number, settings[name])];
    });
  }
  // A whole panel by name: every setting at its start (the default patch,
  // MIDI-61) but those given (section 3.5.4).
  function panelOf(kind, settings) {
    const given = new Map(pairsOf(kind, settings, ""));
    return KINDS_TABLE[kind].fields.map((field, number) => [number, given.has(number) ? given.get(number) : field.start]);
  }

  // ------------------------------------------------------------ watching (section 3.5.8)

  // The context's one list, sent whole when it changes; a value is read
  // from what the last step carried.
  const watches = [];
  function sendWatches() {
    const list = new Int32Array(watches.length * WATCH_ITEM_INTS);
    watches.forEach((one, index) => list.set(one.item, index * WATCH_ITEM_INTS));
    port.watch(list);
  }
  class Watched {
    #item;
    #last;
    constructor(item, first = 0) {
      this.#item = item;
      this.#last = first;
      watches.push(this);
      try {
        sendWatches();
      } catch (error) {
        watches.pop();
        throw error;
      }
      Object.freeze(this);
    }
    get item() { return this.#item; }
    get value() {
      const index = watches.indexOf(this);
      if (index >= 0) this.#last = watchedValue(port.watched(index));
      return this.#last;
    }
    remove() {
      const index = watches.indexOf(this);
      if (index < 0) return;
      this.#last = watchedValue(port.watched(index));
      watches.splice(index, 1);
      sendWatches();
    }
  }
  // A value as the host reads it: a number, or a channel's bands as
  // bytes, given as a frozen array of their levels (section 3.5.8).
  function watchedValue(read) {
    return typeof read === "number" ? read : Object.freeze(Array.from(new Uint8Array(read)));
  }
  function watchItem(target, number, space, b, part, kindClass, d) {
    return [target, number, space, 0, b, (part << PART_SHIFT) | kindClass, d];
  }
  function watchDevice(device, part, what) {
    const id = idOf(device);
    const kind = device.kind;
    if (typeof what === "string" && KINDS_TABLE[kind].fields.some((field) => field.name === what)) {
      return new Watched(watchItem(TARGET_LOCAL, id, SPACE_SYNTH, 0, part, CLASSES.field, fieldNumber(kind, what)));
    }
    if (typeof what === "string" && ["program", "notes", "bend", "envelopeStage", "envelopeLevel", "voices"].includes(what)) {
      return new Watched(watchItem(TARGET_LOCAL, id, SPACE_SYNTH, 0, part, CLASSES[what], 0));
    }
    if (what && (what.value === "note" || what.value === "velocity")) {
      return new Watched(watchItem(TARGET_LOCAL, id, SPACE_SYNTH, 0, part, CLASSES[what.value], keyOf(what.key)));
    }
    throw new TypeError("a device watches a setting by name or one of its performance values");
  }

  // ------------------------------------------------------------ devices

  const state = new WeakMap();
  const byId = new Map();
  function idOf(device) {
    const held = state.get(device);
    if (!held || !held.live) throw new TypeError("the device is no longer live");
    return held.id;
  }
  function ended(device) {
    const held = device && state.get(device);
    if (!held || !held.live) return;
    held.live = false;
    byId.delete(held.id);
  }
  function channelEnded(number) {
    for (const device of Array.from(byId.values())) if (device.channel.number === number) ended(device);
  }
  // The messages of a call, all at one `at`, all sent or none.
  function send(device, messages, options) { port.send(idOf(device), messages, atOf(options)); }
  function control(device, part, controller, value, options) {
    send(device, [[MIDI.CONTROL_CHANGE | part, data(controller, "a controller"), data(value, "a value")]], options);
  }
  function setSettings(device, part, prefix, nameOrSettings, value, options) {
    const kind = device.kind;
    let pairs;
    let given = options;
    if (typeof nameOrSettings === "string") {
      const number = fieldNumber(kind, prefix + nameOrSettings);
      pairs = [[number, settingValue(kind, number, value)]];
    } else {
      pairs = pairsOf(kind, nameOrSettings, prefix);
      given = value;
    }
    if (pairs.length === 0) return;
    port.message(idOf(device), FORM.SETTINGS, part + 1, atOf(given), settingsBytes(pairs));
    const held = state.get(device);
    for (const [number, set] of pairs) held.values.set(number, set);
  }
  function settingNow(device, name) {
    const number = fieldNumber(device.kind, name);
    const held = state.get(device);
    return held.values.has(number) ? held.values.get(number) : KINDS_TABLE[device.kind].fields[number].start;
  }
  function describe(kind, prefix, name) {
    const number = fieldNumber(kind, prefix + name);
    return KINDS[kind].settings[number];
  }
  // A surface of settings over the device's fields of one prefix, on one
  // part (section 3.5.4): `set`, `watch` and `describe`.
  function settingsSurface(device, part, prefix) {
    return Object.freeze({
      set(nameOrSettings, value, options) { setSettings(device, part, prefix, nameOrSettings, value, options); },
      watch(name) { return watchDevice(device, part, prefix + name); },
      describe(name) { return describe(device.kind, prefix, name); },
    });
  }

  // The capabilities (section 3.5.6), each over one part.
  function keysCapability(device, part, velocityTaken) {
    const velocityOf = (options) => {
      const given = options && options.velocity;
      if (given !== undefined && !velocityTaken) throw new TypeError(device.kind + " has no velocity");
      return given === undefined ? DEFAULT_VELOCITY : data(given, "a velocity");
    };
    return {
      noteOn(keys, options) { send(device, keysOf(keys).map((key) => [MIDI.NOTE_ON | part, key, Math.max(1, velocityOf(options))]), options); },
      noteOff(keys, options) { send(device, keysOf(keys).map((key) => [MIDI.NOTE_OFF | part, key, RELEASE_VELOCITY]), options); },
      note(keys, options) {
        const velocity = Math.max(1, velocityOf(options));
        const length = lengthOf(options, DEFAULT_LENGTH_MS);
        const at = atOf(options);
        const id = idOf(device);
        for (const key of keysOf(keys)) port.note(id, part + 1, key, velocity, length, at);
      },
      allNotesOff(options) { control(device, part, CC.ALL_NOTES_OFF, 0, options); },
    };
  }
  function bendOf(device, part) {
    return {
      bend(amount, options) {
        const value = num(amount, undefined, "a bend");
        if (value < -1 || value > 1) throw new RangeError("MAX_MIDI_BEND: a bend is -1 to 1");
        const fourteen = Math.min(BEND_MOST, Math.round(BEND_CENTRE + value * BEND_CENTRE));
        send(device, [[MIDI.PITCH_BEND | part, fourteen & DATA_MASK, fourteen >> DATA_BITS]], options);
      },
      // Registered parameter 0, then the null parameter (MIDI-90).
      bendRange(semitones, cents) {
        const status = MIDI.CONTROL_CHANGE | part;
        send(device, [
          [status, MIDI.RPN_COARSE, 0], [status, MIDI.RPN_FINE, 0],
          [status, MIDI.DATA_ENTRY, data(semitones, "semitones")], [status, MIDI.DATA_ENTRY_FINE, data(int(cents, 0, "cents"), "cents")],
          [status, MIDI.RPN_COARSE, NULL_PARAMETER], [status, MIDI.RPN_FINE, NULL_PARAMETER],
        ], undefined);
      },
    };
  }
  // Program change by the device's own address (section 3.5.4), with
  // bank select where its family has it.
  function programOf(device, part) {
    return {
      program(address, options) {
        const [bank, number] = addressOf(device.kind, address);
        const messages = [];
        if (bank !== null) messages.push([MIDI.CONTROL_CHANGE | part, bank[0], bank[1]]);
        messages.push([MIDI.PROGRAM_CHANGE | part, number, 0]);
        send(device, messages, options);
      },
    };
  }
  function within(value, least, most, name) {
    const whole = int(value, undefined, name);
    if (whole < least || whole > most) throw new RangeError("MAX_MIDI_DATA: " + name + " is " + least + " to " + most);
    return whole;
  }
  function addressOf(kind, address) {
    if (kind === "synth7") {
      if (!address || (address.memory !== "internal" && address.memory !== "cartridge")) throw new TypeError("a synth7 memory is internal or cartridge");
      return [null, (address.memory === "cartridge" ? synth7_MEMORIES : 0) + within(address.number, 1, synth7_MEMORIES, "a memory's number") - 1];
    }
    if (kind === "synth106" || kind === "synth60") {
      const match = typeof address === "string" && /^([AB])-([1-8])([1-8])$/.exec(address);
      if (!match || (kind === "synth60" && (match[1] !== "A" || Number(match[2]) > 7))) throw new TypeError(kind === "synth60" ? "a synth60 patch is A-11 to A-78" : "a synth106 patch is A-11 to B-88");
      return [null, (match[1] === "B" ? synth106_GROUP : 0) + (Number(match[2]) - 1) * synth106_BANK + Number(match[3]) - 1];
    }
    if (synth53_KINDS.includes(kind)) {
      if (!address || (address.set !== "user" && address.set !== "factory")) throw new TypeError("a " + kind + " program is in the user or factory set");
      const group = within(address.group, 1, 5, "a group") + (address.set === "factory" ? synth53_FACTORY_OFFSET : 0);
      const number = (within(address.bank, 1, 5, "a bank") - 1) * synth53_PROGRAMS_A_BANK + within(address.program, 1, synth53_PROGRAMS_A_BANK, "a program") - 1;
      return [[CC.BANK_SELECT_FINE, group], number];
    }
    if (kind === "synth80") {
      const bank = address && synth80_BANKS[address.bank];
      if (bank === undefined) throw new TypeError("a synth80 bank is user 1, user 2 or factory");
      return [[CC.BANK_SELECT, bank], data(address.program, "a program")];
    }
    return [null, data(address, "a program")];
  }
  function hearsOf(device) {
    return {
      input(from, level, options) { setSettings(device, 0, "", "input_" + below(device.channel, from), level, options); },
      take(channels, options) { setSettings(device, 0, "", "take", takeMask(device.channel, channels), options); },
    };
  }
  function below(channel, from) {
    const number = int(Number(from), undefined, "a channel");
    if (number < 0 || number >= channel.number) throw new RangeError("AUDIO_CHANNELS: an effect hears only the channels below its own");
    return number;
  }
  // The vocoder's carrier as its controller 103 takes it (bandvocoder.md
  // section 8; the engine's bandvocoder::CARRIER): an audio channel, 0 to
  // 3, as it is; "own", its own carrier, as the setting's start value,
  // which is the engine's own carrier (bandvocoder::defaults::CARRIER, 127:
  // "4 and above, the own carrier"). It was sent as 0 and a channel n as
  // n + 1, which the engine read as channel 0 and channel n + 1.
  function carrierValue(channel, carrier) {
    if (carrier === "own") return KINDS_TABLE.bandvocoder.fields[fieldNumber("bandvocoder", "carrier")].start;
    return below(channel, carrier);
  }
  function takeMask(channel, channels) {
    if (!Array.isArray(channels)) throw new TypeError("the channels taken are an array");
    return channels.reduce((mask, one) => mask | (1 << below(channel, one)), 0);
  }
  // A synth80 preset tone's settings by name (S80-42).
  function presetTone(name) {
    const found = synth80_PRESET_TONES.find((preset) => preset.name === name);
    if (!found) throw unknown("preset tone named", name);
    return found.tone;
  }

  // synth8's ARPEGGIO_CLOCKS order (S8-33), and synth60's positions.
  const ARPEGGIO_CLOCK_NAMES = ["internal", "eighths", "eighth_triplets", "sixteenths"];
  // An arpeggio's mode by the name of its position of the setting
  // `arpeggio_mode` (section 3.5.7): synth60's up, up_and_down and down
  // (S106-42), synth8's up, down, up_and_down and random (S8-32). The verb
  // and the setting take the same names.
  function arpeggioMode(kind, mode) {
    const field = KINDS_TABLE[kind].fields[fieldNumber(kind, "arpeggio_mode")];
    if (typeof mode !== "string" || !field.values.includes(mode)) throw new TypeError("an arpeggio's mode is " + field.values.join(", "));
    return mode;
  }
  // What steps the arpeggio: its own clock without a page's clock; on the
  // page's clock, a step each of its steps where the family has that
  // division (eighths, eighth-note triplets or sixteenths), else `division`.
  const DIVISION_OF_STEPS = { 2: "eighths", 3: "eighth_triplets", 4: "sixteenths" };
  function divisionOf(a) {
    if (a.clock === undefined) return "internal";
    if (!(a.clock instanceof Clock)) throw new TypeError("an arpeggio follows a clock from nt.sound.clock");
    const division = a.division !== undefined ? a.division : DIVISION_OF_STEPS[Math.round(a.clock.beat / a.clock.period)] || "sixteenths";
    if (!ARPEGGIO_CLOCK_NAMES.includes(division) || division === "internal") throw new TypeError("an arpeggio's division is eighths, eighth_triplets or sixteenths");
    return division;
  }
  // MIDI's timing clock, 24 a quarter note (MIDI 1.0, "System Real Time
  // Messages"), which the arpeggiators count (S8-33, S106-42).
  const CLOCKS_PER_BEAT = 24;
  // The page's clock carried to a device as MIDI's: a start at its next
  // step, then on each of its steps the timing clocks that fall in it, as
  // many a beat as MIDI's and spread over the step (its swing with it),
  // until it stops, when a stop is sent.
  function clockFollower(device) {
    let following = null;
    const stop = (options) => {
      if (following === null) return;
      following.clock.removeEventListener("step", following.listener);
      following = null;
      if (device.live) send(device, [[MIDI.STOP, 0, 0]], options);
    };
    const follow = (clock, options) => {
      stop(options);
      if (clock === undefined) return;
      let first = null;
      const listener = (step) => {
        if (!device.live) {
          stop();
          return;
        }
        const id = idOf(device);
        const perStep = CLOCKS_PER_BEAT * clock.period / clock.beat;
        if (first === null) {
          first = step.index;
          port.send(id, [[MIDI.START, 0, 0]], atUnits(step.at));
        }
        const from = Math.floor((step.index - first) * perStep);
        const count = Math.floor((step.index - first + 1) * perStep) - from;
        for (let one = 0; one < count; one += 1) port.send(id, [[MIDI.TIMING_CLOCK, 0, 0]], atUnits(step.at + (one * step.length) / count));
      };
      following = { clock, listener };
      clock.addEventListener("step", listener);
    };
    return { follow, stop };
  }
  function atUnits(ms) { return Math.round(Math.min(BOUND.SCHEDULE_HORIZON_MS, Math.max(0, ms)) * BOUND.AT_UNITS_PER_MS); }

  // The shared core of every device (section 3.5.6).
  class Device {
    constructor(kind, channel, id) {
      state.set(this, { kind, channel, id, live: true, values: new Map() });
      byId.set(id, this);
    }
    get kind() { return state.get(this).kind; }
    get channel() { return state.get(this).channel; }
    get live() { return state.get(this).live; }
    set(nameOrSettings, value, options) { setSettings(this, 0, "", nameOrSettings, value, options); }
    watch(what) { return watchDevice(this, 0, what); }
    describe(name) { return describe(this.kind, "", name); }
    patch(patch, options) {
      if (patch instanceof Uint8Array) port.message(idOf(this), FORM.PATCH, 1, atOf(options), patch);
      else port.message(idOf(this), FORM.SETTINGS, 1, atOf(options), settingsBytes(panelOf(this.kind, patch)));
    }
    // Controller 120 on each of the device's parts (MIDI-86, EFX-3).
    silence(options) {
      const parts = Math.max(1, KINDS[this.kind].parts.length);
      send(this, Array.from({ length: parts }, (_, part) => [MIDI.CONTROL_CHANGE | part, CC.ALL_SOUND_OFF, 0]), options);
    }
    clear() { port.clear(idOf(this)); }
    stop(options) {
      port.end(idOf(this), fadeOf(options), atOf(options));
      ended(this);
    }
    get raw() {
      const device = this;
      return Object.freeze({
        message(status, data1, data2, options) { send(device, [[byte(status, "a status"), data(data1, "a data byte"), data(int(data2, 0, "a data byte"), "a data byte")]], options); },
        control(controller, value, options) {
          const part = int(options && options.midiChannel, 1, "a MIDI channel");
          if (part < 1 || part > MIDI_PARTS) throw new RangeError("MIDI_CHANNELS: a MIDI channel is 1 to " + MIDI_PARTS);
          control(device, part - 1, controller, value, options);
        },
        systemExclusive(bytes, options) { port.message(idOf(device), FORM.SYSTEM_EXCLUSIVE, 1, atOf(options), bytesOf(bytes, "a system exclusive message")); },
      });
    }
  }
  function mix(target, ...sources) {
    for (const source of sources) for (const name of Object.keys(source)) Object.defineProperty(target, name, { value: source[name], enumerable: true });
    return target;
  }

  // synth6581 and synth8580: the chip's own vocabulary (S6581-52 as
  // DEC-7904 item 9 amends it), each member writing its register from the
  // model's copy of the registers.
  const synth6581_REGISTERS = BOUND.synth6581_REGISTERS;
  const ADDRESS_OF_ID = port.synth6581Addresses;
  const VOICE_STRIDE = 7;
  const CHIP_ADDRESS = { FREQUENCY: 0, PULSE: 2, CONTROL: 4, ENVELOPE: 5, CUTOFF: 0x15, ROUTING: 0x17, MODE_VOLUME: 0x18 };
  const CONTROL_BITS = { gate: 0x01, sync: 0x02, ring: 0x04, test: 0x08, triangle: 0x10, sawtooth: 0x20, pulse: 0x40, noise: 0x80 };
  const MODE_BITS = { low: 0x10, band: 0x20, high: 0x40, voice3Off: 0x80 };
  const NIBBLE = 0x0f;
  const NIBBLE_BITS = 4;
  const PULSE_MOST = 4095;
  const CUTOFF_MOST = 2047;
  const CUTOFF_LOW_BITS = 3;
  const CUTOFF_LOW_MASK = 0x07;
  function synth6581Of(device, clock) {
    const registers = new Uint8Array(synth6581_REGISTERS);
    // Writes in order as ASID register data, one message while the
    // identifiers rise, a new one when an identifier would repeat or fall.
    function poke(writes, options) {
      const at = atOf(options);
      const id = idOf(device);
      const messages = [];
      let current = [];
      let last = -1;
      for (const [address, value] of writes) {
        const where = int(address, undefined, "an address");
        if (where < 0 || where >= synth6581_REGISTERS) throw new RangeError("REGISTERS: the chip's addresses are 0x00 to 0x18");
        const ids = [];
        ADDRESS_OF_ID.forEach((one, index) => { if (one === where) ids.push(index); });
        let chosen = ids.find((one) => one > last);
        if (chosen === undefined) {
          messages.push(current);
          current = [];
          chosen = ids[0];
        }
        current.push(chosen, byte(value, "a register's value"));
        last = chosen;
      }
      if (current.length > 0) messages.push(current);
      for (const one of messages) port.message(id, FORM.REGISTERS, 1, at, new Uint8Array(one));
      for (const [address, value] of writes) registers[address] = value;
    }
    function bits(address, mask, on, options) { poke([[address, on ? registers[address] | mask : registers[address] & ~mask]], options); }
    function voice(number) {
      const base = (number - 1) * VOICE_STRIDE;
      return Object.freeze({
        frequency(hertz, options) {
          const value = Math.round((num(hertz, undefined, "hertz") * synth6581_FREQUENCY_STEPS) / CLOCK_HZ[clock]);
          if (value < 0 || value > 0xffff) throw new RangeError("REGISTERS: the frequency register is 16 bits");
          poke([[base + CHIP_ADDRESS.FREQUENCY, value & BYTE], [base + CHIP_ADDRESS.FREQUENCY + 1, value >> 8]], options);
        },
        pulseWidth(width, options) {
          const value = int(width, undefined, "a pulse width");
          if (value < 0 || value > PULSE_MOST) throw new RangeError("REGISTERS: a pulse width is 0 to " + PULSE_MOST);
          poke([[base + CHIP_ADDRESS.PULSE, value & BYTE], [base + CHIP_ADDRESS.PULSE + 1, value >> 8]], options);
        },
        waveform(waveforms, options) {
          const w = waveforms || {};
          let value = registers[base + CHIP_ADDRESS.CONTROL] & NIBBLE;
          for (const name of ["triangle", "sawtooth", "pulse", "noise"]) if (w[name]) value |= CONTROL_BITS[name];
          poke([[base + CHIP_ADDRESS.CONTROL, value]], options);
        },
        gate(open, options) { bits(base + CHIP_ADDRESS.CONTROL, CONTROL_BITS.gate, open, options); },
        sync(on, options) { bits(base + CHIP_ADDRESS.CONTROL, CONTROL_BITS.sync, on, options); },
        ring(on, options) { bits(base + CHIP_ADDRESS.CONTROL, CONTROL_BITS.ring, on, options); },
        test(on, options) { bits(base + CHIP_ADDRESS.CONTROL, CONTROL_BITS.test, on, options); },
        envelope(envelope, options) {
          const e = envelope || {};
          const nibble = (value, old, name) => {
            const whole = int(value, old, name);
            if (whole < 0 || whole > NIBBLE) throw new RangeError("REGISTERS: " + name + " is 0 to 15");
            return whole;
          };
          const ad = registers[base + CHIP_ADDRESS.ENVELOPE];
          const sr = registers[base + CHIP_ADDRESS.ENVELOPE + 1];
          poke([
            [base + CHIP_ADDRESS.ENVELOPE, (nibble(e.attack, ad >> NIBBLE_BITS, "attack") << NIBBLE_BITS) | nibble(e.decay, ad & NIBBLE, "decay")],
            [base + CHIP_ADDRESS.ENVELOPE + 1, (nibble(e.sustain, sr >> NIBBLE_BITS, "sustain") << NIBBLE_BITS) | nibble(e.release, sr & NIBBLE, "release")],
          ], options);
        },
        filtered(on, options) { bits(CHIP_ADDRESS.ROUTING, 1 << (number - 1), on, options); },
        watch(value) {
          if (value !== "envelopeStage" && value !== "envelopeLevel") throw new TypeError("a voice watches envelopeStage or envelopeLevel");
          return new Watched(watchItem(TARGET_LOCAL, idOf(device), SPACE_SYNTH, 0, number - 1, CLASSES[value], 0));
        },
      });
    }
    const voices = Object.freeze({ 1: voice(1), 2: voice(2), 3: voice(3) });
    const filter = Object.freeze({
      cutoff(cutoff, options) {
        const value = int(cutoff, undefined, "a cutoff");
        if (value < 0 || value > CUTOFF_MOST) throw new RangeError("REGISTERS: a cutoff is 0 to " + CUTOFF_MOST);
        poke([[CHIP_ADDRESS.CUTOFF, value & CUTOFF_LOW_MASK], [CHIP_ADDRESS.CUTOFF + 1, value >> CUTOFF_LOW_BITS]], options);
      },
      resonance(resonance, options) {
        const value = int(resonance, undefined, "a resonance");
        if (value < 0 || value > NIBBLE) throw new RangeError("REGISTERS: a resonance is 0 to 15");
        poke([[CHIP_ADDRESS.ROUTING, (value << NIBBLE_BITS) | (registers[CHIP_ADDRESS.ROUTING] & NIBBLE)]], options);
      },
      mode(mode, options) {
        const m = mode || {};
        let value = registers[CHIP_ADDRESS.MODE_VOLUME] & NIBBLE;
        for (const name of Object.keys(MODE_BITS)) if (m[name]) value |= MODE_BITS[name];
        poke([[CHIP_ADDRESS.MODE_VOLUME, value]], options);
      },
    });
    return {
      clock: { value: clock },
      clockHz: { value: CLOCK_HZ[clock] },
      voice: { value: voices },
      filter: { value: filter },
      poke: {
        value(address, value, options) {
          if (Array.isArray(address)) poke(address.map((pair) => [pair[0], pair[1]]), value);
          else poke([[address, value]], options);
        },
      },
      volume: {
        value(volume, options) {
          const value = int(volume, undefined, "a volume");
          if (value < 0 || value > NIBBLE) throw new RangeError("REGISTERS: a volume is 0 to 15");
          poke([[CHIP_ADDRESS.MODE_VOLUME, (registers[CHIP_ADDRESS.MODE_VOLUME] & ~NIBBLE) | value]], options);
        },
      },
      raw: {
        value: Object.freeze({
          write(written, options) {
            if (written === null || typeof written !== "object") throw new TypeError("register writes are a record from ASID register identifier to byte");
            const ids = Object.keys(written);
            const pairs = new Uint8Array(ids.length * 2);
            ids.forEach((one, index) => {
              const number = Number(one);
              if (!Number.isInteger(number) || number < 0 || number >= BOUND.REGISTER_IDS) throw new RangeError("REGISTER_IDS: an ASID register identifier is 0 to " + (BOUND.REGISTER_IDS - 1));
              pairs[index * 2] = number;
              pairs[index * 2 + 1] = byte(written[one], "a register's value");
            });
            port.message(idOf(device), FORM.REGISTERS, 1, atOf(options), pairs);
            ids.forEach((one) => { registers[ADDRESS_OF_ID[Number(one)]] = written[one]; });
          },
        }),
      },
    };
  }

  // A part of a multi-part device: a whole instrument on one MIDI
  // channel, with the kind's capabilities (synth7's parts, synth8's halves).
  function partOf(device, part) {
    const surface = settingsSurface(device, part, "");
    const extra = {};
    if (device.kind === "synth7") {
      extra.operator = (operator) => settingsSurface(device, part, "op" + within(operator, 1, 6, "an operator") + "_");
      Object.defineProperty(extra, "functions", { value: settingsSurface(device, part, ""), enumerable: true });
      extra.operators = (on, options) => {
        if (!Array.isArray(on) || on.length !== 6) throw new TypeError("the operator switch is six booleans");
        setSettings(device, part, "", "operator_switch", on.reduce((mask, one, index) => mask | (one ? 1 << (5 - index) : 0), 0), options);
      };
      extra.afterTouch = (amount, options) => send(device, [[MIDI.CHANNEL_PRESSURE | part, data(amount, "pressure"), 0]], options);
      extra.breath = (amount, options) => control(device, part, CC.BREATH, amount, options);
      extra.foot = (amount, options) => control(device, part, CC.FOOT, amount, options);
      extra.modulation = (amount, options) => control(device, part, CC.MODULATION, amount, options);
    } else {
      extra.assign = (mode, options) => {
        const position = synth8_ASSIGN[mode];
        if (position === undefined) throw new TypeError("an assign mode is poly-1, poly-2, solo or unison");
        setSettings(device, part, "", "assign_mode", position, options);
      };
    }
    return Object.freeze(mix({ set: surface.set, watch: surface.watch, describe: surface.describe }, keysCapability(device, part, WITH_VELOCITY.includes(device.kind)), bendOf(device, part), programOf(device, part), extra));
  }

  function deviceOf(kind, channel, id, options) {
    const device = new Device(kind, channel, id);
    const o = options || {};
    const keys = () => keysCapability(device, 0, WITH_VELOCITY.includes(kind));
    const props = {};
    const methods = [];
    if (synth6581_KINDS.includes(kind)) {
      Object.assign(props, synth6581Of(device, o.clock === undefined ? "pal" : o.clock));
    } else if (kind === "synth7") {
      const parts = Array.from({ length: MIDI_PARTS }, (_, part) => partOf(device, part));
      methods.push(keys(), bendOf(device, 0), programOf(device, 0), {
        part(part) { return parts[within(part, 1, MIDI_PARTS, "a part") - 1]; },
        operator: parts[0].operator,
        operators: parts[0].operators,
        afterTouch: parts[0].afterTouch,
        breath: parts[0].breath,
        foot: parts[0].foot,
        modulation: parts[0].modulation,
        // S7-41: a 32-voice dump from 0xF0 to 0xF7 as a file holds it, the
        // bank its programs choose among (DEC-7904 item 13; gap M7).
        bank(bytes) {
          const whole = bytesOf(bytes, "a bank");
          if (whole[0] !== SYSTEM_EXCLUSIVE) throw new TypeError("a synth7 bank is a whole dump from its 0xF0");
          port.message(idOf(device), FORM.SYSTEM_EXCLUSIVE, 1, 0, whole.subarray(1));
        },
      });
      props.functions = { value: parts[0].functions };
      let names = null;
      props.voiceName = {
        get() {
          if (names === null) names = Array.from({ length: 10 }, (_, index) => device.watch("name_" + (index + 1)));
          return String.fromCharCode(...names.map((one) => one.value || 0x20));
        },
      };
    } else if (kind === "synth106" || kind === "synth60") {
      methods.push(keys(), bendOf(device, 0), programOf(device, 0), {
        hold(down, options) { control(device, 0, CC.HOLD, down ? DATA_MASK : 0, options); },
        modulation(amount, options) { control(device, 0, CC.MODULATION, amount, options); },
      });
      if (kind === "synth106") {
        methods.push({
          // S106-41: the PORTAMENTO switch and knob, settings no patch
          // holds (DEC-7904 item 11). The time is the milliseconds the
          // glide takes an octave, turned into the knob's value by the
          // instrument's own law, T = longest × (v ÷ top)², so v = top ×
          // √(T ÷ longest), to the nearest value.
          portamento(time, options) {
            if (time === false) {
              setSettings(device, 0, "", { portamento: false }, options);
              return;
            }
            if (typeof time !== "number" || !Number.isFinite(time)) throw new TypeError("the portamento's time is milliseconds an octave, or false");
            if (time < 0 || time > synth106_PORTAMENTO_LONGEST_MS) {
              throw new RangeError("FIELD_RANGE: synth106's portamento is 0 to " + synth106_PORTAMENTO_LONGEST_MS + " milliseconds an octave (S106-41), not " + time);
            }
            const top = KINDS_TABLE[kind].fields[fieldNumber(kind, "portamento_time")].greatest;
            setSettings(device, 0, "", { portamento: true, portamento_time: Math.round(top * Math.sqrt(time / synth106_PORTAMENTO_LONGEST_MS)) }, options);
          },
        });
      } else {
        const follower = clockFollower(device);
        methods.push({
          // S106-42: the arpeggio's switch, mode, range and rate, stepped
          // by its own clock or the page's.
          arpeggio(arpeggio, options) {
            if (arpeggio === false) {
              setSettings(device, 0, "", { arpeggio: false }, options);
              follower.stop(options);
              return;
            }
            const a = arpeggio || {};
            const settings = { arpeggio: true, arpeggio_clock: divisionOf(a) };
            if (a.mode !== undefined) settings.arpeggio_mode = arpeggioMode(kind, a.mode);
            if (a.range !== undefined) settings.arpeggio_range = a.range;
            if (a.rate !== undefined) settings.arpeggio_rate = a.rate;
            setSettings(device, 0, "", settings, options);
            follower.follow(a.clock, options);
          },
        });
      }
    } else if (kind === "synthd") {
      methods.push(keys(), bendOf(device, 0), programOf(device, 0), {
        // SD-16, SD-17: the GLIDE switch and knob together.
        glide(rate, options) {
          if (rate === false) {
            control(device, 0, CC.PORTAMENTO, 0, options);
            return;
          }
          const value = int(rate, undefined, "a glide rate");
          if (value < 1 || value > BEND_MOST) throw new RangeError("FIELD_RANGE: a glide rate is 1 to " + BEND_MOST);
          send(device, [
            [MIDI.CONTROL_CHANGE, CC.PORTAMENTO_TIME, value >> DATA_BITS], [MIDI.CONTROL_CHANGE, CC.PORTAMENTO_TIME + 32, value & DATA_MASK],
            [MIDI.CONTROL_CHANGE, CC.PORTAMENTO, DATA_MASK],
          ], options);
        },
        // SD-9: controllers 1 and 33, 0 to 16,383.
        modulation(amount, options) {
          const value = int(amount, undefined, "a modulation");
          if (value < 0 || value > BEND_MOST) throw new RangeError("FIELD_RANGE: a modulation is 0 to " + BEND_MOST);
          send(device, [[MIDI.CONTROL_CHANGE, CC.MODULATION, value >> DATA_BITS], [MIDI.CONTROL_CHANGE, CC.MODULATION_FINE, value & DATA_MASK]], options);
        },
      });
    } else if (synth53_KINDS.includes(kind)) {
      const POLY_MOD = { filter_envelope: "poly_mod_filt_env_amount", oscillator_b: "poly_mod_osc_b_amount", to_frequency_a: "poly_mod_freq_a", to_pulse_width_a: "poly_mod_pw", to_filter: "poly_mod_filter" };
      methods.push(keys(), bendOf(device, 0), programOf(device, 0), {
        unison(unison, options) {
          const u = unison || {};
          const settings = { unison: !!u.on };
          if (u.voices !== undefined) settings.unison_voice_count = u.voices;
          if (u.detune !== undefined) settings.unison_detune = u.detune;
          setSettings(device, 0, "", settings, options);
        },
        modulation(amount, options) { control(device, 0, CC.MODULATION, amount, options); },
      });
      props.revision = { value: { synth53: 3, synth52: 2, synth51: 1 }[kind] };
      props.polyMod = {
        value: Object.freeze({
          set(settings, options) {
            if (settings === null || typeof settings !== "object") throw new TypeError("Poly-Mod's settings are an object");
            const named = {};
            for (const name of Object.keys(settings)) {
              if (!POLY_MOD[name]) throw unknown("Poly-Mod setting", name);
              named[POLY_MOD[name]] = settings[name];
            }
            setSettings(device, 0, "", named, options);
          },
        }),
      };
    } else if (kind === "synth8") {
      const halves = [partOf(device, 0), partOf(device, 1)];
      const synth8Clock = clockFollower(device);
      methods.push(keys(), bendOf(device, 0), programOf(device, 0), {
        assign: halves[0].assign,
        // S8-18 and S8-32: whole, dual or split, live, with the split's
        // key.
        keyMode(mode, options) {
          if (KEY_MODES[mode] === undefined) throw new TypeError("synth8's key mode is whole, dual or split");
          const o = options || {};
          const settings = { key_mode: mode };
          if (o.split !== undefined) settings.split_point = keyOf(o.split);
          setSettings(device, 0, "", settings, o);
        },
        portamento(portamento, options) {
          const p = portamento || {};
          const mode = Object.prototype.hasOwnProperty.call(synth8_PORTAMENTO, p.mode) ? synth8_PORTAMENTO[p.mode] : undefined;
          if (mode === undefined) throw new TypeError("the portamento mode is off or on");
          const messages = [];
          if (p.rate !== undefined) messages.push([MIDI.CONTROL_CHANGE, CC.PORTAMENTO_TIME, data(p.rate, "a portamento rate")]);
          messages.push([MIDI.CONTROL_CHANGE, MIDI.synth8_PORTAMENTO_SWITCH, mode]);
          send(device, messages, options);
        },
        balance(amount, options) { control(device, 0, CC.BALANCE, amount, options); },
        // S8-33: the arpeggio's switch, mode, range and rate, stepped by
        // its own clock or the page's.
        arpeggio(arpeggio, options) {
          if (arpeggio === false) {
            setSettings(device, 0, "", { arpeggio: false }, options);
            synth8Clock.stop(options);
            return;
          }
          const a = arpeggio || {};
          // The positions of the settings, by their names (S8-32).
          const settings = { arpeggio: true, arpeggio_clock: divisionOf(a) };
          if (a.mode !== undefined) settings.arpeggio_mode = arpeggioMode(kind, a.mode);
          if (a.range !== undefined) settings.arpeggio_range = int(a.range, undefined, "an arpeggio's range");
          if (a.rate !== undefined) settings.arpeggio_rate = a.rate;
          setSettings(device, 0, "", settings, options);
          synth8Clock.follow(a.clock, options);
        },
      });
      props.upper = { value: halves[0] };
      props.lower = { value: halves[1] };
    } else if (kind === "synth80") {
      const tone = (index) => Object.freeze(mix({}, settingsSurface(device, 0, "channel_" + (index + 1) + "_"), {
        preset(name, options) {
          if (!synth80_PRESETS.includes(name)) throw unknown("preset tone named", name);
          port.message(idOf(device), FORM.PRESET, 1, atOf(options), new Uint8Array([index, synth80_PRESETS.indexOf(name)]));
        },
      }));
      methods.push(keys(), bendOf(device, 0), programOf(device, 0), {
        // S80-5 and S80-6: a key's pressure, or every held key's.
        afterTouch(keyOrAmount, amountOrOptions, options) {
          if (amountOrOptions === undefined || typeof amountOrOptions === "object") {
            send(device, [[MIDI.CHANNEL_PRESSURE, data(keyOrAmount, "pressure"), 0]], amountOrOptions);
          } else {
            send(device, [[MIDI.KEY_PRESSURE, keyOf(keyOrAmount), data(amountOrOptions, "pressure")]], options);
          }
        },
        // S80-48: the finger's movement from where it first touched, -1
        // to 1 of the ribbon's length, as the 14-bit position about its
        // centre, coarse then fine.
        ribbon(movement, options) {
          const moved = num(movement, undefined, "a ribbon's movement");
          if (moved < -1 || moved > 1) throw new RangeError("FIELD_RANGE: the ribbon's movement is -1 to 1 of its length");
          const position = Math.min(BEND_MOST, Math.round(BEND_CENTRE + moved * BEND_CENTRE));
          send(device, [[MIDI.CONTROL_CHANGE, MIDI.synth80_RIBBON, position >> DATA_BITS], [MIDI.CONTROL_CHANGE, MIDI.synth80_RIBBON_FINE, position & DATA_MASK]], options);
        },
        // S80-32: SUSTAIN II is the switch on.
        sustain(mode, options) {
          if (mode !== "I" && mode !== "II") throw new TypeError("synth80's sustain is I or II");
          setSettings(device, 0, "", "sustain_mode", mode === "II", options);
        },
        // S80-27: GLIDE MODE's positions, portamento, off and glissando.
        glide(mode, speed, options) {
          if (!["portamento", "off", "glissando"].includes(mode)) throw new TypeError("synth80's glide is portamento, off or glissando");
          const settings = { glide_mode: mode };
          if (speed !== undefined) settings.glide_speed = speed;
          setSettings(device, 0, "", settings, options);
        },
        tune(coarse, fine, options) { send(device, [[MIDI.CONTROL_CHANGE, synth80_TUNE[0], data(coarse, "coarse")], [MIDI.CONTROL_CHANGE, synth80_TUNE[1], data(fine, "fine")]], options); },
        memory(tones, master, options) {
          if (!Array.isArray(tones) || tones.length !== 2) throw new TypeError("a memory is two tones");
          const settings = Object.assign({}, master || {});
          tones.forEach((one, index) => {
            const tone = typeof one === "string" ? presetTone(one) : one;
            for (const name of Object.keys(tone)) settings["channel_" + (index + 1) + "_" + name] = tone[name];
          });
          device.patch(settings, options);
        },
      });
      props.tones = { value: Object.freeze([tone(0), tone(1)]) };
    } else if (kind === "synth303") {
      let slid = null;
      const velocity = (accent) => (accent ? ACCENT_VELOCITY : PLAIN_VELOCITY);
      methods.push(bendOf(device, 0), programOf(device, 0), {
        // S303-3, S303-13: a slide holds the gate into the next step,
        // whose key is struck before this one is released.
        step(key, options) {
          const o = options || {};
          const at = atOf(o);
          const struck = keyOf(key);
          const stepLength = num(o.length, o.at !== null && typeof o.at === "object" ? o.at.length : undefined, "a step's length");
          if (stepLength === undefined) throw new TypeError("a step's length comes from the Step given as at, or length");
          const gate = num(o.gate, DEFAULT_GATE, "a gate");
          if (!(gate > 0) || gate > 1) throw new RangeError("FIELD_RANGE: a gate is more than 0 and at most 1 of the step");
          const id = idOf(device);
          const before = slid;
          // A slide into the same key is a tie: the key stays down.
          const tie = before === struck;
          slid = o.slide ? struck : null;
          if (o.slide) {
            if (tie) return;
            const messages = [[MIDI.NOTE_ON, struck, velocity(o.accent)]];
            if (before !== null) messages.push([MIDI.NOTE_OFF, before, RELEASE_VELOCITY]);
            port.send(id, messages, at);
            return;
          }
          const length = Math.max(1, Math.round(stepLength * gate * BOUND.AT_UNITS_PER_MS));
          if (tie) {
            // The held key's release, within the horizon of this call.
            port.send(id, [[MIDI.NOTE_OFF, struck, RELEASE_VELOCITY]], Math.min(BOUND.MOST_AT, at + length));
            return;
          }
          port.note(id, 1, struck, velocity(o.accent), length, at);
          if (before !== null) port.send(id, [[MIDI.NOTE_OFF, before, RELEASE_VELOCITY]], at);
        },
        rest(options) {
          if (slid !== null) send(device, [[MIDI.NOTE_OFF, slid, RELEASE_VELOCITY]], options);
          slid = null;
        },
        noteOn(key, options) { send(device, [[MIDI.NOTE_ON, keyOf(key), velocity(options && options.accent)]], options); },
        noteOff(key, options) { send(device, [[MIDI.NOTE_OFF, keyOf(key), RELEASE_VELOCITY]], options); },
        slideSwitch(on, options) { control(device, 0, CC.PORTAMENTO, on ? DATA_MASK : 0, options); },
        pattern(rows) { return synth303Pattern(rows); },
        sequence(pattern, clock, options) { return sequenceOf(device, pattern, clock, options); },
      });
    } else if (kind === "synth808") {
      const drums = KINDS_TABLE.synth808.drums;
      const keyOfDrum = (drum) => {
        if (typeof drum === "number") return data(drum, "a key");
        const found = drums.find((one) => one.name === drum);
        if (!found) throw unknown("drum named", drum);
        return found.key;
      };
      methods.push(programOf(device, 0), {
        hit(drum, options) {
          const velocity = options && options.accent ? ACCENT_VELOCITY : PLAIN_VELOCITY;
          send(device, (Array.isArray(drum) ? drum : [drum]).map((one) => [MIDI.NOTE_ON, keyOfDrum(one), velocity]), options);
        },
        pattern(rows) { return synth808Pattern(rows, drums); },
        sequence(pattern, clock, options) { return sequenceOf(device, pattern, clock, options); },
      });
    } else if (EFFECTS.includes(kind)) {
      methods.push(hearsOf(device));
      const freeze = (field) => {
        let before = null;
        return (on, options) => {
          if (on) {
            if (before === null) before = settingNow(device, field);
            setSettings(device, 0, "", field, KINDS_TABLE[kind].fields[fieldNumber(kind, field)].greatest, options);
          } else if (before !== null) {
            setSettings(device, 0, "", field, before, options);
            before = null;
          }
        };
      };
      if (kind === "tapeecho") {
        methods.push({
          heads(levels, options) {
            const settings = {};
            for (const head of Object.keys(levels || {})) settings["head_" + head] = levels[head];
            setSettings(device, 0, "", settings, options);
          },
        });
      } else if (kind === "hallreverb") {
        methods.push({ freeze: freeze("decay") });
      } else if (kind === "graphicequaliser") {
        // Section 3.5.7 (DEC-8300 item 6): the ten bands at once, each in
        // decibels, checked against its field as set() checks it.
        const bands = KINDS_TABLE[kind].fields.map((field) => field.name).filter((name) => name.startsWith("band_"));
        methods.push({
          bands(gains, options) {
            const settings = {};
            if (Array.isArray(gains)) {
              if (gains.length !== bands.length) throw new RangeError("EQUALISER_BANDS: bands() takes " + bands.length + " gains, lowest band first, not " + gains.length);
              gains.forEach((gain, place) => { settings[bands[place]] = gain; });
            } else if (gains !== null && typeof gains === "object") {
              for (const name of Object.keys(gains)) {
                if (!bands.includes(name)) throw new TypeError("graphicequaliser has no band " + JSON.stringify(name) + "; its bands are " + bands.join(", "));
                settings[name] = gains[name];
              }
            } else {
              throw new TypeError("bands() takes an array of " + bands.length + " gains or a record of bands");
            }
            setSettings(device, 0, "", settings, options);
          },
          flat(options) {
            const settings = {};
            for (const name of bands) settings[name] = 0;
            setSettings(device, 0, "", settings, options);
          },
        });
      } else {
        methods.push(keys(), bendOf(device, 0), {
          modulator(from, options) {
            const o = options || {};
            const source = below(channel, from);
            // BV-4: the modulator heard at its level, and taken from the
            // mix unless kept.
            const named = { modulator: source, take: o.keep ? 0 : 1 << source };
            named["input_" + source] = int(o.level, DATA_MASK, "a level");
            setSettings(device, 0, "", named, o);
          },
          carrier(carrier, options) {
            setSettings(device, 0, "", "carrier", carrierValue(channel, carrier), options);
          },
          hold(down, options) { control(device, 0, CC.HOLD, down ? DATA_MASK : 0, options); },
          freeze: freeze("release"),
        });
      }
    }
    for (const one of methods) mix(device, one);
    Object.defineProperties(device, props);
    return Object.freeze(device);
  }

  // A start's setup list, which the host encodes into the setup block.
  function setupOf(kind, channel, o) {
    const list = [];
    const settings = (pairs) => { for (const [number, value] of pairs) list.push(SETUP.SETTING, number >> 8, number & BYTE, value >> 8, value & BYTE); };
    if (o.patch instanceof Uint8Array) list.push(SETUP.PATCH, 0, o.patch.length >> 8, o.patch.length & BYTE, ...o.patch);
    else if (o.patch !== undefined) settings(panelOf(kind, o.patch));
    // S80-42: both tones from preset tones, by name.
    if (o.tones !== undefined) {
      if (kind !== "synth80" || !Array.isArray(o.tones) || o.tones.length !== 2) throw new TypeError("the start option tones is two preset tones' names, on synth80");
      o.tones.forEach((name, index) => {
        const tone = presetTone(name);
        settings(Object.keys(tone).map((field) => [fieldNumber(kind, "channel_" + (index + 1) + "_" + field), tone[field]]));
      });
    }
    if (o.settings !== undefined) settings(pairsOf(kind, o.settings, ""));
    if (EFFECTS.includes(kind)) {
      const named = {};
      for (const from of Object.keys(o.inputs || {})) named["input_" + below(channel, from)] = o.inputs[from];
      if (o.take !== undefined) named.take = takeMask(channel, o.take);
      settings(pairsOf(kind, named, ""));
      if (o.modulator !== undefined) settings([[fieldNumber(kind, "modulator"), settingValue(kind, fieldNumber(kind, "modulator"), below(channel, o.modulator))]]);
      if (o.carrier !== undefined) settings([[fieldNumber(kind, "carrier"), carrierValue(channel, o.carrier)]]);
    }
    return new Uint8Array(list);
  }

  // ------------------------------------------------------------ patterns and sequences (DEC-7904 item 10)

  function row(text, steps, name) {
    if (text === undefined) return new Array(steps).fill(false);
    if (typeof text !== "string" || !/^[x.]*$/.test(text)) throw new TypeError(name + " is a row of x and .");
    if (text.length > steps) throw new TypeError(name + " is longer than the pattern");
    return Array.from({ length: steps }, (_, index) => text[index] === "x");
  }
  function synth303Pattern(rows) {
    if (!rows || typeof rows.notes !== "string") throw new TypeError("a synth303 pattern has a row of notes");
    const notes = rows.notes.trim().split(/\s+/).filter((one) => one.length > 0).map((one) => (one === "." ? null : keyOf(/^[0-9]+$/.test(one) ? Number(one) : one)));
    const accent = row(rows.accent, notes.length, "accent");
    const slide = row(rows.slide, notes.length, "slide");
    return Object.freeze({ steps: notes.length, play: Object.freeze(notes.map((key, index) => Object.freeze({ key, accent: accent[index], slide: slide[index] }))) });
  }
  function synth808Pattern(rows, drums) {
    if (rows === null || typeof rows !== "object") throw new TypeError("a synth808 pattern is an object of rows");
    for (const name of Object.keys(rows)) if (name !== "accent" && !drums.some((one) => one.name === name)) throw unknown("drum named", name);
    const steps = Object.values(rows).reduce((most, one) => Math.max(most, typeof one === "string" ? one.length : 0), 0);
    const accent = row(rows.accent, steps, "accent");
    const lines = drums.filter((one) => rows[one.name] !== undefined).map((one) => [one.key, row(rows[one.name], steps, one.name)]);
    return Object.freeze({ steps, play: Object.freeze(Array.from({ length: steps }, (_, index) => Object.freeze({ keys: lines.filter((line) => line[1][index]).map((line) => line[0]), accent: accent[index] }))) });
  }
  function playStep(device, one, step) {
    if (one.keys !== undefined) {
      if (one.keys.length > 0) device.hit(one.keys, { accent: one.accent, at: step });
    } else if (one.key === null) {
      device.rest({ at: step });
    } else {
      device.step(one.key, { accent: one.accent, slide: one.slide, at: step });
    }
  }
  function sequenceOf(device, pattern, clock, options) {
    const o = options || {};
    const checked = (one) => {
      if (!one || !Array.isArray(one.play) || one.steps === 0) throw new TypeError("a sequence plays a pattern of this kind with at least one step");
      return one;
    };
    let current = checked(pattern);
    let next = null;
    const fill = o.fill === undefined ? null : checked(o.fill);
    const every = int(o.every, 0, "every");
    let played = 0;
    let firstBar = null;
    const listener = (step) => {
      if (!device.live) return;
      if (next !== null && played % current.steps === 0) {
        current = next;
        next = null;
      }
      if (firstBar === null) firstBar = step.bar;
      const bar = step.bar - firstBar;
      const half = Math.floor(clock.stepsPerBar / 2);
      const useFill = fill !== null && every > 0 && (bar + 1) % every === 0 && step.position >= half;
      const one = useFill ? fill.play[(step.position - half) % fill.steps] : current.play[played % current.steps];
      playStep(device, one, step);
      played += 1;
    };
    clock.addEventListener("step", listener);
    return Object.freeze({
      get step() { return played % current.steps; },
      replace(pattern) { next = checked(pattern); },
      stop() {
        clock.removeEventListener("step", listener);
        if (device.live && device.kind === "synth303") device.rest();
      },
    });
  }

  // ------------------------------------------------------------ the clock (section 3.5.3)

  const DEFAULT_STEPS_PER_BEAT = 4;
  const DEFAULT_BEATS_PER_BAR = 4;
  const DEFAULT_LOOKAHEAD_MS = 100;
  const MS_PER_MINUTE = 60000;
  const running = new Set();
  let timer = null;
  function pumpAll() {
    const now = port.now();
    const hidden = port.hidden();
    for (const clock of Array.from(running)) clock.pump(now, hidden);
    if (running.size === 0 && timer !== null) {
      port.cancel(timer);
      timer = null;
    }
  }
  function clockOptions(given, before) {
    const o = given || {};
    const out = Object.assign({}, before);
    if (o.tempo !== undefined) {
      out.tempo = num(o.tempo, undefined, "a tempo");
      if (!(out.tempo > 0)) throw new RangeError("FIELD_RANGE: a tempo is more than 0 beats a minute");
      out.period = undefined;
    }
    if (o.period !== undefined) {
      out.period = num(o.period, undefined, "a period");
      if (!(out.period > 0)) throw new RangeError("FIELD_RANGE: a period is more than 0 milliseconds");
    }
    out.stepsPerBeat = int(o.stepsPerBeat, out.stepsPerBeat, "steps a beat");
    out.beatsPerBar = int(o.beatsPerBar, out.beatsPerBar, "beats a bar");
    if (out.stepsPerBeat < 1 || out.beatsPerBar < 1) throw new RangeError("FIELD_RANGE: steps a beat and beats a bar are at least 1");
    out.swing = num(o.swing, out.swing, "swing");
    if (out.swing < 0 || out.swing > 1) throw new RangeError("FIELD_RANGE: swing is 0 to 1");
    out.lookahead = num(o.lookahead, out.lookahead, "a look-ahead");
    if (out.lookahead < 0 || out.lookahead > BOUND.SCHEDULE_HORIZON_MS) throw new RangeError("SCHEDULE_HORIZON_MS: a look-ahead is 0 to " + BOUND.SCHEDULE_HORIZON_MS + " milliseconds");
    if (out.tempo === undefined && out.period === undefined) throw new TypeError("a clock has a tempo or a period");
    return out;
  }
  class Clock {
    #options;
    #listeners = [];
    #running = false;
    // Steps from `#baseIndex` fall at `#base` plus their count times the
    // step's length: computed, never summed (section 3.5.3).
    #base = 0;
    #baseIndex = 0;
    #index = 0;
    constructor(options) {
      this.#options = clockOptions(options, { stepsPerBeat: DEFAULT_STEPS_PER_BEAT, beatsPerBar: DEFAULT_BEATS_PER_BAR, swing: 0, lookahead: DEFAULT_LOOKAHEAD_MS });
      Object.freeze(this);
    }
    get period() { return this.#options.period !== undefined ? this.#options.period : MS_PER_MINUTE / (this.#options.tempo * this.#options.stepsPerBeat); }
    get tempo() { return this.#options.tempo !== undefined ? this.#options.tempo : MS_PER_MINUTE / (this.period * this.#options.stepsPerBeat); }
    get beat() { return this.period * this.#options.stepsPerBeat; }
    get stepsPerBar() { return this.#options.stepsPerBeat * this.#options.beatsPerBar; }
    get running() { return this.#running; }
    #timeOf(index) {
      const swing = index % 2 === 1 ? this.#options.swing * this.period : 0;
      return this.#base + (index - this.#baseIndex) * this.period + swing;
    }
    start(options) {
      this.#base = port.now() + atOf(options) / BOUND.AT_UNITS_PER_MS;
      this.#baseIndex = 0;
      this.#index = 0;
      this.#running = true;
      running.add(this);
      if (timer === null) timer = port.every(pumpAll);
      this.pump(port.now(), port.hidden());
    }
    stop() {
      this.#running = false;
      running.delete(this);
    }
    set(options) {
      const before = this.#timeOf(this.#index) - (this.#index % 2 === 1 ? this.#options.swing * this.period : 0);
      this.#options = clockOptions(options, this.#options);
      this.#base = before;
      this.#baseIndex = this.#index;
    }
    addEventListener(type, listener) {
      if (type !== "step" || typeof listener !== "function") throw new TypeError("a clock raises step events to a function");
      if (!this.#listeners.includes(listener)) this.#listeners.push(listener);
    }
    removeEventListener(type, listener) {
      const index = this.#listeners.indexOf(listener);
      if (type === "step" && index >= 0) this.#listeners.splice(index, 1);
    }
    pump(now, hidden) {
      const ahead = hidden ? BOUND.SCHEDULE_HORIZON_MS : this.#options.lookahead;
      const until = now + Math.min(ahead, BOUND.SCHEDULE_HORIZON_MS);
      while (this.#running && this.#timeOf(this.#index) < until) {
        const index = this.#index;
        const time = this.#timeOf(index);
        const perBar = this.stepsPerBar;
        const position = index % perBar;
        const step = Object.freeze({
          index,
          position,
          beat: Math.floor(position / this.#options.stepsPerBeat),
          bar: Math.floor(index / perBar),
          at: Math.min(BOUND.SCHEDULE_HORIZON_MS, Math.max(0, time - now)),
          length: this.#timeOf(index + 1) - time,
        });
        this.#index = index + 1;
        for (const listener of this.#listeners.slice()) listener(step);
      }
    }
  }

  // ------------------------------------------------------------ the mixer (section 3.5.5)

  class AudioChannel {
    #number;
    constructor(number) {
      this.#number = number;
      Object.freeze(this);
    }
    get number() { return this.#number; }
    play(sound, options) {
      const o = options || {};
      const handle = int(sound, undefined, "a sound");
      const flags = (o.loop ? 1 : 0) | (o.after ? 2 : 0);
      const id = port.play(this.#number, handle, int(o.gain, BOUND.MAX_GAIN, "gain"), flags, fadeOf(o), int(o.duck, 0, "duck"), atOf(o));
      channelEnded(this.#number);
      if (!id) return null;
      return deviceOf(port.kindOfSound(handle), this, id, {});
    }
    start(kind, options) {
      if (typeof kind !== "string" || !Object.prototype.hasOwnProperty.call(KINDS_TABLE, kind)) throw new TypeError("kind is one of " + Object.keys(KINDS_TABLE).join(", "));
      const o = options || {};
      const described = KINDS_TABLE[kind];
      let option = 0;
      let split = 0;
      if (synth6581_KINDS.includes(kind)) {
        option = CLOCKS[o.clock === undefined ? "pal" : o.clock];
        if (option === undefined) throw new TypeError("a chip's clock is pal or ntsc");
      } else if (kind === "synth8") {
        option = KEY_MODES[o.keyMode === undefined ? "whole" : o.keyMode];
        if (option === undefined) throw new TypeError("synth8's key mode is whole, dual or split");
        split = o.split === undefined ? DEFAULT_SPLIT : keyOf(o.split);
      }
      const setup = setupOf(kind, this, o);
      const id = port.start(this.#number, described.code, described.variant, int(o.gain, BOUND.MAX_GAIN, "gain"), fadeOf(o), int(o.duck, 0, "duck"), option, split, atOf(o), setup);
      return deviceOf(kind, this, id, o);
    }
    gain(gain, options) { port.gain(this.#number, int(gain, undefined, "gain"), fadeOf(options), atOf(options)); }
    stop(options) {
      port.stop(this.#number, fadeOf(options), atOf(options));
      channelEnded(this.#number);
    }
    watch(value) {
      // The channel's ten octave band levels, lowest first, 0 until the
      // first step reads them: one watch (section 3.5.8; DEC-8300 item 7).
      if (value === "bands") {
        return new Watched(watchItem(TARGET_CHANNEL, this.#number, BOUND.SPACE_BANDS, 0, 0, 0, 0), Object.freeze(new Array(BOUND.SPECTRUM_BANDS).fill(0)));
      }
      const index = CHANNEL_VALUES.indexOf(value);
      if (index < 0) throw new TypeError("a channel's watched value is one of " + CHANNEL_VALUES.join(", ") + ", bands");
      return new Watched(watchItem(TARGET_CHANNEL, this.#number, SPACE_SOUND, index, 0, 0, 0));
    }
  }

  const channels = [];
  for (let number = 0; number < BOUND.AUDIO_CHANNELS; number += 1) channels.push(new AudioChannel(number));

  // ------------------------------------------------------------ patches both ways (section 3.5.4)

  const patch = Object.freeze({
    pack(kind, settings) {
      if (!Object.prototype.hasOwnProperty.call(KINDS_TABLE, kind)) throw unknown("kind", kind);
      return port.pack(KINDS_TABLE[kind].code, KINDS_TABLE[kind].variant, settingsBytes(pairsOf(kind, settings, "")));
    },
    unpack(kind, bytes) {
      if (!Object.prototype.hasOwnProperty.call(KINDS_TABLE, kind)) throw unknown("kind", kind);
      const pairs = port.unpack(KINDS_TABLE[kind].code, KINDS_TABLE[kind].variant, bytesOf(bytes, "a patch"));
      const out = {};
      for (let index = 0; index + 4 <= pairs.length; index += 4) {
        const number = (pairs[index] << 8) | pairs[index + 1];
        const value = (pairs[index + 2] << 8) | pairs[index + 3];
        const field = KINDS_TABLE[kind].fields[number];
        if (field) out[field.name] = field.values.length > 0 ? positionValue(field, value) : value;
      }
      return Object.freeze(out);
    },
  });

  // Event 25's reasons (section 3.5.10): refused, or a step of the render
  // budget's ladder.
  const REFUSED = { 1: "start", 2: "queue", 3: "budget" };
  const DEGRADED = { 4: "voices", 5: "ahead", 6: "stopped", 7: "restored" };

  return Object.freeze({
    channels: Object.freeze(channels),
    kinds: KINDS,
    patch,
    clock(options) { return new Clock(options); },
    get budget() {
      const used = port.used();
      return Object.freeze({ used, left: Math.max(0, BOUND.SOUND_COMMAND_BUDGET - used) });
    },
    // The kind of a loaded sound by its codec and variant (N6): "opus"
    // for a sampled sound.
    kindName(code, variant) {
      for (const name of Object.keys(KINDS_TABLE)) if (KINDS_TABLE[name].code === code && KINDS_TABLE[name].variant === variant) return name;
      return "opus";
    },
    // Event 25: its type and fields. A start refused, or a device the
    // ladder stopped, is no longer live.
    reported(channel, local, reason) {
      const device = byId.get(local) || null;
      if (reason === 1 || reason === 6) ended(device);
      if (DEGRADED[reason]) return { type: "degraded", fields: { channel, device, step: DEGRADED[reason] } };
      return { type: "refused", fields: { channel, device, reason: REFUSED[reason] || "start" } };
    },
  });
}
