// The script-side half of the ReGIS API, `nt.regis` (script-api.md
// section 6; neoteletext-common `api/signatures/nt-regis.signatures.d.ts`),
// and the global `regis` tagged template (DEC-7818). It follows prelude.js
// inside the same function, with the table RG_LIMITS written in front by
// the host (ops.rs).
//
// Nothing is drawn, encoded or checked here. Each call sends its document
// to the host as JSON (section 10.2), and the host reads it strictly
// against the schema, writes the ReGIS, reads it back with the renderer's
// own reader and answers. Like the rest of the prelude this is not
// trusted: every check that matters is the host's, in Rust. What this
// keeps is the output map as set, which `outputMap.get` answers from.

(function () {
  const { whole, report } = core;
  const host = core.host;
  const json = (value) => JSON.stringify(value);

  // ---------------------------------------------------------------- the `regis` template (section 6.5; DEC-7818)

  // Printable ASCII, 2/0 to 7/14: what ReGIS text holds (section 6.12
  // rule 2; DEC-7834 item 29).
  const PRINTABLE = /^[\x20-\x7e]*$/;
  // A relative coordinate, "+n" or "-n" (VT 4.1.2).
  const RELATIVE = /^[+-][0-9]+$/;

  function isText(value) {
    return value !== null && typeof value === "object" && !Array.isArray(value) && typeof value.regisText === "string";
  }
  function isPart(value) {
    return value === null || typeof value === "number" || (typeof value === "string" && RELATIVE.test(value));
  }
  function isExtent(value) {
    return Array.isArray(value) && value.length === 2 && isPart(value[0]) && isPart(value[1]);
  }
  // A whole number as ReGIS writes it: "The VT300 is an integer-oriented
  // device" (VT 1.3.3; DEC-7834 item 28).
  function wholeNumber(value, where) {
    if (!Number.isFinite(value) || !Number.isInteger(value)) {
      throw new RangeError("WHOLE_NUMBERS: regis: " + where + " is " + value + ", and ReGIS takes whole numbers only (VT 1.3.3; DEC-7834 item 28)");
    }
    return String(value);
  }
  // One part of an extent: an absolute coordinate is never negative (VT
  // 2.1.2), a relative one is written as given, null leaves the part out
  // (VT 4.1.3).
  function coordinate(value, where) {
    if (value === null) return "";
    if (typeof value === "string") return value;
    if (value < 0) {
      throw new RangeError("ABSOLUTE_COORDINATE: regis: " + where + " is " + value + ": \"There is no valid way to specify an absolute negative address\" (VT 2.1.2); write \"-n\" for a relative move");
    }
    return wholeNumber(value, where);
  }
  function extent(value, where) {
    const x = coordinate(value[0], where), y = coordinate(value[1], where);
    if (value[1] === null) return "[" + x + "]";
    return "[" + x + "," + y + "]";
  }
  function interpolate(value, where) {
    if (typeof value === "number") return wholeNumber(value, where);
    if (typeof value === "string") {
      if (!PRINTABLE.test(value)) {
        throw new TypeError("regis: " + where + " is not printable ASCII (section 6.12 rule 2); text in other scripts is { text, options: { language } } (section 6.7)");
      }
      // A quote inside the string is doubled, so that no value can end
      // the string it is in (VT 1.3.2.3).
      return "'" + value.replace(/'/g, "''") + "'";
    }
    if (isText(value)) return value.regisText;
    if (isExtent(value)) return extent(value, where);
    if (Array.isArray(value)) {
      return value.map((item, index) => {
        if (isText(item)) return item.regisText;
        if (isExtent(item)) return extent(item, where + "[" + index + "]");
        throw new TypeError("regis: " + where + "[" + index + "] is neither an extent nor ReGIS text");
      }).join("");
    }
    throw new TypeError("regis: " + where + " is a whole number, a string, an extent, an array of extents, or ReGIS text (section 6.5)");
  }
  function regis(strings, ...values) {
    if (!strings || !Array.isArray(strings.raw)) throw new TypeError("regis is a tagged template: regis`P[0,0]V[100,100]`");
    let text = "";
    for (let index = 0; index < strings.length; index++) {
      const part = strings[index];
      if (typeof part !== "string" || !PRINTABLE.test(part)) {
        throw new TypeError("regis: the template's text is printable ASCII (DEC-7834 item 29; section 6.12 rule 2)");
      }
      text += part;
      if (index < values.length) text += interpolate(values[index], "value " + index);
    }
    return Object.freeze({ regisText: text });
  }

  // ---------------------------------------------------------------- the output map (section 6.3)

  // The VT340's default colour map in HLS (VT table 2-3), as `get` gives
  // a location no call has set.
  const DEFAULT_MAP = [
    [0, 0, 0], [0, 50, 60], [120, 46, 72], [240, 50, 60], [60, 50, 60], [300, 50, 60], [180, 50, 60], [0, 53, 0],
    [0, 26, 0], [0, 46, 29], [120, 43, 39], [240, 46, 29], [60, 46, 29], [300, 46, 29], [180, 46, 29], [0, 80, 0],
  ];
  // The RGB system's letters as HLS (VT 2.4.4.1, with the hue circle of
  // VT 2.4.4.2: 0 blue, 120 red, 240 green), at full saturation; D dark
  // and W white have none.
  const LETTERS = {
    D: [0, 0, 0], R: [120, 50, 100], G: [240, 50, 100], B: [0, 50, 100], C: [300, 50, 100], Y: [180, 50, 100], M: [60, 50, 100], W: [0, 100, 0],
  };
  const map = DEFAULT_MAP.map((entry) => entry.slice());
  // A colour as the host took it, in HLS: lightness alone is a grey (VT
  // 2.4.3).
  function hlsOf(color) {
    if (typeof color === "string") return LETTERS[color].slice();
    if (color.h === undefined) return [0, color.l, 0];
    return [color.h, color.l, color.s];
  }
  const outputMap = Object.freeze({
    define(name, color) {
      const location = host(OP.RG_OUTPUT_MAP_DEFINE, json({ name, color }));
      map[location] = hlsOf(color);
      return location;
    },
    set(location, color) {
      const at = whole(location, undefined, "location");
      host(OP.RG_OUTPUT_MAP_SET, at, json(color));
      map[at] = hlsOf(color);
    },
    get(location) {
      const at = whole(location, undefined, "location");
      if (at < 0 || at >= RG_LIMITS.outputMapLocations) throw new RangeError("REGIS_COLOURS: an output-map location is 0 to 15 (VT 2.4, table 2-3)");
      const [h, l, s] = map[at];
      return { h, l, s };
    },
  });

  // ---------------------------------------------------------------- animation (section 6.10; AN ANIM-6)

  function operate(document) { host(OP.RG_ANIMATE, json(document)); }
  const animation = Object.freeze({
    show(id) { operate({ operation: "show", id }); },
    hide(id) { operate({ operation: "hide", id }); },
    order(id, layer, order) { operate({ operation: "order", id, layer, order }); },
    frame(id, frame) { operate({ operation: "frame", id, frame }); },
    cycle(id, first, last, periodTicks, options) {
      const document = { operation: "cycle", id, first, last, periodTicks };
      if (options !== undefined && options !== null && options.once !== undefined) document.once = options.once;
      operate(document);
    },
    stopCycle(id) { operate({ operation: "stopCycle", id }); },
    look(id, look) { operate({ operation: "look", id, look }); },
    reset(id) { operate({ operation: "reset", id }); },
    move(id, x, y) { operate({ operation: "move", id, x, y }); },
  });

  // ---------------------------------------------------------------- a refused commit (section 6.4, "Commit")

  // The host puts its tables back and tells each context that held
  // drawings: an `error` event carries a RangeError naming the commit
  // error and the drawing.
  core.dispatchMore.set(EV.RG_COMMIT_FAILED, function (a, b, c, d, message) {
    report(new RangeError(String(message)));
    return DISPATCH.HANDLED | DISPATCH.THREW;
  });

  // ---------------------------------------------------------------- nt.regis (section 6)

  // Operation RG_MEASURE gives the width plus 65,536 times the height
  // (section 10.2).
  const MEASURE_HEIGHT_UNIT = 65536;
  const limits = Object.freeze(Object.assign({}, RG_LIMITS));
  const api = Object.freeze({
    width: RG_LIMITS.width,
    height: RG_LIMITS.height,
    limits,
    outputMap,
    animation,
    screen(commands) { host(OP.RG_SCREEN, json(commands)); },
    drawing(id, drawing) { host(OP.RG_DRAWING, json(drawing === undefined ? { id } : { id, drawing })); },
    define(id, contents) { host(OP.RG_DEFINE, json({ id, contents })); },
    set(target, attributes) { return host(OP.RG_SET, json({ target, attributes })); },
    remove(target) { return host(OP.RG_REMOVE, json(target)); },
    removeAll() { host(OP.RG_REMOVE_ALL); },
    macrograph(id, contents) {
      const letter = String.fromCharCode(host(OP.RG_MACROGRAPH, json({ id, contents })));
      return Object.freeze({ regisText: "@" + letter, letter });
    },
    clearMacrograph(id) {
      if (id === undefined) host(OP.RG_CLEAR_MACROGRAPH);
      else if (typeof id !== "string") throw new TypeError("clearMacrograph takes an id, a string (section 3.9)");
      else host(OP.RG_CLEAR_MACROGRAPH, id);
    },
    bounds(id) {
      if (typeof id !== "string") throw new TypeError("bounds takes an id, a string (section 3.9)");
      return JSON.parse(host(OP.RG_BOUNDS, id));
    },
    overlaps(a, b) { return host(OP.RG_OVERLAPS, json({ a, b })) === 1; },
    hits(id, target) { return JSON.parse(host(OP.RG_HITS, json({ id, target }))); },
    measure(text, options) {
      const packed = host(OP.RG_MEASURE, json(options === undefined ? { text } : { text, options }));
      const height = Math.floor(packed / MEASURE_HEIGHT_UNIT);
      return { width: packed - height * MEASURE_HEIGHT_UNIT, height };
    },
  });
  // A page context has the API of its own page's renderer and no other;
  // the channel context has it for whatever page is shown, and the host
  // refuses its calls while that page is not a ReGIS page (section 3.1).
  if (!isPage || host(OP.INFO, INFO.PAGE_RENDERER) === "regis") {
    core.regis = api;
    // The host tells a refused commit only to a context that listens.
    host(OP.LISTEN, HANDLE.NT, EV.RG_COMMIT_FAILED, 1);
  }
  Object.defineProperty(globalThis, "regis", { value: regis, writable: true, configurable: true, enumerable: false });
})();
