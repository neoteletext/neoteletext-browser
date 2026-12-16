// nt.naplps, version 3 (script-api.md section 7) ------------------------------------
//
// The script-side half of the NAPLPS API. Like the rest of the prelude it
// is not trusted: every call sends its document to the host as strict
// JSON (JSON.stringify), and the host checks every member and writes
// every byte of NAPLPS itself (section 10.2). Raw bytes travel as arrays
// of integers (DEC-7834 item 47). The table NP_BOUND is written in front
// of the prelude by the host.

// Both shares are made in every context, before the context knows its
// level or its page (TODO-7704 step 3); naplpsNow, below, gives each
// context its own. The page context of a NAPLPS page has all of it. The
// channel context has its share while the page shown is a NAPLPS page:
// the objects record, the macros its objects use and host-run animation
// of them (section 3.1). A page of another renderer has none of it.
const [naplpsApi, naplpsChannelShare, naplpsUnitPlace] = (function () {

  // Raw bytes: a Uint8Array or an array of integers, sent as an array.
  function plain(value) {
    if (value instanceof Uint8Array) return Array.from(value);
    return value;
  }
  // A document as strict JSON: typed arrays inside become arrays.
  function json(value) {
    return JSON.stringify(value, (key, inner) => (inner instanceof Uint8Array ? plain(inner) : inner));
  }

  // The things the objects record holds, by id: each an event target the
  // host knows by a handle, which the script never sees (section 3.9).
  const byId = new Map(); // id -> { target, handle, className, detectable }
  class NaplpsThing extends EventTarget {}
  Object.freeze(NaplpsThing.prototype);

  // What the host took: its class and whether picking reports it (the
  // host's default is not detectable).
  function remember(id, handle, options) {
    const className = options ? options.class : undefined;
    const detectable = !!(options && options.detectable === true);
    const held = byId.get(id);
    if (held && held.handle === handle) {
      held.className = className;
      held.detectable = detectable;
      return;
    }
    // Made again under a new handle: the host let the old one go, with
    // what it held of its listeners.
    if (held) {
      forgetListeners(held.target);
      things.delete(held.handle);
    }
    const target = new NaplpsThing();
    handleOf.set(target, handle);
    things.set(handle, target);
    // Its pointer events go on to nt (script-api.md section 4.4's
    // propagation row: the object or region, then nt).
    parentOf.set(target, nt);
    byId.set(id, { target, handle, className, detectable });

    // A scope's end removes what was made in it (section 3.3), before
    // the host's, which still holds it.
    core.scopeEnds(() => {
      const now = byId.get(id);
      if (!now || now.target !== target) return;
      removeListeners(target);
      things.delete(handle);
      byId.delete(id);
    });
  }
  function forget(target) {
    for (const [id, held] of byId) {
      if (isTarget(target, id, held)) {
        forgetListeners(held.target);
        things.delete(held.handle);
        byId.delete(id);
      }
    }
  }
  // An id, or a class among the space-separated names of `class`
  // (section 3.9), as the host matches it.
  function isTarget(target, id, held) {
    if (!target.startsWith(".")) return id === target;
    const name = target.slice(1);
    return name !== "" && typeof held.className === "string" && held.className.split(" ").includes(name);
  }
  function matching(target) {
    if (typeof target !== "string") throw new TypeError("a target is an id, or a full stop and a class");
    const found = [];
    for (const [id, held] of byId) {
      if (isTarget(target, id, held)) found.push(held);
    }
    return found;
  }

  function object(id, options) {
    const handle = host(OP.NP_OBJECT, NP_BOUND.KIND_MACRO_OBJECT, json({ id, object: options }));
    remember(id, handle, options);
  }
  function region(id, options) {
    const handle = host(OP.NP_OBJECT, NP_BOUND.KIND_REGION, json({ id, region: options }));
    remember(id, handle, options);
  }
  function set(target, changes) {
    const count = host(OP.NP_SET, json({ target, changes }));
    for (const held of matching(target)) {
      if (changes && typeof changes.class === "string") held.className = changes.class;
      if (changes && typeof changes.detectable === "boolean") held.detectable = changes.detectable;
    }
    return count;
  }
  function remove(target) {
    if (typeof target !== "string") throw new TypeError("a target is an id, or a full stop and a class");
    // Their listeners go first, while the host still knows them
    // (TODO-7955).
    for (const held of matching(target)) removeListeners(held.target);
    const count = host(OP.NP_REMOVE, target);
    forget(target);
    return count;
  }

  // Pointer events (sections 4.4 and 7.10): x and y are the unit screen's
  // point of the dot (X, Y) under the pointer, (X / 960, (539 - Y) / 960),
  // the dot's lower-left corner; localX and localY are from the lower-left
  // corner of `thing`, the object or region of this context hit, or from
  // the unit screen's origin when none was. The dispatch gives every
  // pointer event on a NAPLPS page this place, so the same event has the
  // same point at every target on its path, nt included (TODO-7969).
  function unitPlace(dotX, dotY, thing) {
    const x = dotX / NP_BOUND.DOTS_ACROSS;
    const y = (NP_BOUND.DOTS_DOWN - 1 - dotY) / NP_BOUND.DOTS_ACROSS;
    if (thing) {
      for (const [id, held] of byId) {
        if (held.target !== thing) continue;
        const at = bounds(id);
        return at ? { x, y, localX: x - at.x, localY: y - at.y } : { x, y, localX: 0, localY: 0 };
      }
    }
    return { x, y, localX: x, localY: y };
  }
  // The event as nt.naplps.on gives it, by the object's id and as the
  // type it was listened for: its point is the unit screen's already
  // (unitPlace).
  function unitEvent(type, event, id) {
    const x = event.x;
    const y = event.y;
    const at = bounds(id);
    return Object.freeze({
      type, id, path: Object.freeze([id]), x, y, localX: at ? x - at.x : 0, localY: at ? y - at.y : 0,
      button: event.button, buttons: event.buttons, pointerId: event.pointerId, pointerType: event.pointerType, isPrimary: event.isPrimary,
      deltaX: event.deltaX, deltaY: event.deltaY,
      preventDefault() { event.preventDefault(); },
      stopPropagation() { event.stopPropagation(); },
    });
  }
  // The pointer types an object or region is listened to for (sections
  // 4.2 and 7.10); `click` is heard as the release over the thing that was
  // pressed, which is the press's own target, as on ReGIS and teletext
  // (TODO-7978 item 3: it was registered as a type nothing raises).
  const POINTER_TYPES = ["click", "pointerdown", "pointerup", "pointerenter", "pointerleave", "pointermove"];
  function on(type, target, handler) {
    if (typeof handler !== "function") throw new TypeError("a handler is a function");
    const pointer = POINTER_TYPES.includes(type);
    if (!pointer && type !== "wheel" && type !== "cycleend") {
      throw new TypeError("nt.naplps.on: " + JSON.stringify(type) + " is not an event of an object or region; they are " + POINTER_TYPES.join(", ") + ", wheel and cycleend (sections 4.2 and 7.10)");
    }
    const found = matching(target);
    if (found.length === 0) throw new TypeError("no object or region matches " + target);
    // Section 4.3: picking never reports what is not detectable.
    if (pointer && found.some((held) => !held.detectable)) throw new TypeError("a pointer listener is on a detectable object or region only: " + target);
    const heard = type === "click" ? "pointerup" : type;
    const added = [];
    for (const [id, held] of byId) {
      if (!found.includes(held)) continue;
      // A once cycle's end carries the thing's id alone (section 4.2).
      const listener = type === "cycleend" ? () => handler(Object.freeze({ type, id })) : (event) => handler(unitEvent(type, event, id));
      held.target.addEventListener(heard, listener);
      added.push([held.target, listener]);
    }
    return Object.freeze({ remove() { for (const [thing, listener] of added) thing.removeEventListener(heard, listener); } });
  }

  const animation = Object.freeze({
    show(id) { host(OP.NP_ANIMATE, json({ operation: "show", id })); },
    hide(id) { host(OP.NP_ANIMATE, json({ operation: "hide", id })); },
    order(id, layer, order) { host(OP.NP_ANIMATE, json({ operation: "order", id, layer, order })); },
    frame(id, frame) { host(OP.NP_ANIMATE, json({ operation: "frame", id, frame })); },
    cycle(id, first, last, periodTicks, options) {
      const once = options && options.once !== undefined ? { once: options.once } : {};
      host(OP.NP_ANIMATE, json({ operation: "cycle", id, first, last, periodTicks, ...once }));
    },
    stopCycle(id) { host(OP.NP_ANIMATE, json({ operation: "stopCycle", id })); },
    look(id, look) { host(OP.NP_ANIMATE, json({ operation: "look", id, look })); },
    reset(id) { host(OP.NP_ANIMATE, json({ operation: "reset", id })); },
    move(id, x, y) { host(OP.NP_ANIMATE, json({ operation: "move", id, x, y })); },
  });

  function bounds(id) { return JSON.parse(host(OP.NP_BOUNDS, String(id))); }
  function overlaps(a, b) { return host(OP.NP_OVERLAPS, json({ a, b })) === 1; }
  function hits(id, target) { return JSON.parse(host(OP.NP_HITS, json({ id, target }))); }
  function measure(text, attributes) {
    const document = attributes === undefined ? { text } : { text, attributes };
    return Object.freeze(JSON.parse(host(OP.NP_MEASURE, json(document))));
  }
  // A cell of the 80 by 27 grid, row 0 at the top (DEC-7716 item 4).
  function cell(row, column) {
    if (!Number.isInteger(row) || row < 0 || row >= NP_BOUND.GRID_ROWS) throw new RangeError("GRID_ROWS: a row is 0 to " + (NP_BOUND.GRID_ROWS - 1));
    if (!Number.isInteger(column) || column < 0 || column >= NP_BOUND.GRID_COLUMNS) {
      throw new RangeError("GRID_COLUMNS: a column is 0 to " + (NP_BOUND.GRID_COLUMNS - 1));
    }
    const across = NP_BOUND.DOTS_ACROSS;
    return Object.freeze({
      x: (column * NP_BOUND.GRID_CELL_DOTS) / across,
      y: (NP_BOUND.DOTS_DOWN - (row + 1) * NP_BOUND.GRID_CELL_LINES) / across,
      width: NP_BOUND.GRID_CELL_DOTS / across,
      height: NP_BOUND.GRID_CELL_LINES / across,
    });
  }

  const displayArea = Object.freeze({ width: 1, height: NP_BOUND.DOTS_DOWN / NP_BOUND.DOTS_ACROSS });
  // The limits card NaplpsLimits (neoteletext-common api/limits/nt-naplps.limits.json;
  // script-api.md sections 7 and 10.6), by its names and in its order (TODO-8070).
  const limits = Object.freeze({
    rasterWidth: NP_BOUND.RASTER_WIDTH, rasterHeight: NP_BOUND.RASTER_HEIGHT, textColumns: NP_BOUND.TEXT_COLUMNS, textRows: NP_BOUND.TEXT_ROWS,
    colorMapEntries: NP_BOUND.COLOR_MAP_ENTRIES, maxMultiValueBytes: NP_BOUND.MAX_MULTI_BYTES, maxSingleValueBytes: NP_BOUND.MAX_SINGLE_BYTES,
    macroCodes: NP_BOUND.DEFINABLE_CODES, drcsCodes: NP_BOUND.DEFINABLE_CODES, textures: NP_BOUND.TEXTURE_MASKS,
    maxAllMacroBytes: NP_BOUND.MAX_ALL_MACRO_BYTES, maxRepaintDefinitionBytes: NP_BOUND.MAX_REPAINT_DEFINITION_BYTES,
    maxMacroDepth: NP_BOUND.MAX_MACRO_DEPTH, maxPdiBytes: NP_BOUND.MAX_PDI_BYTES,
    maxVertices: NP_BOUND.MAX_VERTICES, maskSide: NP_BOUND.MASK_SIDE, maxFrames: NP_BOUND.MAX_OBJECT_FRAMES,
    maxObjectStateBytes: NP_BOUND.MAX_OBJECT_STATE_BYTES, maxLabelBytes: NP_BOUND.MAX_LABEL_BYTES, maxBlinkTenths: NP_BOUND.MAX_TENTHS_A_BYTE,
    maxPackingCounter: NP_BOUND.MAX_PACKING_COUNTER, maxColorNameBytes: NP_BOUND.MAX_COLOUR_NAME_BYTES,
  });
  function defineMacro(id, instructions, options) {
    host(OP.NP_DEFINE_MACRO, json(options === undefined ? { id, instructions } : { id, instructions, options }));
  }
  // Host-run animation (sections 3.9 and 7.11): the host sends each
  // tick's operations with no script running.
  function animate(id, keyframes, timing) { return core.animation(host(OP.NP_ANIMATION_START, json({ id, keyframes, timing }))); }
  const shared = { displayArea, limits, object, region, set, remove, animation, animate, defineMacro, on, bounds, overlaps, hits, measure, cell };

  // The channel context has the objects record, the macros its objects
  // use and their animation (section 3.1); the host refuses it a DEFP
  // MACRO, which draws into the picture stream.
  const channelShare = Object.freeze(shared);

  // The picture stream's own thing, which the host's painted event names.
  const stream = new NaplpsThing();
  handleOf.set(stream, NP_BOUND.BACKDROP_HANDLE);
  things.set(NP_BOUND.BACKDROP_HANDLE, stream);

  const colorMap = Object.freeze({
    define(name, color) { return host(OP.NP_COLOR_DEFINE, json({ name, color })); },
    set(entry, color) { host(OP.NP_COLOR_SET, json({ entry, color })); },
  });

  return [Object.freeze({
    ...shared,
    paint(instructions) { host(OP.NP_PAINT, json(instructions)); },
    repaint(instructions) { host(OP.NP_REPAINT, json(instructions)); },
    onPainted(handler) {
      if (typeof handler !== "function") throw new TypeError("a handler is a function");
      const listener = () => handler();
      stream.addEventListener("painted", listener);
      return Object.freeze({ remove() { stream.removeEventListener("painted", listener); } });
    },
    colorMap,
    defineCharacter(id, instructions) { host(OP.NP_DEFINE_CHARACTER, json({ id, instructions })); },
    defineTexture(pattern, mask, instructions) { host(OP.NP_DEFINE_TEXTURE, json({ pattern, mask, instructions })); },
    animateColor(entry, keyframes, timing) { return core.animation(host(OP.NP_ANIMATE_COLOR, json({ entry, keyframes, timing }))); },
  }), channelShare, unitPlace];
})();

// What `nt.naplps` is now: in the page context of a NAPLPS page, all of
// it; in the channel context its share, while the page shown is drawn in
// NAPLPS; otherwise undefined, as each renderer's API is off its own pages.
function naplpsNow() {
  if (isPage()) return ownRenderer() === "naplps" ? naplpsApi : undefined;
  const page = pageNow();
  return page && page.renderer === "naplps" ? naplpsChannelShare : undefined;
}
