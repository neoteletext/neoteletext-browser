
// The device layer of `nt.sound`, version 3 (script-api.md section 3.5;
// rdm DEC-7830, built by TODO-7831): the mixer's channels, the local
// sounds a script starts or plays, and the values it watches.
//
// It is self-contained (rdm TODO-7883): it reaches the host only through
// the `port` it is given, and names nothing of the prelude around it, so
// that the same layer can later drive the instruments over another port.
// The port is:
//   kinds, midi, bounds          the tables: KINDS (section 3.5.3), MIDI's numbers, the bounds it names
//   play(channel, sound, gain, flags, fade, duck) => local id or 0
//   stop(channel, fade)          gain(channel, gain, fade)
//   start(channel, code, variant, gain, fade, duck, option, split, setup) => local id
//   send(local, messages)        channel voice messages [status, data1, data2], all sent or none
//   note(local, channel, key, velocity, ticks)
//   message(local, form, first, second, bytes)
//                                a system exclusive message (form 0), a patch (1), register writes (2) or an effect's setting (3)
//   end(local, fade)             watch(list) and watched(index)
//   kindOfSound(handle) => a kind's name or null
// A port throws the API's errors itself. This layer checks only what it
// must to build a message; every check that matters is the port's.
//
// Each device's surface is its own (DEC-7880): a chip writes registers
// and has no notes, an effect is set by its fields, an instrument speaks
// its family's MIDI, and the layer adds no meaning to any of them.

function soundDevices(port) {
  "use strict";
  const KINDS = port.kinds;
  const MIDI = port.midi;
  const BOUND = port.bounds;
  const CHIPS = ["synth6581", "synth8580"];
  const EFFECTS = ["tapeecho", "hallreverb", "bandvocoder"];
  const VOCODER = "bandvocoder";
  const FORM = { SYSTEM_EXCLUSIVE: 0, PATCH: 1, REGISTERS: 2, SETTING: 3 };
  const SETUP = { PATCH: 1, CONTROL: 2, SETTING: 3, REGISTERS: 4 };
  const KEY_MODES = { whole: 0, dual: 1, split: 2 };
  const CLOCKS = { pal: 0, ntsc: 1 };
  const DEFAULT_SPLIT = 60;
  const DEFAULT_VELOCITY = 100;
  const RELEASE_VELOCITY = 64;
  const DEFAULT_TICKS = 15;
  const BEND_MOST = 16383;
  const BEND_BITS = 7;
  const DATA_MASK = 0x7f;
  const NULL_PARAMETER = 0x7f;
  const BYTE = 0xff;
  // RULE-27's values of a channel and RULE-28's classes, in their order.
  const CHANNEL_VALUES = ["playing", "level", "handle", "gain", "local"];
  const CLASSES = { program: 0, notes: 1, note: 2, velocity: 3, field: 4, envelopeStage: 5, envelopeLevel: 6, voices: 7, controller: 8, bend: 9 };
  const SPACE_SOUND = 5;
  const SPACE_SYNTH = 6;
  const TARGET_CHANNEL = 0;
  const TARGET_LOCAL = 1;
  const PART_SHIFT = 8;

  function int(value, fallback, name) {
    if (value === undefined) return fallback;
    if (typeof value !== "number" || !Number.isInteger(value)) throw new TypeError(name + " is a whole number");
    return value;
  }
  function midiChannel(options) {
    const channel = int(options && options.channel, 1, "a MIDI channel");
    if (channel < 1 || channel > BOUND.MIDI_CHANNELS) throw new RangeError("MIDI_CHANNELS: a MIDI channel is 1 to " + BOUND.MIDI_CHANNELS);
    return channel - 1;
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
  function ramp(options) { return int(options && options.fade, BOUND.MIN_FADE_MS, "a fade"); }
  function fieldIndex(kind, name) {
    const index = KINDS[kind].fields.findIndex((field) => field.name === name);
    if (index < 0) throw new TypeError("the kind " + kind + " has no field " + String(name));
    return index;
  }

  // Watching (section 3.5.7): the context's one list, sent whole when it
  // changes; a value is read from what the last step carried.
  const watches = [];
  function sendWatches() {
    const list = new Int32Array(watches.length * 7);
    watches.forEach((one, index) => list.set(one.item, index * 7));
    port.watch(list);
  }
  class Watched {
    #item;
    #last = 0;
    constructor(item) {
      if (watches.length >= BOUND.MAX_WATCHED) throw new RangeError("MAX_WATCHED: a context watches at most " + BOUND.MAX_WATCHED + " values");
      this.#item = item;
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
      if (index >= 0) this.#last = port.watched(index);
      return this.#last;
    }
    remove() {
      const index = watches.indexOf(this);
      if (index < 0) return;
      this.#last = port.watched(index);
      watches.splice(index, 1);
      sendWatches();
    }
  }
  function watchItem(target, number, space, b, part, kindClass, d) {
    return [target, number, space, 0, b, (part << PART_SHIFT) | kindClass, d];
  }

  // The local sounds: each live one by its id, and the one on each channel.
  const state = new WeakMap();
  const byId = new Map();
  const onChannel = [];
  function idOf(device) {
    const held = state.get(device);
    if (!held || !held.live) throw new TypeError("the local sound is no longer live");
    return held.id;
  }
  function ended(device) {
    const held = device && state.get(device);
    if (!held || !held.live) return;
    held.live = false;
    byId.delete(held.id);
    if (onChannel[held.channel.number] === device) onChannel[held.channel.number] = null;
  }

  class LocalSound {
    constructor(kind, channel, id) {
      state.set(this, { kind, channel, id, live: true });
      byId.set(id, this);
      ended(onChannel[channel.number]);
      onChannel[channel.number] = this;
    }
    get kind() { return state.get(this).kind; }
    get channel() { return state.get(this).channel; }
    get live() { return state.get(this).live; }
    stop(options) {
      port.end(idOf(this), ramp(options));
      ended(this);
    }
  }

  // Note on, note off, a held note and a bend, which a MIDI instrument
  // and a vocoder's carrier share (MIDI 1.0's channel voice messages).
  function noteOn(device, key, velocity, options) {
    port.send(idOf(device), [[MIDI.NOTE_ON | midiChannel(options), int(key, undefined, "a key"), int(velocity, undefined, "a velocity")]]);
  }
  function noteOff(device, key, options) {
    const velocity = int(options && options.velocity, RELEASE_VELOCITY, "a velocity");
    port.send(idOf(device), [[MIDI.NOTE_OFF | midiChannel(options), int(key, undefined, "a key"), velocity]]);
  }
  function note(device, key, options) {
    const o = options || {};
    port.note(idOf(device), midiChannel(o) + 1, int(key, undefined, "a key"), int(o.velocity, DEFAULT_VELOCITY, "a velocity"), int(o.ticks, DEFAULT_TICKS, "ticks"));
  }
  function bend(device, value, options) {
    const amount = int(value, undefined, "a bend");
    if (amount < 0 || amount > BEND_MOST) throw new RangeError("MAX_MIDI_BEND: a bend is 0 to " + BEND_MOST);
    port.send(idOf(device), [[MIDI.PITCH_BEND | midiChannel(options), amount & DATA_MASK, amount >> BEND_BITS]]);
  }
  function control(device, channel, controller, value) {
    port.send(idOf(device), [[MIDI.CONTROL_CHANGE | channel, int(controller, undefined, "a controller"), int(value, undefined, "a value")]]);
  }

  // A synthesizer that speaks MIDI (section 3.5.4).
  class MidiInstrument extends LocalSound {
    noteOn(key, velocity, options) { noteOn(this, key, velocity, options); }
    noteOff(key, options) { noteOff(this, key, options); }
    note(key, options) { note(this, key, options); }
    control(controller, value, options) { control(this, midiChannel(options), controller, value); }
    program(program, options) {
      const channel = midiChannel(options);
      const bank = options && options.bank;
      const messages = [];
      if (bank && bank.msb !== undefined) messages.push([MIDI.CONTROL_CHANGE | channel, MIDI.BANK_SELECT, int(bank.msb, undefined, "a bank's msb")]);
      if (bank && bank.lsb !== undefined) messages.push([MIDI.CONTROL_CHANGE | channel, MIDI.BANK_SELECT_FINE, int(bank.lsb, undefined, "a bank's lsb")]);
      messages.push([MIDI.PROGRAM_CHANGE | channel, int(program, undefined, "a program"), 0]);
      port.send(idOf(this), messages);
    }
    bend(value, options) { bend(this, value, options); }
    // Registered parameter 0, then the null parameter (MIDI-90).
    bendRange(semitones, cents, options) {
      const channel = MIDI.CONTROL_CHANGE | midiChannel(options);
      port.send(idOf(this), [
        [channel, MIDI.RPN_COARSE, 0],
        [channel, MIDI.RPN_FINE, 0],
        [channel, MIDI.DATA_ENTRY, int(semitones, undefined, "semitones")],
        [channel, MIDI.DATA_ENTRY_FINE, int(cents, 0, "cents")],
        [channel, MIDI.RPN_COARSE, NULL_PARAMETER],
        [channel, MIDI.RPN_FINE, NULL_PARAMETER],
      ]);
    }
    allSoundOff(options) { control(this, midiChannel(options), MIDI.ALL_SOUND_OFF, 0); }
    allNotesOff(options) { control(this, midiChannel(options), MIDI.ALL_NOTES_OFF, 0); }
    resetAllControllers(options) { control(this, midiChannel(options), MIDI.RESET_ALL_CONTROLLERS, 0); }
    patch(bytes, options) { port.message(idOf(this), FORM.PATCH, midiChannel(options) + 1, 0, bytesOf(bytes, "a patch")); }
    systemExclusive(bytes) { port.message(idOf(this), FORM.SYSTEM_EXCLUSIVE, 0, 0, bytesOf(bytes, "a system exclusive message")); }
    watch(value) {
      const asked = value || {};
      const kindClass = CLASSES[asked.value];
      if (kindClass === undefined) throw new TypeError("an instrument's watched value is one of " + Object.keys(CLASSES).join(", "));
      const part = midiChannel(asked);
      let index = 0;
      if (asked.value === "note" || asked.value === "velocity") index = int(asked.key, undefined, "a key");
      else if (asked.value === "controller") index = int(asked.controller, undefined, "a controller");
      else if (asked.value === "field") index = fieldIndex(this.kind, asked.field);
      return new Watched(watchItem(TARGET_LOCAL, idOf(this), SPACE_SYNTH, 0, part, kindClass, index));
    }
  }

  // synth6581 and synth8580: ASID's register data, nothing else (3.5.5).
  class RegisterChip extends LocalSound {
    write(registers) {
      if (registers === null || typeof registers !== "object") throw new TypeError("register writes are a record from ASID register ID to byte");
      const ids = Object.keys(registers);
      const pairs = new Uint8Array(ids.length * 2);
      ids.forEach((id, index) => {
        const number = Number(id);
        if (!Number.isInteger(number) || number < 0 || number >= BOUND.REGISTER_IDS) throw new RangeError("REGISTER_IDS: an ASID register ID is 0 to " + (BOUND.REGISTER_IDS - 1));
        pairs[index * 2] = number;
        pairs[index * 2 + 1] = byte(registers[id], "a register's value");
      });
      port.message(idOf(this), FORM.REGISTERS, 0, 0, pairs);
    }
    watch(value) {
      const asked = value || {};
      if (asked.value === "register") {
        const id = int(asked.id, undefined, "a register ID");
        return new Watched(watchItem(TARGET_LOCAL, idOf(this), SPACE_SYNTH, 0, 0, CLASSES.field, id));
      }
      if (asked.value === "envelopeStage" || asked.value === "envelopeLevel" || asked.value === "voices") {
        const voice = int(asked.voice, undefined, "a voice");
        if (voice < 1 || voice > 3) throw new RangeError("VOICES: a chip's voice is 1 to 3");
        return new Watched(watchItem(TARGET_LOCAL, idOf(this), SPACE_SYNTH, 0, voice - 1, CLASSES[asked.value], 0));
      }
      throw new TypeError("a chip's watched value is register, envelopeStage, envelopeLevel or voices");
    }
  }

  // An effect on its channel, hearing the channels below it (3.5.6).
  function below(channel, from) {
    const number = int(Number(from), undefined, "a channel");
    if (number < 0 || number >= channel.number) throw new RangeError("AUDIO_CHANNELS: an effect hears only the channels below its own");
    return number;
  }
  function takeMask(channel, channels) {
    if (!Array.isArray(channels)) throw new TypeError("the channels taken are an array");
    return channels.reduce((mask, one) => mask | (1 << below(channel, one)), 0);
  }
  class Effect extends LocalSound {
    input(from, level) { control(this, 0, MIDI.INPUT_LEVEL_FIRST + below(this.channel, from), level); }
    take(channels) { control(this, 0, MIDI.TAKE_MASK, takeMask(this.channel, channels)); }
    set(field, value) { port.message(idOf(this), FORM.SETTING, fieldIndex(this.kind, field), int(value, undefined, "a setting"), undefined); }
    control(controller, value) { control(this, 0, controller, value); }
    clear() { control(this, 0, MIDI.ALL_SOUND_OFF, 0); }
    watch(value) {
      const asked = value || {};
      if (asked.value !== "field") throw new TypeError("an effect's watched value is a field");
      return new Watched(watchItem(TARGET_LOCAL, idOf(this), SPACE_SYNTH, 0, 0, CLASSES.field, fieldIndex(this.kind, asked.field)));
    }
  }
  // bandvocoder, whose own carrier plays notes (BV-2).
  class Vocoder extends Effect {
    noteOn(key, velocity) { noteOn(this, key, velocity, undefined); }
    noteOff(key) { noteOff(this, key, undefined); }
    note(key, options) { note(this, key, { velocity: options && options.velocity, ticks: options && options.ticks }); }
    bend(value) { bend(this, value, undefined); }
  }

  function deviceOf(kind, channel, id) {
    if (kind === VOCODER) return Object.freeze(new Vocoder(kind, channel, id));
    if (EFFECTS.includes(kind)) return Object.freeze(new Effect(kind, channel, id));
    if (CHIPS.includes(kind)) return Object.freeze(new RegisterChip(kind, channel, id));
    return Object.freeze(new MidiInstrument(kind, channel, id));
  }

  // A start's setup list, which the host encodes into the setup block.
  function setupOf(kind, channel, o) {
    const list = [];
    const patch = (bytes, partChannel) => {
      const data = bytesOf(bytes, "a patch");
      list.push(SETUP.PATCH, partChannel, data.length >> 8, data.length & BYTE, ...data);
    };
    if (CHIPS.includes(kind)) {
      if (o.patch !== undefined) patch(o.patch, 0);
    } else if (EFFECTS.includes(kind)) {
      for (const from of Object.keys(o.inputs || {})) list.push(SETUP.CONTROL, 0, MIDI.INPUT_LEVEL_FIRST + below(channel, from), byte(o.inputs[from], "an input level"));
      if (o.take !== undefined) list.push(SETUP.CONTROL, 0, MIDI.TAKE_MASK, takeMask(channel, o.take));
      for (const name of Object.keys(o.settings || {})) {
        const value = int(o.settings[name], undefined, "a setting");
        if (value < 0 || value > 0xffff) throw new RangeError("FIELD_RANGE: a setting is within its field's least and greatest");
        list.push(SETUP.SETTING, fieldIndex(kind, name), value >> 8, value & BYTE);
      }
    } else {
      for (const one of o.patches || []) patch(one.bytes, midiChannel(one));
      for (const one of o.controls || []) list.push(SETUP.CONTROL, midiChannel(one), byte(one.controller, "a controller"), byte(one.value, "a value"));
    }
    return new Uint8Array(list);
  }

  // One audio channel of the mixer (section 3.5.2).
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
      const id = port.play(this.#number, handle, int(o.gain, BOUND.MAX_GAIN, "gain"), flags, ramp(o), int(o.duck, 0, "duck"));
      ended(onChannel[this.#number]);
      if (!id) return null;
      return deviceOf(port.kindOfSound(handle), this, id);
    }
    start(kind, options) {
      if (typeof kind !== "string" || !Object.prototype.hasOwnProperty.call(KINDS, kind)) throw new TypeError("kind is one of " + Object.keys(KINDS).join(", "));
      const o = options || {};
      const described = KINDS[kind];
      let option = 0;
      let split = 0;
      if (CHIPS.includes(kind)) {
        option = CLOCKS[o.clock === undefined ? "pal" : o.clock];
        if (option === undefined) throw new TypeError("a chip's clock is pal or ntsc");
      } else if (kind === "synth8") {
        option = KEY_MODES[o.keyMode === undefined ? "whole" : o.keyMode];
        if (option === undefined) throw new TypeError("synth8's key mode is whole, dual or split");
        split = int(o.split, DEFAULT_SPLIT, "a split key");
      }
      const setup = setupOf(kind, this, o);
      const id = port.start(this.#number, described.code, described.variant, int(o.gain, BOUND.MAX_GAIN, "gain"), ramp(o), int(o.duck, 0, "duck"), option, split, setup);
      return deviceOf(kind, this, id);
    }
    gain(gain, options) { port.gain(this.#number, int(gain, undefined, "gain"), ramp(options)); }
    stop(options) {
      port.stop(this.#number, ramp(options));
      ended(onChannel[this.#number]);
    }
    watch(value) {
      const index = CHANNEL_VALUES.indexOf(value);
      if (index < 0) throw new TypeError("a channel's watched value is one of " + CHANNEL_VALUES.join(", "));
      return new Watched(watchItem(TARGET_CHANNEL, this.#number, SPACE_SOUND, index, 0, 0, 0));
    }
  }

  const channels = [];
  for (let number = 0; number < BOUND.AUDIO_CHANNELS; number += 1) {
    channels.push(new AudioChannel(number));
    onChannel.push(null);
  }
  return Object.freeze({
    channels: Object.freeze(channels),
    kinds: KINDS,
    // The kind of a loaded sound by its codec and variant (N6): "opus"
    // for a sampled sound.
    kindName(code, variant) {
      for (const name of Object.keys(KINDS)) if (KINDS[name].code === code && KINDS[name].variant === variant) return name;
      return "opus";
    },
    // Event 25: a start refused ends its local sound.
    refused(channel, local, start) {
      if (start) ended(byId.get(local));
    },
  });
}
