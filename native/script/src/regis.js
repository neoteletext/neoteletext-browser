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
    // A location a host-run animation is changing is what it last sent
    // (section 6.3); otherwise what the script set, kept here.
    get(location) {
      const at = whole(location, undefined, "location");
      if (at < 0 || at >= RG_LIMITS.outputMapLocations) throw new RangeError("REGIS_COLOURS: an output-map location is 0 to 15 (VT 2.4, table 2-3)");
      const animated = JSON.parse(host(OP.RG_OUTPUT_MAP_GET, at));
      if (animated !== null) return animated;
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

  // ---------------------------------------------------------------- events (section 6.11)

  // The drawings by id: each an event target the host knows by its
  // drawing number, which the script never sees (section 3.9). What is
  // kept here routes events and makes section 4.3's TypeError; the host
  // checks every listener again (LISTEN).
  const byId = new Map(); // id -> { target, number, className, detectable, parent }
  const idOf = new WeakMap(); // target -> id
  class RegisThing extends EventTarget {}
  Object.freeze(RegisThing.prototype);
  // A pointer event bubbles from the drawing hit up its parent chain,
  // then to nt (section 6.11; section 4.4's propagation row). The host
  // has already refused a parent that is not one of this context's
  // drawings, so the parent named is held here.
  function parentIdOf(attributes) {
    return typeof attributes.parent === "string" ? attributes.parent : null;
  }
  function link(held) {
    const parent = held.parent === null ? undefined : byId.get(held.parent);
    core.parentOf.set(held.target, parent === undefined ? core.nt : parent.target);
  }
  function remember(id, number, drawing) {
    const target = new RegisThing();
    core.handleOf.set(target, number);
    core.things.set(number, target);
    idOf.set(target, id);
    const held = {
      target, number, className: drawing ? drawing.class : undefined, detectable: !!(drawing && drawing.detectable === true),
      parent: drawing ? parentIdOf(drawing) : null,
    };
    byId.set(id, held);
    link(held);
  }
  function matches(target, id, held) {
    return target.startsWith(".") ? target.length > 1 && typeof held.className === "string" && held.className.split(" ").includes(target.slice(1)) : id === target;
  }
  function matching(target) {
    if (typeof target !== "string") throw new TypeError("a target is an id, or a full stop and a class (section 4.1)");
    // An id names one drawing: found by the map's own lookup, not by
    // looking through every drawing, which made a set by id cost as much
    // as the page has drawings (TODO-7734).
    if (!target.startsWith(".")) {
      const held = byId.get(target);
      return held === undefined ? [] : [[target, held]];
    }
    const found = [];
    for (const [id, held] of byId) if (matches(target, id, held)) found.push([id, held]);
    return found;
  }
  // The host removes the drawings and their current children (section
  // 6.4, `remove`), so their children are forgotten with them: a child
  // kept here would hold a number the host may give to a new drawing.
  function forget(target) {
    const gone = new Set(matching(target).map(([id]) => id));
    if (gone.size === 0) return;
    for (let before = 0; before !== gone.size;) {
      before = gone.size;
      for (const [id, held] of byId) if (held.parent !== null && gone.has(held.parent)) gone.add(id);
    }
    for (const id of gone) {
      core.things.delete(byId.get(id).number);
      byId.delete(id);
    }
  }
  function forgetAll() {
    for (const held of byId.values()) core.things.delete(held.number);
    byId.clear();
  }

  // ---------------------------------------------------------------- removing (section 6.4, `remove`; section 3.3)

  // The host removes a drawing with its current children (section 6.4,
  // `remove`), so the prelude keeps the parent each drawing names, by id,
  // as the host took it.
  function parentNamed(held, attributes) {
    if (held !== undefined && attributes !== null && typeof attributes === "object" && Object.prototype.hasOwnProperty.call(attributes, "parent")) {
      held.parent = typeof attributes.parent === "string" ? attributes.parent : null;
    }
  }
  // The ids of the drawings `target` names and of every drawing below
  // them.
  function withChildren(target) {
    const gone = new Set(matching(target).map(([id]) => id));
    for (let before = 0; gone.size > 0 && before !== gone.size;) {
      before = gone.size;
      for (const [id, held] of byId) if (typeof held.parent === "string" && gone.has(held.parent)) gone.add(id);
    }
    return gone;
  }
  // Lets go of the drawings `target` names and their children: their
  // listeners first, while the host still knows them (TODO-7955), then,
  // once `removeOnHost` has removed them, the prelude's record of them.
  function letGo(target, removeOnHost) {
    const gone = withChildren(target);
    for (const id of gone) removeListeners(byId.get(id).target);
    const count = removeOnHost();
    forget(target);
    for (const id of gone) if (byId.has(id)) forget(id);
    return count;
  }
  // What the channel context drew goes with the page (section 3.1): the
  // host has dropped those drawings already, listeners and all, so they
  // are only forgotten here.
  core.pageHides.push(() => {
    if (isPage()) return;
    for (const held of byId.values()) forgetListeners(held.target);
    forgetAll();
  });
  function changed(target, attributes) {
    if (attributes === null || typeof attributes !== "object") return;
    for (const [, held] of matching(target)) {
      if (typeof attributes.class === "string") held.className = attributes.class;
      if (typeof attributes.detectable === "boolean") held.detectable = attributes.detectable;
      if (Object.prototype.hasOwnProperty.call(attributes, "parent")) {
        held.parent = parentIdOf(attributes);
        link(held);
      }
    }
  }
  // The pointer types a drawing is listened to for; `click` is heard as
  // the release over the drawing that was pressed, which is the press's
  // own target (section 4.2).
  const POINTER_TYPES = ["click", "pointerdown", "pointerup", "pointerenter", "pointerleave", "pointermove"];
  // The event names the drawing hit, which is the listener's own drawing
  // or one below it, and its path: it, then its ancestors (section 4.4).
  function regisEvent(type, id, event) {
    const hit = idOf.has(event.target) ? idOf.get(event.target) : id;
    const path = [];
    for (let at = event.target; idOf.has(at); at = core.parentOf.get(at)) path.push(idOf.get(at));
    if (path.length === 0) path.push(hit);
    return Object.freeze({
      type, id: hit, path: Object.freeze(path), x: event.x, y: event.y, localX: event.localX, localY: event.localY,
      button: event.button, buttons: event.buttons, pointerId: event.pointerId, pointerType: event.pointerType, isPrimary: event.isPrimary,
      deltaX: event.deltaX, deltaY: event.deltaY,
      preventDefault() { event.preventDefault(); },
      stopPropagation() { event.stopPropagation(); },
    });
  }
  function on(type, target, handler) {
    if (typeof handler !== "function") throw new TypeError("a handler is a function");
    const pointer = POINTER_TYPES.includes(type);
    if (!pointer && type !== "wheel" && type !== "painted") {
      throw new TypeError("nt.regis.on: " + JSON.stringify(type) + " is not an event of a drawing (section 6.11)");
    }
    const found = matching(target);
    if (found.length === 0) throw new TypeError("nt.regis.on: no drawing matches " + JSON.stringify(target));
    // Section 4.3: picking never reports a drawing that is not detectable.
    if (pointer && found.some(([, held]) => !held.detectable)) {
      throw new TypeError("nt.regis.on: a pointer listener is on a detectable drawing only: " + JSON.stringify(target) + " (section 4.3)");
    }
    const heard = type === "click" ? "pointerup" : type;
    const added = [];
    for (const [id, held] of found) {
      const listener = type === "painted" ? () => handler(Object.freeze({ type, id })) : (event) => handler(regisEvent(type, id, event));
      held.target.addEventListener(heard, listener);
      added.push([held.target, listener]);
    }
    return Object.freeze({ remove() { for (const [thing, listener] of added) thing.removeEventListener(heard, listener); } });
  }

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
    drawing(id, drawing) {
      remember(id, host(OP.RG_DRAWING, json(drawing === undefined ? { id } : { id, drawing })), drawing);
      const held = byId.get(id);
      parentNamed(held, drawing);
      // A scope's end removes what was made in it (section 3.3), before
      // the host's own end of it removes them there.
      core.scopeEnds(() => { if (byId.get(id) === held) letGo(id, () => 0); });
    },
    define(id, contents) { host(OP.RG_DEFINE, json({ id, contents })); },
    set(target, attributes) {
      const count = host(OP.RG_SET, json({ target, attributes }));
      changed(target, attributes);
      for (const [, held] of matching(target)) parentNamed(held, attributes);
      return count;
    },
    remove(target) {
      return letGo(target, () => host(OP.RG_REMOVE, json(target)));
    },
    removeAll() {
      for (const held of byId.values()) removeListeners(held.target);
      host(OP.RG_REMOVE_ALL);
      forgetAll();
    },
    on,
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
    // Host-run animation (sections 3.9 and 6.10): the host sends each
    // tick's operations with no script running.
    animate(id, keyframes, timing) { return core.animation(host(OP.RG_ANIMATION_START, json({ id, keyframes, timing }))); },
    animateColor(location, keyframes, timing) {
      const at = whole(location, undefined, "location");
      return core.animation(host(OP.RG_ANIMATE_COLOR, at, json({ keyframes, timing })));
    },
    // Section 6.13: the turned commands, read from the host's JSON.
    rotated(contents, degrees, pivot) {
      return JSON.parse(host(OP.RG_ROTATED, json(pivot === undefined ? { contents, degrees } : { contents, degrees, pivot })));
    },
  });
  // Which contexts see it is decided when it is asked for (regisNow).
  core.regis = api;
  // The host tells a refused commit only to a context that listens. A
  // context listens from when it is first given the ReGIS API or the
  // components of a ReGIS page, before which it has staged nothing;
  // never at the prelude's top level, which reads nothing of the page
  // (TODO-7704 step 3).
  core.regisListen = once(() => host(OP.LISTEN, HANDLE.NT, EV.RG_COMMIT_FAILED, 1));
  Object.defineProperty(globalThis, "regis", { value: regis, writable: true, configurable: true, enumerable: false });
})();
