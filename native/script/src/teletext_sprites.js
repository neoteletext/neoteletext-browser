
// Teletext blocks, sprites and controls, `nt.teletext.block`, `sprite`,
// `control` and the calls by id (script-api.md sections 5.4 and 5.7). It
// follows the teletext part in the same function, and gives it the calls
// its frozen API names. A block is a script's own drawing, kept here:
// `definition()` writes it as an object definition's triplets (section
// 5.4), for `defineObject`, whose Local Object a sprite's frame names. A
// sprite and a control are the host's, named by the script's id, and the
// receiver moves, shows, orders and cycles a sprite. Like the rest of the
// prelude this only turns calls into flat host calls: every check that
// matters is the host's.
{
  const { optionsOf, entryOf, textOf, languageOf } = teletextHelpers;

  // A cell's colours: Colour Map entries, or what a Passive object
  // starts with, white on black (EN 300 706 clause 13.5).
  const inkOf = (o) => { const ink = entryOf(o.foreground, "foreground"); return ink === TT.NONE ? TT.DEFAULT_INK : ink; };
  const paperOf = (o) => { const paper = entryOf(o.background, "background"); return paper === TT.NONE ? TT.DEFAULT_PAPER : paper; };
  const colourByte = (entry, name) => {
    if (entry > 255) throw new RangeError("COLOUR_MAP_ENTRIES: " + name + " is a Colour Map entry, 0 to 31, not " + entry);
    return entry;
  };
  const flagOf = (value, name, fallback) => {
    if (value === undefined) return fallback;
    if (typeof value !== "boolean") throw new TypeError(name + " is true or false");
    return value;
  };

  // Blocks: a rectangle of cells, each never set (transparent), a mosaic
  // or a character, as the six bytes operation TT_SPRITE takes.
  const blockStates = new WeakMap();
  const blockOf = (block) => {
    const state = blockStates.get(block);
    if (!state) throw new TypeError("not a block");
    return state;
  };
  const cellAt = (state, row, column) => {
    whole(row, undefined, "row");
    whole(column, undefined, "column");
    if (!(row >= 0 && row < state.rows)) throw new RangeError("TELETEXT_ROWS: a row of this block is 0 to " + (state.rows - 1) + ", not " + row);
    if (!(column >= 0 && column < state.columns)) throw new RangeError("COLUMNS: a column of this block is 0 to " + (state.columns - 1) + ", not " + column);
    return (row * state.columns + column) * TT.CELL_BYTES;
  };
  const setCell = (state, at, kind, code, ink, paper, mode, sets) => {
    state.cells[at] = kind;
    state.cells[at + 1] = code;
    state.cells[at + 2] = colourByte(ink, "ink");
    state.cells[at + 3] = colourByte(paper, "paper");
    state.cells[at + 4] = mode;
    state.cells[at + 5] = sets;
  };
  // A text as cells: the engine's encoder is asked, since a character may
  // be a letter with a mark or one of another set (section 5.6).
  const encoded = (text, language) => host(OP.TT_BLOCK_TEXT, languageOf(language), textOf(text));
  const putText = (state, row, column, bytes, ink, paper) => {
    const count = bytes.length / TT.TEXT_BYTES;
    const first = cellAt(state, row, column);
    if (column + count > state.columns) throw new RangeError("COLUMNS: the text takes " + count + " cells from column " + column + " of a block " + state.columns + " wide");
    for (let index = 0; index < count; index++) {
      const from = index * TT.TEXT_BYTES;
      setCell(state, first + index * TT.CELL_BYTES, TT.CELL_CHARACTER, bytes[from + 1], ink, paper, bytes[from], bytes[from + 2]);
    }
  };
  class Block {
    get columns() { return blockOf(this).columns; }
    get rows() { return blockOf(this).rows; }
    // One cell: a character, or a mosaic given as six bits, bit 0 the
    // top left sixel and bit 5 the bottom right; with neither, a space
    // in the cell's paper.
    cell(row, column, options) {
      const state = blockOf(this);
      const o = optionsOf(options);
      const at = cellAt(state, row, column);
      const ink = inkOf(o);
      const paper = paperOf(o);
      const separated = flagOf(o.separated, "separated", false);
      if (o.char !== undefined && o.sixels !== undefined) throw new TypeError("a cell is a character or a mosaic, not both");
      if (o.sixels !== undefined) {
        const sixels = whole(o.sixels, undefined, "sixels");
        if (!(sixels >= 0 && sixels <= TT.LAST_SIXELS)) throw new RangeError("MOSAIC_PATTERNS: a mosaic is six sixels, 0 to " + TT.LAST_SIXELS + ", not " + sixels);
        setCell(state, at, separated ? TT.CELL_SEPARATED : TT.CELL_CONTIGUOUS, sixels, ink, paper, 0, 0);
      } else if (o.char !== undefined) {
        const bytes = encoded(o.char, o.language);
        if (bytes.length !== TT.TEXT_BYTES) throw new TypeError("char is one character, which takes one cell");
        putText(state, row, column, bytes, ink, paper);
      } else {
        setCell(state, at, TT.CELL_CHARACTER, TT.SPACE, ink, paper, TT.SPACE_MODE, TT.NO_SETS);
      }
      return this;
    }
    // Mosaics from lines of "0" and "1", two characters a cell across and
    // three lines a cell down, for the whole block. A cell with no sixel
    // lit is left as it was: transparent, if it was never set.
    sixels(lines, options) {
      const state = blockOf(this);
      const o = optionsOf(options);
      const ink = inkOf(o);
      const paper = paperOf(o);
      const kind = flagOf(o.separated, "separated", false) ? TT.CELL_SEPARATED : TT.CELL_CONTIGUOUS;
      if (!Array.isArray(lines) || lines.length !== state.rows * 3) throw new TypeError("a block of " + state.rows + " rows is drawn by " + state.rows * 3 + " lines of sixels");
      const patterns = [];
      for (let line = 0; line < lines.length; line++) {
        const text = lines[line];
        if (typeof text !== "string" || text.length !== state.columns * 2 || /[^01]/.test(text)) {
          throw new TypeError("a line of sixels for a block " + state.columns + " wide is " + state.columns * 2 + " characters, each \"0\" or \"1\"");
        }
        for (let across = 0; across < text.length; across++) {
          if (text[across] !== "1") continue;
          const cell = ((line - (line % 3)) / 3) * state.columns + (across >> 1);
          patterns[cell] = (patterns[cell] || 0) | (1 << ((line % 3) * 2 + (across & 1)));
        }
      }
      for (let cell = 0; cell < state.rows * state.columns; cell++) {
        if (patterns[cell]) setCell(state, cell * TT.CELL_BYTES, kind, patterns[cell], ink, paper, 0, 0);
      }
      return this;
    }
    // Characters along a row of the block.
    text(row, column, text, options) {
      const state = blockOf(this);
      const o = optionsOf(options);
      const ink = inkOf(o);
      const paper = paperOf(o);
      cellAt(state, row, column);
      putText(state, row, column, encoded(text, o.language), ink, paper);
      return this;
    }
    // Makes every cell transparent again.
    clear() {
      blockOf(this).cells.fill(0);
      return this;
    }
    // The block as a Passive (default) or Adaptive object definition
    // (section 5.4; clauses 13.4 and 13.5): each row's set cells as Set
    // Active Position, then Foreground and Background Colour and Display
    // Attributes where they change, then a Block Mosaic Character from
    // the G1 Set or a G0 character (Table 29). The object's origin is its
    // row 0, column 0 (clause 13.7), where the Active Position starts, so
    // row 0 needs no Set Active Position. A Passive Object starts white
    // on black (clause 13.5); an Adaptive one from the page's attributes
    // (clause 13.4), so its first cell of a row states both colours. A
    // cell never set is not written, so what is beneath shows.
    definition(type = "passive") {
      const state = blockOf(this);
      if (type !== "passive" && type !== "adaptive") throw new TypeError("a block is a \"passive\" or \"adaptive\" object");
      const triplets = [];
      for (let row = 0; row < state.rows; row++) {
        let opened = false;
        let ink = type === "passive" ? TT.DEFAULT_INK : -1;
        let paper = type === "passive" ? TT.DEFAULT_PAPER : -1;
        let separated = false;
        for (let column = 0; column < state.columns; column++) {
          const at = (row * state.columns + column) * TT.CELL_BYTES;
          const kind = state.cells[at];
          if (kind === TT.CELL_NONE) continue;
          if (!opened && row > 0) triplets.push({ function: "setActivePosition", row, column });
          opened = true;
          if (state.cells[at + 2] !== ink) { ink = state.cells[at + 2]; triplets.push({ function: "foregroundColour", column, colour: ink }); }
          if (state.cells[at + 3] !== paper) { paper = state.cells[at + 3]; triplets.push({ function: "backgroundColour", column, colour: paper }); }
          const code = state.cells[at + 1];
          if (kind === TT.CELL_CONTIGUOUS || kind === TT.CELL_SEPARATED) {
            // Display Attributes D5 makes the mosaics separated (Table 29).
            if ((kind === TT.CELL_SEPARATED) !== separated) {
              separated = kind === TT.CELL_SEPARATED;
              triplets.push({ function: "displayAttributes", column, attributes: separated ? { underlineSeparatedMosaics: true } : {} });
            }
            // Clause 15.6.1: sixels 0 to 4 are bits 1 to 5 of the G1 code,
            // sixel 5 its bit 7, over 2/0.
            const g1 = TT.SPACE | (code & TT.G1_LOW_SIXELS) | ((code & TT.G1_LAST_SIXEL) << 1);
            triplets.push({ function: "blockMosaicCharacterFromG1Set", column, code: g1 });
          } else {
            const mode = state.cells[at + 4];
            if (mode === TT.MODE_G2) triplets.push({ function: "g2Character", column, code });
            else if (mode > TT.MODE_G0_NO_DIACRITIC) triplets.push({ function: "g0CharacterWithDiacriticalMark", column, code, diacriticalMark: mode - TT.MODE_G0_NO_DIACRITIC });
            else triplets.push({ function: "g0Character", column, code });
          }
        }
      }
      return { type, triplets };
    }
  }
  Object.freeze(Block.prototype);
  const block = (columns, rows) => {
    whole(columns, undefined, "columns");
    whole(rows, undefined, "rows");
    if (!(columns >= 1 && columns <= TT.MAX_BLOCK_COLUMNS)) throw new RangeError("COLUMNS: a block is 1 to " + TT.MAX_BLOCK_COLUMNS + " columns, not " + columns);
    if (!(rows >= 1 && rows <= TT.MAX_BLOCK_ROWS)) throw new RangeError("TELETEXT_ROWS: a block is 1 to " + TT.MAX_BLOCK_ROWS + " rows, not " + rows);
    const made = new Block();
    blockStates.set(made, { columns, rows, cells: new Uint8Array(columns * rows * TT.CELL_BYTES) });
    return made;
  };

  // Sprites and controls by id (section 5.7): each an event target the
  // host knows by its handle, which the script never sees (section 3.9).
  // What is kept here only routes events and makes section 4.3's
  // TypeError; the host holds the sprites and controls and checks every
  // call and every listener again (LISTEN).
  const byId = new Map(); // id -> { target, handle, className, detectable }
  class TeletextThing extends EventTarget {}
  Object.freeze(TeletextThing.prototype);
  const json = (value) => JSON.stringify(value);
  // Forgets a thing the host no longer holds, or is about to let go of
  // once its listeners were removed (`removeListeners`): what is left of
  // its listeners is only forgotten, since the host has dropped its own
  // record of them with the thing.
  const forgetOne = (id) => {
    const held = byId.get(id);
    if (held === undefined) return;
    forgetListeners(held.target);
    things.delete(held.handle);
    handleOf.delete(held.target);
    byId.delete(id);
  };
  // A thing made or made again: a handle the host gives again keeps its
  // target, and so its listeners; another is a new thing.
  const remember = (id, handle, className, detectable) => {
    const held = byId.get(id);
    if (held !== undefined && held.handle === handle) {
      held.className = className;
      held.detectable = detectable;
      return;
    }
    // A control declared again elsewhere: the host let the old one go,
    // with its listeners, as it made the new one.
    if (held !== undefined) forgetOne(id);
    const target = new TeletextThing();
    handleOf.set(target, handle);
    things.set(handle, target);
    parentOf.set(target, nt);
    byId.set(id, { target, handle, className, detectable });
    // The scope's end comes before the host's, which still holds it.
    core.scopeEnds(() => {
      if (!byId.get(id) || byId.get(id).target !== target) return;
      removeListeners(target);
      forgetOne(id);
    });
  };
  const classOf = (options) => (options && typeof options.class === "string" ? options.class : "");
  const hasClass = (classes, name) => classes.split(" ").filter((one) => one !== "").includes(name);
  const matching = (target) => {
    if (typeof target !== "string") throw new TypeError("a target is an id, or a full stop and a class (section 3.9)");
    if (!target.startsWith(".")) {
      const held = byId.get(target);
      return held === undefined ? [] : [[target, held]];
    }
    const found = [];
    for (const [id, held] of byId) if (hasClass(held.className, target.slice(1))) found.push([id, held]);
    return found;
  };

  const sprite = (id, options) => {
    const handle = host(OP.TT_SPRITE, json({ id, sprite: options }));
    remember(id, handle, classOf(options), !!(options && options.detectable === true));
  };
  const set = (target, changes) => {
    const count = host(OP.TT_SET, json({ target, changes }));
    if (changes !== null && typeof changes === "object") {
      for (const [, held] of matching(target)) {
        if (typeof changes.class === "string") held.className = changes.class;
        if (typeof changes.detectable === "boolean") held.detectable = changes.detectable;
      }
    }
    return count;
  };
  // The things' listeners go before the things, while the host still
  // knows their handles (TODO-7955).
  const remove = (target) => {
    const going = matching(String(target));
    for (const [, held] of going) removeListeners(held.target);
    const count = host(OP.TT_REMOVE, String(target));
    for (const [id] of going) forgetOne(id);
    return count;
  };
  const control = (id, row, column, columns, options) => {
    const o = optionsOf(options);
    if (o.joined !== undefined && typeof o.joined !== "boolean") throw new TypeError("joined is true or false");
    const document = { id };
    if (o.label !== undefined) document.label = o.label;
    if (o.class !== undefined) document.class = o.class;
    const handle = host(OP.TT_CONTROL, row, column, columns, o.joined ? 1 : 0, json(document));
    // A joined row is one more row of the control of the id; its classes
    // stay unless given.
    const held = byId.get(id);
    remember(id, handle, o.class !== undefined ? classOf(o) : o.joined && held ? held.className : "", true);
  };

  const operate = (document) => { host(OP.TT_ANIMATE, json(document)); };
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
    move(id, row, column) { operate({ operation: "move", id, row, column }); },
  });
  // Host-run animation (sections 3.9 and 5.7): the host sends each tick's
  // operations with no script running.
  const animate = (id, keyframes, timing) => core.animation(host(OP.TT_ANIMATION_START, json({ id, keyframes, timing })));

  // Events (sections 4.2 and 4.3): `click` is heard as the release over
  // the thing that was pressed, which is the press's own target.
  const POINTER_TYPES = ["click", "pointerdown", "pointerup", "pointerenter", "pointerleave", "pointermove"];
  const teletextEvent = (type, id, event) => Object.freeze({
    type, id, path: Object.freeze([id]), row: event.row, column: event.column, x: event.x, y: event.y, localX: event.localX, localY: event.localY,
    button: event.button, buttons: event.buttons, pointerId: event.pointerId, pointerType: event.pointerType, isPrimary: event.isPrimary,
    deltaX: event.deltaX, deltaY: event.deltaY,
    preventDefault() { event.preventDefault(); },
    stopPropagation() { event.stopPropagation(); },
  });
  const on = (type, target, handler) => {
    if (typeof handler !== "function") throw new TypeError("a handler is a function");
    const pointer = POINTER_TYPES.includes(type);
    if (!pointer && type !== "wheel" && type !== "cycleend") {
      throw new TypeError("nt.teletext.on: " + JSON.stringify(type) + " is not an event of a sprite or a control (section 4.2)");
    }
    const found = matching(target);
    if (found.length === 0) throw new TypeError("nt.teletext.on: no sprite or control matches " + JSON.stringify(target));
    // Section 4.3: picking never reports a sprite that is not detectable.
    if (pointer && found.some(([, held]) => !held.detectable)) {
      throw new TypeError("nt.teletext.on: a pointer listener is on a detectable sprite or a control only: " + JSON.stringify(target) + " (section 4.3)");
    }
    const heard = type === "click" ? "pointerup" : type;
    const added = [];
    for (const [id, held] of found) {
      // A once cycle's end carries the thing's id alone (section 4.2).
      const listener = type === "cycleend" ? () => handler(Object.freeze({ type, id })) : (event) => handler(teletextEvent(type, id, event));
      held.target.addEventListener(heard, listener);
      added.push([held.target, listener]);
    }
    return Object.freeze({ remove() { for (const [thing, listener] of added) thing.removeEventListener(heard, listener); } });
  };

  // Queries (section 5.7), in cells at this tick, as the host-run
  // animations have placed the sprites.
  const bounds = (id) => JSON.parse(host(OP.TT_QUERY, TT.QUERY_BOUNDS, json({ id })));
  const overlaps = (a, b) => JSON.parse(host(OP.TT_QUERY, TT.QUERY_OVERLAPS, json({ id: a, other: b })));
  const hits = (id, target) => JSON.parse(host(OP.TT_QUERY, TT.QUERY_HITS, json({ id, target })));

  // Everything the channel context drew is dropped with the page (section
  // 3.1): the host has dropped its sprites, controls and Local Objects
  // already, listeners and all, so they are only forgotten here.
  core.pageHides.push(() => {
    if (isPage()) return;
    for (const id of Array.from(byId.keys())) forgetOne(id);
  });
  teletextSprites = Object.freeze({ block, sprite, set, remove, control, animation, animate, on, bounds, overlaps, hits });
}
