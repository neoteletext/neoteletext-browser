
// The teletext API, `nt.teletext`, version 3 (script-api.md section 5;
// TODO-7734 step 4): the Level 1 page plane, the local enhancement data
// as a program of triplets with its encoders, Local Objects, the Colour
// Map, controls, and text's measure and languages, under EN 300 706's own
// names. It follows the shared core in the same function, with the table
// TT written in front by the host (teletext.rs). Like the core it only
// turns calls into flat host calls, documents as JSON (section 10.2):
// every check that matters is the host's.
let teletextApi;
// What the sprites' part, which follows, takes from this one and gives it.
let teletextHelpers;
let teletextSprites;
{
  const COLOUR8 = Object.freeze({ black: 0, red: 1, green: 2, yellow: 3, blue: 4, magenta: 5, cyan: 6, white: 7 });
  const SIZES = Object.freeze({ normal: 1, "double-height": 2, "double-width": 3, "double-size": 4 });
  const LOOKS = Object.freeze([null, "hover", "pressed"]);
  // TT_LEVEL's codes as the standard numbers the levels (clauses 10.1 and
  // 10.2; DEC-7834 item 58).
  const LEVELS = Object.freeze({ 10: 1, 15: 1.5, 25: 2.5, 35: 3.5 });

  const optionsOf = (options) => {
    if (options === undefined) return {};
    if (options === null || typeof options !== "object") throw new TypeError("the options are an object");
    return options;
  };
  // A spacing attribute's colour: CLUT 0's eight, 0 to 7 or by name
  // (Table 26).
  const colour8 = (value, name) => {
    if (value === undefined) return TT.NONE;
    if (typeof value === "string") {
      if (!Object.prototype.hasOwnProperty.call(COLOUR8, value)) throw new TypeError(name + " is 0 to 7 or one of " + Object.keys(COLOUR8).join(", "));
      return COLOUR8[value];
    }
    const colour = whole(value, undefined, name);
    if (colour < 0) throw new RangeError("COLOURS: " + name + " is 0 to 7, not " + colour);
    return colour;
  };
  // A Colour Map entry, 0 to 31, or one of CLUT 0's names (Table 30).
  const entryOf = (value, name) => {
    if (value === undefined) return TT.NONE;
    if (typeof value === "string" && Object.prototype.hasOwnProperty.call(COLOUR8, value)) return COLOUR8[value];
    const entry = whole(value, undefined, name);
    if (entry < 0) throw new RangeError("COLOUR_MAP_ENTRIES: " + name + " is a Colour Map entry, 0 to 31, not " + entry);
    return entry;
  };
  const onOff = (value, shift, name) => {
    if (value === undefined) return TT.NOT_GIVEN;
    if (typeof value !== "boolean") throw new TypeError(name + " is true or false");
    return (value ? TT.ON : TT.OFF) << shift;
  };
  const mosaicOf = (value) => {
    if (value === undefined) return TT.NOT_GIVEN;
    if (value === false) return TT.OFF << TT.MOSAIC_SHIFT;
    if (value === "contiguous") return TT.ON << TT.MOSAIC_SHIFT;
    if (value === "separated") return TT.SEPARATED << TT.MOSAIC_SHIFT;
    throw new TypeError("mosaic is false, \"contiguous\" or \"separated\"");
  };
  const sizeOf = (value) => {
    if (value === undefined) return 0;
    if (typeof value !== "string" || !Object.prototype.hasOwnProperty.call(SIZES, value)) throw new TypeError("size is one of " + Object.keys(SIZES).join(", "));
    return SIZES[value];
  };
  // Text is given to the encoder in normalisation form C, as it asks.
  const textOf = (text) => {
    if (typeof text !== "string") throw new TypeError("text is a string");
    return text.normalize("NFC");
  };
  const codesOf = (codes) => {
    if (!(codes instanceof Uint8Array)) throw new TypeError("codes is a Uint8Array");
    return codes;
  };
  // The engine's languages, asked for once: a call names one by its place.
  let languageList = null;
  const languageTags = () => {
    if (!languageList) languageList = JSON.parse(host(OP.TT_LANGUAGES));
    return languageList;
  };
  const languageOf = (tag) => {
    if (tag === undefined) return TT.NONE;
    const index = languageTags().findIndex((language) => language.tag === tag);
    if (index < 0) throw new TypeError("language is a tag of nt.teletext.languages()");
    return index;
  };
  // "#rgb", the twelve bits of clause 9.4.2.2's Colour Map Entry Coding;
  // nothing finer exists, so "#rrggbb" is refused (section 5).
  const rgb12 = (colour) => {
    const match = typeof colour === "string" ? /^#([0-9a-fA-F]{3})$/.exec(colour) : null;
    if (!match) throw new TypeError("a colour is \"#rgb\", three hexadecimal digits");
    return parseInt(match[1], 16);
  };
  // Only the members `known` names, as the host's closed documents
  // (section 3.11).
  const closed = (options, known, what) => {
    for (const name of Object.keys(options)) if (!known.includes(name)) throw new TypeError(what + " has no member " + JSON.stringify(name) + "; it has " + known.join(", "));
  };

  const page = Object.freeze({
    put(row, column, text, style) {
      const o = optionsOf(style);
      const flags = onOff(o.flash, TT.FLASH_SHIFT, "flash") | onOff(o.conceal, TT.CONCEAL_SHIFT, "conceal") | onOff(o.box, TT.BOX_SHIFT, "box")
        | onOff(o.holdMosaics, TT.HOLD_SHIFT, "holdMosaics") | mosaicOf(o.mosaic);
      closed(o, ["foreground", "background", "size", "flash", "conceal", "box", "mosaic", "holdMosaics", "language"], "a spacing style");
      return host(OP.TT_PUT, row, column, colour8(o.foreground, "foreground"), colour8(o.background, "background"), sizeOf(o.size), flags, languageOf(o.language), textOf(text));
    },
    codes(row, column, codes) { host(OP.TT_CODES, row, column, codesOf(codes)); },
    blit(codes) { host(OP.TT_BLIT, codesOf(codes)); },
    at(row, column) { return host(OP.TT_AT, row, column); },
    clear(firstRow = TT.FIRST_ROW, lastRow = TT.LAST_ROW) { host(OP.TT_CLEAR, firstRow, lastRow); },
    scroll(firstRow, lastRow, rows) { host(OP.TT_SCROLL, firstRow, lastRow, rows); },
    // Packet X/28/0 Format 1, each field by Table 4's name.
    settings(settings) { host(OP.TT_SETTINGS, JSON.stringify(optionsOf(settings))); },
  });

  // The local enhancement data (sections 5.2 and 5.3): each encoder gives
  // back the triplets it wrote, as the host wrote them.
  const program = (triplets) => {
    if (!Array.isArray(triplets)) throw new TypeError("a program is an array of triplets");
    return host(OP.TT_ENHANCEMENT_PROGRAM, JSON.stringify(triplets));
  };
  const enhancement = Object.freeze({
    program,
    put(row, column, text, style) {
      const document = { text: textOf(text) };
      if (style !== undefined) {
        const o = Object.assign({}, optionsOf(style));
        if (typeof o.fallback === "string") o.fallback = o.fallback.normalize("NFC");
        document.style = o;
      }
      return Object.freeze(JSON.parse(host(OP.TT_ENHANCEMENT_PUT, row, column, JSON.stringify(document))));
    },
    fill(row, column, rows, columns, style) {
      return Object.freeze(JSON.parse(host(OP.TT_ENHANCEMENT_FILL, row, column, rows, columns, JSON.stringify(optionsOf(style)))));
    },
    fullRowColour(row, colour, options) {
      const o = optionsOf(options);
      closed(o, ["toBottom"], "fullRowColour's options");
      const triplet = { function: "fullRowColour", row, colour };
      if (o.toBottom !== undefined) triplet.toBottom = o.toBottom;
      program([triplet]);
      return Object.freeze([Object.freeze(triplet)]);
    },
    fullScreenColour(colour) {
      const triplet = { function: "fullScreenColour", colour };
      program([triplet]);
      return Object.freeze([Object.freeze(triplet)]);
    },
    clear() { host(OP.TT_ENHANCEMENT_CLEAR); },
    cost() { return JSON.parse(host(OP.TT_ENHANCEMENT_COST)); },
  });

  const colourMap = Object.freeze({
    define(name, colour, options) {
      if (typeof name !== "string") throw new TypeError("a colour's name is a string");
      const o = optionsOf(options);
      closed(o, ["level35"], "colourMap.define's options");
      if (o.level35 !== undefined && typeof o.level35 !== "boolean") throw new TypeError("level35 is true or false");
      return host(OP.TT_COLOUR_DEFINE, rgb12(colour), o.level35 ? 1 : 0, name);
    },
    set(entry, colour) { host(OP.TT_COLOUR_SET, whole(entry, undefined, "entry"), rgb12(colour)); },
  });

  // Every bound of section 5 with its value, each from the Rust constant
  // that defines it (section 10.6).
  const limits = {};
  for (const name of Object.keys(TT)) if (name.startsWith("LIMIT_")) limits[name.slice("LIMIT_".length)] = TT[name];
  Object.freeze(limits);

  // Controls (section 5.7), by handle as version 1 had them until the
  // operations by id (160 to 165) are built: things, whose pointer events
  // go on to nt.
  const controlStates = new WeakMap();
  const stateOf = (control) => {
    const state = controlStates.get(control);
    if (!state) throw new TypeError("not a control");
    return state;
  };
  const liveOf = (control) => {
    const state = stateOf(control);
    if (state.removed) throw new TypeError("the control was removed");
    return state;
  };
  // Forgets a control here: its listeners first, while the host still
  // knows its handle, so that the host is told each is gone.
  const forget = (control) => {
    const state = controlStates.get(control);
    if (!state || state.removed) return false;
    const byType = listenersOf.get(control);
    if (byType) for (const [type, list] of Array.from(byType)) for (const record of list.slice()) removeRecord(control, type, record);
    state.removed = true;
    things.delete(state.handle);
    handleOf.delete(control);
    parentOf.delete(control);
    return true;
  };
  class Control extends EventTarget {
    get row() { return stateOf(this).row; }
    get column() { return stateOf(this).column; }
    get columns() { return stateOf(this).columns; }
    get rows() { return stateOf(this).rows; }
    get detectable() { return true; }
    get label() { return stateOf(this).label; }
    set label(text) {
      const state = liveOf(this);
      if (typeof text !== "string") throw new TypeError("a label is a string");
      host(OP.TT_LABEL, state.handle, text);
      state.label = text;
    }
    get look() { return LOOKS[stateOf(this).look]; }
    set look(look) {
      const state = liveOf(this);
      const number = LOOKS.indexOf(look);
      if (number < 0) throw new TypeError("look is \"hover\", \"pressed\" or null");
      host(OP.TT_ANIMATE, state.handle, TT.LOOK, number, 0, 0, 0);
      state.look = number;
    }
    remove() {
      const state = stateOf(this);
      if (state.removed) return;
      const handle = state.handle;
      forget(this);
      host(OP.TT_REMOVE, handle);
    }
    // In cells (section 3.9).
    bounds() {
      const state = stateOf(this);
      return state.removed ? null : { x: state.column, y: state.row, width: state.columns, height: state.rows };
    }
    overlaps(other) {
      const a = this.bounds();
      const b = other && typeof other.bounds === "function" ? other.bounds() : null;
      return !!a && !!b && a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;
    }
  }
  Object.freeze(Control.prototype);
  const control = (row, column, columns, options) => {
    const o = optionsOf(options);
    if (o.joined !== undefined && typeof o.joined !== "boolean") throw new TypeError("joined is true or false");
    if (o.label !== undefined && typeof o.label !== "string") throw new TypeError("a label is a string");
    const handle = host(OP.TT_CONTROL, row, column, columns, o.joined ? 1 : 0);
    // A joined run is one more row of the control above, whose handle the
    // host gives again.
    let thing = things.get(handle);
    if (thing) {
      stateOf(thing).rows += 1;
    } else {
      thing = new Control();
      controlStates.set(thing, { handle, row, column, columns, rows: 1, look: 0, label: "", removed: false });
      things.set(handle, thing);
      handleOf.set(thing, handle);
      parentOf.set(thing, nt);
      const made = thing;
      core.scopeEnds(() => { forget(made); });
    }
    if (o.label !== undefined) thing.label = o.label;
    return thing;
  };

  teletextHelpers = Object.freeze({ optionsOf, entryOf, textOf, languageOf });
  const api = {
    page, enhancement, colourMap, control, limits,
    // Local Objects (section 5.4; clause 13.1).
    defineObject(id, definition) { return host(OP.TT_OBJECT_DEFINE, JSON.stringify({ id, definition })); },
    removeObject(id) {
      if (typeof id !== "string") throw new TypeError("an id is a string");
      host(OP.TT_OBJECT_REMOVE, id);
    },
    block(columns, rows) { return teletextSprites.block(columns, rows); },
    sprite(options) { return teletextSprites.sprite(options); },
    bitmap: teletextBitmap,
    get level() { return LEVELS[host(OP.TT_LEVEL)]; },
    measure(text, options) { return host(OP.TT_MEASURE, languageOf(optionsOf(options).language), textOf(text)); },
    languages() { return languageTags().map((language) => ({ tag: language.tag, name: language.name, direction: language.direction })); },
  };
  // A page context has the API of its own page's renderer and no other;
  // a channel context has it for the teletext pages it is shown, where
  // the host lets it ask the level, the languages and a text's measure
  // (section 3.1: renderer state belongs to the page).
  if (!isPage || host(OP.INFO, INFO.PAGE_RENDERER) === "teletext") teletextApi = Object.freeze(api);
}
