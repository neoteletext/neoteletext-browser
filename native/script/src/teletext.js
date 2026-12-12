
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

  // A whole number an Int32Array carries exactly: the host refuses what
  // is out of its bounds, but cannot see a value the array would have
  // truncated or wrapped, so that is refused here.
  const int32 = (value, name) => {
    const number = whole(value, undefined, name);
    if (number === undefined || number < -0x80000000 || number > 0x7fffffff) throw new TypeError(name + " is a whole number of 32 bits");
    return number;
  };
  const booleanOf = (value, name) => {
    if (value === undefined) return 0;
    if (typeof value !== "boolean") throw new TypeError(name + " is true or false");
    return value ? 1 : 0;
  };
  // Bytes as section 10.2's programs carry them: their length, then four
  // to a word, least significant first.
  const pushBytes = (words, bytes) => {
    words.push(bytes.length);
    for (let at = 0; at < bytes.length; at += 4) {
      words.push((bytes[at] | ((bytes[at + 1] || 0) << 8) | ((bytes[at + 2] || 0) << 16) | ((bytes[at + 3] || 0) << 24)) | 0);
    }
  };
  // A string as programs carry it: its length in code points, then each.
  const pushString = (words, text) => {
    const points = Array.from(text, (character) => character.codePointAt(0));
    words.push(points.length);
    for (const point of points) words.push(point);
  };
  // A program's words, held to MAX_PROGRAM_WORDS and MAX_PROGRAM_OPERATIONS
  // as they are added, so a script hears of a bound at the call that
  // passes it; the host checks both again (sections 5.9 and 5.10).
  class ProgramWords {
    constructor(what) { this.what = what; this.words = []; this.operations = 0; }
    add(words) {
      if (this.operations >= TT.MAX_PROGRAM_OPERATIONS) throw new RangeError("MAX_PROGRAM_OPERATIONS: " + this.what + " is at most " + TT.MAX_PROGRAM_OPERATIONS + " sub-operations");
      if (this.words.length + words.length > TT.MAX_PROGRAM_WORDS) throw new RangeError("MAX_PROGRAM_WORDS: " + this.what + " is at most " + TT.MAX_PROGRAM_WORDS + " words");
      for (const word of words) this.words.push(word);
      this.operations += 1;
    }
    take() {
      const words = new Int32Array(this.words);
      this.words = [];
      this.operations = 0;
      return words;
    }
    get empty() { return this.operations === 0; }
  }

  // A cell program (section 5.9; operation 120): each call adds one
  // sub-operation; commit sends them as one Int32Array.
  class TeletextCellProgram {
    #words = new ProgramWords("a cell program");
    #sent = false;
    #add(words) {
      if (this.#sent) throw new TypeError("the cell program was committed; start another with page.program()");
      this.#words.add(words);
      return this;
    }
    fill(row, column, rows, columns, code) {
      return this.#add([TT.PROGRAM_FILL, int32(row, "row"), int32(column, "column"), int32(rows, "rows"), int32(columns, "columns"), int32(code, "code")]);
    }
    copy(row, column, rows, columns, toRow, toColumn) {
      return this.#add([TT.PROGRAM_COPY, int32(row, "row"), int32(column, "column"), int32(rows, "rows"), int32(columns, "columns"), int32(toRow, "toRow"), int32(toColumn, "toColumn")]);
    }
    codes(row, column, rows, columns, codes) {
      const words = [TT.PROGRAM_CODES, int32(row, "row"), int32(column, "column"), int32(rows, "rows"), int32(columns, "columns")];
      pushBytes(words, codesOf(codes));
      return this.#add(words);
    }
    runs(row, runs) {
      if (!Array.isArray(runs)) throw new TypeError("runs is an array of { column, text, style? }");
      const words = [TT.PROGRAM_RUNS, int32(row, "row"), runs.length];
      for (const run of runs) {
        if (run === null || typeof run !== "object") throw new TypeError("a run is { column, text, style? }");
        closed(run, ["column", "text", "style"], "a run");
        const o = optionsOf(run.style);
        closed(o, ["foreground", "background", "size", "flash", "conceal", "box", "mosaic", "holdMosaics", "language"], "a spacing style");
        const flags = onOff(o.flash, TT.FLASH_SHIFT, "flash") | onOff(o.conceal, TT.CONCEAL_SHIFT, "conceal") | onOff(o.box, TT.BOX_SHIFT, "box")
          | onOff(o.holdMosaics, TT.HOLD_SHIFT, "holdMosaics") | mosaicOf(o.mosaic);
        words.push(int32(run.column, "column"), colour8(o.foreground, "foreground"), colour8(o.background, "background"), sizeOf(o.size), flags, languageOf(o.language));
        pushString(words, textOf(run.text));
      }
      return this.#add(words);
    }
    box(row, column, rows, columns, foreground, separated) {
      return this.#add([TT.PROGRAM_BOX, int32(row, "row"), int32(column, "column"), int32(rows, "rows"), int32(columns, "columns"), colour8(foreground, "foreground"), booleanOf(separated, "separated")]);
    }
    commit() {
      if (this.#sent) throw new TypeError("the cell program was committed");
      this.#sent = true;
      return host(OP.TT_PROGRAM, this.#words.take());
    }
  }

  // A mosaic surface (section 5.10; operations 140 to 143). Drawing calls
  // are gathered into one surface program, checked here against the
  // surface's size so that a coordinate outside it is refused at the call
  // that gives it, and sent before present, before the program would pass
  // its bounds, and never after remove; the host checks everything again.
  class TeletextMosaicSurface {
    #handle;
    #width;
    #height;
    #words = new ProgramWords("a surface's drawing");
    #removed = false;
    constructor(handle, width, height) { this.#handle = handle; this.#width = width; this.#height = height; }
    #inside(value, extent, name) {
      const number = int32(value, name);
      if (number < 0 || number >= extent) throw new RangeError("MOSAIC_SURFACE: " + name + " is 0 to " + (extent - 1) + " on this surface, not " + number + "; nothing is clipped");
      return number;
    }
    #span(value, start, extent, name) {
      const number = int32(value, name);
      if (number < 1 || number > extent - start) throw new RangeError("MOSAIC_SURFACE: " + name + " is 1 to " + (extent - start) + " from there on this surface, not " + number + "; nothing is clipped");
      return number;
    }
    #add(words) {
      if (this.#removed) throw new TypeError("the mosaic surface was removed");
      // A full program is sent first, so that the call that would pass the
      // bounds starts the next one.
      if (this.#words.operations >= TT.MAX_PROGRAM_OPERATIONS || this.#words.words.length + words.length > TT.MAX_PROGRAM_WORDS) this.#flush();
      this.#words.add(words);
    }
    #flush() {
      if (!this.#words.empty) host(OP.TT_SURFACE_DRAW, this.#handle, this.#words.take());
    }
    clear() { this.#add([TT.SURFACE_CLEAR]); }
    set(x, y, on) {
      if (typeof on !== "boolean") throw new TypeError("on is true or false");
      this.#add([TT.SURFACE_SET, this.#inside(x, this.#width, "x"), this.#inside(y, this.#height, "y"), on ? 1 : 0]);
    }
    line(x0, y0, x1, y1) {
      this.#add([TT.SURFACE_LINE, this.#inside(x0, this.#width, "x0"), this.#inside(y0, this.#height, "y0"), this.#inside(x1, this.#width, "x1"), this.#inside(y1, this.#height, "y1")]);
    }
    rect(x, y, width, height, options) {
      const o = optionsOf(options);
      closed(o, ["fill"], "rect's options");
      const left = this.#inside(x, this.#width, "x");
      const top = this.#inside(y, this.#height, "y");
      this.#add([TT.SURFACE_RECT, left, top, this.#span(width, left, this.#width, "width"), this.#span(height, top, this.#height, "height"), booleanOf(o.fill, "fill")]);
    }
    bits(x, y, width, height, data) {
      const left = this.#inside(x, this.#width, "x");
      const top = this.#inside(y, this.#height, "y");
      const across = this.#span(width, left, this.#width, "width");
      const down = this.#span(height, top, this.#height, "height");
      const words = [TT.SURFACE_BITS, left, top, across, down];
      pushBytes(words, codesOf(data));
      this.#add(words);
    }
    present() {
      if (this.#removed) throw new TypeError("the mosaic surface was removed");
      this.#flush();
      return host(OP.TT_SURFACE_PRESENT, this.#handle);
    }
    remove() {
      if (this.#removed) return;
      this.#removed = true;
      this.#words.take();
      host(OP.TT_SURFACE_REMOVE, this.#handle);
    }
  }
  const mosaic = (row, column, rows, columns, style) => {
    const o = optionsOf(style);
    closed(o, ["foreground", "background", "separated"], "a mosaic surface's style");
    if (o.foreground === undefined) throw new TypeError("a mosaic surface's style has a foreground, its Mosaic colour");
    const handle = host(OP.TT_SURFACE, int32(row, "row"), int32(column, "column"), int32(rows, "rows"), int32(columns, "columns"),
      colour8(o.foreground, "foreground"), colour8(o.background, "background"), booleanOf(o.separated, "separated"));
    return Object.freeze(new TeletextMosaicSurface(handle, columns * TT.SIXELS_ACROSS, rows * TT.SIXELS_DOWN));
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
    // A cell program (section 5.9).
    program() { return new TeletextCellProgram(); },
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

  teletextHelpers = Object.freeze({ optionsOf, entryOf, textOf, languageOf });
  const api = {
    page, enhancement, colourMap, limits,
    // Local Objects (section 5.4; clause 13.1).
    defineObject(id, definition) { return host(OP.TT_OBJECT_DEFINE, JSON.stringify({ id, definition })); },
    removeObject(id) {
      if (typeof id !== "string") throw new TypeError("an id is a string");
      host(OP.TT_OBJECT_REMOVE, id);
    },
    block(columns, rows) { return teletextSprites.block(columns, rows); },
    // Sprites and controls by id (section 5.7).
    sprite(id, sprite) { teletextSprites.sprite(id, sprite); },
    set(target, changes) { return teletextSprites.set(target, changes); },
    remove(target) { return teletextSprites.remove(target); },
    get animation() { return teletextSprites.animation; },
    animate(id, keyframes, timing) { return teletextSprites.animate(id, keyframes, timing); },
    control(id, row, column, columns, options) { teletextSprites.control(id, row, column, columns, options); },
    on(type, target, handler) { return teletextSprites.on(type, target, handler); },
    bounds(id) { return teletextSprites.bounds(id); },
    overlaps(a, b) { return teletextSprites.overlaps(a, b); },
    hits(id, target) { return teletextSprites.hits(id, target); },
    // A mosaic surface (section 5.10; operation 140).
    mosaic,
    bitmap: teletextBitmap,
    get level() { return LEVELS[host(OP.TT_LEVEL)]; },
    measure(text, options) { return host(OP.TT_MEASURE, languageOf(optionsOf(options).language), textOf(text)); },
    languages() { return languageTags().map((language) => ({ tag: language.tag, name: language.name, direction: language.direction })); },
  };
  // Which contexts see it is decided when it is asked for (teletextNow):
  // a channel context has it for the teletext pages it is shown, where
  // the host lets it ask the level, the languages and a text's measure.
  teletextApi = Object.freeze(api);
}
