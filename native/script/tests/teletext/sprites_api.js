// Section 5.3 through nt.teletext: each call's result and each refusal's kind and bound, as JavaScript is given them (tests/teletext_sprites.rs).
const tt = nt.teletext;
check("frozen", Object.isFrozen(tt) && typeof tt.block === "function" && typeof tt.sprite === "function");

// Blocks.
const hull = tt.block(3, 2);
equal("a block's size", hull.columns * 10 + hull.rows, 32);
equal("sixels chains", hull.sixels(["011110", "111111", "111111", "100001", "100001", "000000"], { foreground: 7 }), hull);
throws("block columns", RangeError, "COLUMNS: a block is 1 to 40 columns", () => tt.block(41, 1));
throws("block rows", RangeError, "TELETEXT_ROWS: a block is 1 to 23 rows", () => tt.block(1, 24));
throws("block size type", TypeError, "columns is a whole number", () => tt.block(1.5, 1));
throws("sixel lines", TypeError, "a block of 2 rows is drawn by 6 lines", () => hull.sixels(["011110"]));
throws("sixel characters", TypeError, "a line of sixels for a block 3 wide is 6 characters", () => hull.sixels(["01111x", "", "", "", "", ""]));
throws("cell row", RangeError, "TELETEXT_ROWS: a row of this block is 0 to 1", () => hull.cell(2, 0, { sixels: 1 }));
throws("cell column", RangeError, "COLUMNS: a column of this block is 0 to 2", () => hull.cell(0, 3, { sixels: 1 }));
throws("cell sixels", RangeError, "MOSAIC_PATTERNS: ", () => hull.cell(0, 0, { sixels: 64 }));
throws("cell both", TypeError, "a cell is a character or a mosaic", () => hull.cell(0, 0, { sixels: 1, char: "a" }));
throws("cell char", TypeError, "char is one character", () => hull.cell(0, 0, { char: "ab" }));
throws("cell foreground", RangeError, "COLOUR_MAP_ENTRIES: ", () => hull.cell(0, 0, { sixels: 1, foreground: -1 }));
throws("text too wide", RangeError, "COLUMNS: the text takes 4 cells from column 0 of a block 3 wide", () => hull.text(0, 0, "abcd"));
throws("text unshown", TypeError, "the page's character sets cannot show", () => hull.text(0, 0, "☃"));
const word = tt.block(4, 1).text(0, 0, "café", { foreground: 3, background: 4 });
equal("a block of text", word.columns, 4);

// The Local Objects the sprites' frames are (5.4).
tt.defineObject("hull", hull.definition());
const flag = tt.block(2, 2).cell(0, 0, { char: "A", foreground: 1 }).cell(0, 1, { sixels: 63, separated: true, foreground: 2 }).cell(1, 0, { background: 6 });
tt.defineObject("flag", flag.definition());
tt.defineObject("two", tt.block(2, 2).cell(0, 0, { sixels: 21 }).definition("adaptive"));

// Sprites by id (5.7).
equal("a sprite gives nothing", tt.sprite("boat", { frames: ["hull"], row: 21, column: 18, rows: 2, columns: 3, label: "Boat" }), undefined);
equal("bounds", JSON.stringify(tt.bounds("boat")), '{"x":18,"y":21,"width":3,"height":2}');
tt.animation.move("boat", 19, 7);
equal("moved, row then column", JSON.stringify(tt.bounds("boat")), '{"x":7,"y":19,"width":3,"height":2}');
throws("column reach", RangeError, "MAX_SPRITE_COLUMN: ", () => tt.animation.move("boat", 1, 40));
throws("row reach", RangeError, "MAX_SPRITE_ROW: ", () => tt.animation.move("boat", -25, 0));
equal("a refused move moves nothing", tt.bounds("boat").x, 7);
tt.animation.move("boat", 0, -2);
equal("cut to rows 1 to 23 and columns 0 to 39", JSON.stringify(tt.bounds("boat")), '{"x":0,"y":1,"width":1,"height":1}');
tt.animation.move("boat", 23, 39);
equal("cut at the bottom right", JSON.stringify(tt.bounds("boat")), '{"x":39,"y":23,"width":1,"height":1}');
tt.animation.move("boat", -24, 0);
equal("wholly off the page", tt.bounds("boat"), null);
tt.animation.move("boat", 19, 7);
tt.animation.hide("boat");
equal("hidden has no bounds", tt.bounds("boat"), null);
tt.animation.show("boat");
tt.animation.order("boat", 3, -128);
throws("layer 0", RangeError, "LAST_LAYER: ", () => tt.animation.order("boat", 0, 0));
throws("layer 4", RangeError, "LAST_LAYER: ", () => tt.sprite("other", { frames: ["hull"], row: 1, column: 1, rows: 1, columns: 1, layer: 4 }));
throws("order", RangeError, "SPRITE_ORDER: ", () => tt.animation.order("boat", 3, 128));
throws("shown type", TypeError, "nt.teletext.set", () => tt.set("boat", { shown: 1 }));
throws("frame beyond", RangeError, "MAX_OBJECT_FRAMES: ", () => tt.animation.frame("boat", 1));
throws("a look is a control's", TypeError, "", () => tt.animation.look("boat", "hover"));
throws("no row", TypeError, "nt.teletext.sprite", () => tt.sprite("other", { frames: ["hull"], column: 1, rows: 1, columns: 1 }));
throws("no frames", RangeError, "MAX_OBJECT_FRAMES: ", () => tt.sprite("other", { frames: [], row: 1, column: 1, rows: 1, columns: 1 }));
throws("frames past the bound", RangeError, "MAX_OBJECT_FRAMES: ", () => tt.sprite("other", { frames: new Array(tt.limits.maxObjectFrames + 1).fill("hull"), row: 1, column: 1, rows: 1, columns: 1 }));
throws("an object the page has not defined", TypeError, "nt.teletext.sprite", () => tt.sprite("other", { frames: ["nothing"], row: 1, column: 1, rows: 1, columns: 1 }));
throws("a member the schema has not", TypeError, "nt.teletext.sprite", () => tt.sprite("other", { frames: ["hull"], row: 1, column: 1, rows: 1, columns: 1, kind: "passive" }));
throws("label bytes", RangeError, "MAX_LABEL_BYTES: ", () => tt.set("boat", { label: "x".repeat(256) }));
throws("rows", RangeError, "TELETEXT_ROWS: ", () => tt.set("boat", { rows: 24 }));
throws("an id no sprite has", TypeError, "nt.teletext.set", () => tt.set("nothing", { row: 1 }));
equal("a class none has changes nothing", tt.set(".nothing", { row: 1 }), 0);
equal("a refused sprite leaves nothing", nt.budget().renderer.sprites.used, 1);
tt.sprite("far", { frames: [{ source: "global", objectNumber: 511 }, { source: "public", objectNumber: 0 }], row: 1, column: 1, rows: 1, columns: 1 });
equal("a public or global frame", tt.remove("far"), 1);
throws("an object number past 511", RangeError, "OBJECT_NUMBER_BITS: ", () => tt.sprite("far", { frames: [{ source: "public", objectNumber: 512 }], row: 1, column: 1, rows: 1, columns: 1 }));

// Frames and cycles.
tt.sprite("flagship", { frames: ["flag", "two", "two"], row: 5, column: 5, rows: 2, columns: 2, detectable: true, wheel: true, shown: false, order: 3, class: "ship fleet" });
tt.animation.frame("flagship", 2);
tt.animation.cycle("flagship", 0, 2, 10);
throws("cycle order", RangeError, "MAX_OBJECT_FRAMES: ", () => tt.animation.cycle("flagship", 2, 1, 10));
throws("cycle period", RangeError, "MAX_CYCLE_PERIOD: ", () => tt.animation.cycle("flagship", 0, 1, __MAX_CYCLE_PERIOD__ + 1));
throws("cycle period 0", RangeError, "MAX_CYCLE_PERIOD: ", () => tt.animation.cycle("flagship", 0, 1, 0));
throws("cycle last", RangeError, "MAX_OBJECT_FRAMES: ", () => tt.animation.cycle("flagship", 0, 3, 10));
tt.animation.stopCycle("flagship");
tt.animation.cycle("flagship", 1, 2, 4, { once: true });
check("overlaps needs both shown", tt.overlaps("flagship", "boat") === false);
tt.animation.show("flagship");
tt.animation.move("boat", 6, 6);
check("overlaps", tt.overlaps("flagship", "boat") && tt.overlaps("boat", "flagship"));
throws("overlaps of nothing", TypeError, "nt.teletext.overlaps", () => tt.overlaps("boat", "nothing"));
equal("hits by class", JSON.stringify(tt.hits("boat", ".fleet")), '["flagship"]');
equal("hits leave out the sprite itself", JSON.stringify(tt.hits("flagship", ".fleet")), "[]");

// The budget report (3.7).
equal("sprites", JSON.stringify(nt.budget().renderer.sprites), '{"used":2,"limit":' + tt.limits.maxSprites + ',"unit":"sprites","source":{"kind":"record","reference":"ANIM-7"}}');

// Events: a sprite is heard, then nt.
let heard = "";
tt.on("pointerup", "flagship", () => { heard += "sprite "; });
throws("a listener on a sprite that is not detectable", TypeError, "nt.teletext.on: a pointer listener", () => tt.on("pointerup", "boat", () => {}));
throws("a listener on nothing", TypeError, "nt.teletext.on: no sprite", () => tt.on("pointerup", "nothing", () => {}));
nt.addEventListener("pointerup", (e) => { heard += "nt " + e.things.length; console.log(heard); });
tt.on("cycleend", ".ship", (e) => { console.log("cycle ended: " + e.id); });

// Removal, and removal twice is nothing.
tt.sprite("gone", { frames: ["two"], row: 2, column: 2, rows: 2, columns: 2 });
equal("removed", tt.remove("gone"), 1);
equal("removed twice", tt.remove("gone"), 0);
throws("removed has no bounds", TypeError, "nt.teletext.bounds", () => tt.bounds("gone"));

// The page may use the whole of the sprites: the per-context shares are
// withdrawn (DEC-8009 item 3), and no channel script is open here.
for (let n = 2; n < tt.limits.maxSprites; n++) tt.sprite("many-" + n, { class: "many", frames: ["two"], row: 1, column: n % 40, rows: 1, columns: 1 });
throws("the whole budget", RangeError, "MAX_SPRITES: ", () => tt.sprite("one-more", { frames: ["two"], row: 1, column: 1, rows: 1, columns: 1 }));
equal("removed by class", tt.remove(".many"), tt.limits.maxSprites - 2);
equal("released", nt.budget().renderer.sprites.used, 2);

// Controls by id, apart from sprites.
tt.control("door", 10, 0, 4, { label: "Door", class: "fleet" });
throws("a control's id is not a sprite's", TypeError, "nt.teletext.sprite", () => tt.sprite("door", { frames: ["two"], row: 1, column: 1, rows: 1, columns: 1 }));
throws("a sprite's id is not a control's", TypeError, "nt.teletext.control", () => tt.control("boat", 12, 0, 4));
equal("a control's bounds", JSON.stringify(tt.bounds("door")), '{"x":0,"y":10,"width":4,"height":1}');
tt.animation.look("door", "pressed");
tt.animation.hide("door");
equal("a hidden control", tt.bounds("door"), null);
tt.animation.reset("door");
equal("a control reset", tt.bounds("door").width, 4);
equal("removed with its kind", tt.remove("door"), 1);
done();
