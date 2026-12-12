// Sections 5.1 to 5.6 through nt.teletext: each call's result and each refusal's kind and bound (tests/teletext.rs).
const tt = nt.teletext;
check("frozen", Object.isFrozen(tt) && Object.isFrozen(tt.page) && Object.isFrozen(tt.enhancement) && Object.isFrozen(tt.colourMap) && Object.isFrozen(tt.limits));
equal("level", tt.level, 2.5);
equal("a limit", tt.limits.localEnhancementTriplets, 208);
equal("regis", nt.regis, undefined);

// The page plane (5.1).
equal("put gives its cells", tt.page.put(1, 2, "HARBOUR NEWS", { foreground: "yellow", size: "double-height" }), 14);
equal("at", tt.page.at(1, 1), 3);
equal("named colour", tt.page.put(2, 1, "a", { foreground: 6 }), tt.page.put(3, 1, "a", { foreground: "cyan" }));
throws("attribute cell", RangeError, "TELETEXT_ATTRIBUTE_CELL: row 1, column 13 holds the code 83", () => tt.page.put(1, 14, "x", { foreground: "red" }));
throws("row 0", RangeError, "TELETEXT_ROWS: ", () => tt.page.put(0, 0, "x"));
throws("row 24", RangeError, "TELETEXT_ROWS: ", () => tt.page.codes(24, 0, new Uint8Array(1)));
throws("colour name", TypeError, "foreground is 0 to 7 or one of black, red", () => tt.page.put(2, 5, "x", { foreground: "amber" }));
throws("colour 8", RangeError, "COLOURS: ", () => tt.page.put(2, 5, "x", { foreground: 8 }));
throws("size", TypeError, "size is one of normal, double-height", () => tt.page.put(2, 5, "x", { size: 2 }));
throws("version 1's names", TypeError, "a spacing style has no member \"ink\"", () => tt.page.put(2, 5, "x", { ink: 1 }));
throws("mosaic", TypeError, "mosaic is false", () => tt.page.put(2, 5, "x", { mosaic: true }));
throws("text", TypeError, "text is a string", () => tt.page.put(2, 5, 7));
throws("unshown", TypeError, "the page's character sets cannot show '☃' (U+2603)", () => tt.page.put(2, 5, "☃"));
equal("nothing was written", tt.page.at(2, 5), 32);
equal("mosaics", tt.page.put(6, 3, "", { mosaic: "separated", foreground: "red", holdMosaics: true }), 3);
equal("mosaic colour", tt.page.at(6, 2), 0x11);
tt.page.codes(6, 3, new Uint8Array([0x7f, 0x35]));
throws("code", RangeError, "MAX_ROW_CODE: ", () => tt.page.codes(6, 3, new Uint8Array([0x80])));
throws("codes type", TypeError, "codes is a Uint8Array", () => tt.page.codes(6, 3, [0x41]));
throws("blit length", RangeError, "BLIT_CODES: ", () => tt.page.blit(new Uint8Array(919)));
const plane = new Uint8Array(920).fill(0x20);
plane[0] = 0x41;
tt.page.blit(plane);
plane[0] = 0x42;
equal("blit copies", tt.page.at(1, 0), 0x41);
tt.page.scroll(1, 3, 2);
equal("scroll", tt.page.at(3, 0), 0x41);
tt.page.clear(3, 3);
equal("clear rows", tt.page.at(3, 0), 32);
tt.page.codes(23, 39, new Uint8Array([0x5a]));
tt.page.clear();
equal("clear", tt.page.at(23, 39), 32);
tt.page.settings({ defaultScreenColour: 4, defaultRowColour: "blue", blackBackgroundColourSubstitution: true });
tt.page.settings({});
throws("settings", RangeError, "COLOUR_MAP_ENTRIES: ", () => tt.page.settings({ defaultScreenColour: 32 }));
throws("version 1's settings", TypeError, "nt.teletext.page.settings: $: no member \"screen\"", () => tt.page.settings({ screen: 4 }));
tt.page.settings({ defaultScreenColour: 0, defaultRowColour: 0, blackBackgroundColourSubstitution: false });

// The Colour Map (5.6).
const amber = tt.colourMap.define("amber", "#fa0");
equal("first entry", amber, 16);
equal("CLUTs 2 and 3 first, also with level35", tt.colourMap.define("deep", "#012", { level35: true }), 17);
tt.colourMap.set(amber, "#400");
tt.colourMap.set(2, "#0a0");
throws("colour form", TypeError, "a colour is", () => tt.colourMap.define("x", "red"));
throws("long form", TypeError, "a colour is", () => tt.colourMap.define("x", "#ffaa00"));
throws("entry 8", RangeError, "COLOUR_TRANSPARENT: ", () => tt.colourMap.set(8, "#000"));
throws("entry 32", RangeError, "COLOUR_MAP_ENTRIES: ", () => tt.colourMap.set(32, "#000"));

// The local enhancement data and its encoders (5.2, 5.3).
equal("no triplets yet", JSON.stringify(tt.enhancement.cost()), '{"limit":208,"used":0,"packets":0,"byFunction":{},"byObject":{}}');
const band = tt.enhancement.fill(22, 0, 1, 40, { background: amber, foreground: 0 });
equal("a band's triplets", band.map((triplet) => triplet.function).join(), "setActivePosition,foregroundColour,backgroundColour");
equal("a band is four triplets", tt.enhancement.cost().used, 4);
const cafe = tt.enhancement.put(10, 5, "café", { foreground: 3, flash: true });
equal("a run and its restoring", cafe.map((triplet) => triplet.function).join(), "setActivePosition,foregroundColour,additionalFlashFunctions,g0Character,g0Character,g0Character,g0CharacterWithDiacriticalMark,foregroundColour,additionalFlashFunctions");
throws("entry 32", RangeError, "COLOUR_MAP_ENTRIES: ", () => tt.enhancement.fill(1, 0, 1, 1, { foreground: 32 }));
throws("no rows", RangeError, "TELETEXT_ROWS: ", () => tt.enhancement.fill(1, 0, 0, 1, { foreground: 1 }));
tt.enhancement.clear();
equal("cleared", tt.enhancement.cost().used, 0);
throws("budget", RangeError, "LOCAL_TRIPLETS: ", () => { for (let row = 1; row <= 23; row++) for (let column = 0; column < 40; column += 2) tt.enhancement.fill(row, column, 1, 1, { foreground: 1 }); });
check("the budget held", tt.enhancement.cost().used <= 208);
tt.enhancement.clear();
equal("a program", tt.enhancement.program([{ function: "setActivePosition", row: 3, column: 0 }, { function: "foregroundColour", column: 0, colour: "yellow" }]), 2);
tt.defineObject("mark", { type: "passive", triplets: [{ function: "g0Character", column: 0, code: 42 }] });
tt.enhancement.program([{ function: "passiveObjectInvocation", object: { source: "local", id: "mark" } }]);
equal("an object's cost", JSON.stringify(tt.enhancement.cost().byObject), '{"mark":2}');
throws("nesting", RangeError, "TELETEXT_OBJECT_NESTING: ", () => tt.defineObject("p", { type: "passive", triplets: [{ function: "passiveObjectInvocation", object: { source: "public", objectNumber: 1 } }] }));
throws("no DRCS", TypeError, "nt.teletext.enhancement.program: $[0].function: \"drcsCharacterInvocation\" has no form: DRCS of every kind is banned (REQ-2196", () => tt.enhancement.program([{ function: "drcsCharacterInvocation", column: 0, code: 33 }]));
tt.enhancement.clear();
tt.removeObject("mark");
equal("nothing left", tt.enhancement.cost().used, 0);

// Text (5.6).
equal("measure", tt.measure("café"), 4);
equal("measure past a row", tt.measure("w".repeat(45)), 45);
equal("decomposed text is composed first", tt.measure("cafe\u0301"), 4);
const languages = tt.languages();
equal("languages", JSON.stringify(languages[0]), '{"tag":"en","name":"English","direction":"ltr"}');
check("a right-to-left language", languages.some((language) => language.tag === "he" && language.direction === "rtl"));
equal("German", tt.page.put(8, 0, "Grüße", { language: "de" }), 5);
equal("its national option", tt.page.at(8, 2), 0x7d);
throws("language", TypeError, "language is a tag", () => tt.page.put(8, 0, "x", { language: "tlh" }));

// Controls by id (5.7).
equal("a control gives nothing", tt.control("forecast", 4, 1, 19, { label: "Shipping forecast", class: "menu" }), undefined);
equal("bounds", JSON.stringify(tt.bounds("forecast")), '{"x":1,"y":4,"width":19,"height":1}');
tt.control("forecast", 5, 1, 19, { joined: true });
equal("joined is one more row of the control", JSON.stringify(tt.bounds("forecast")), '{"x":1,"y":4,"width":19,"height":2}');
tt.control("tides", 5, 30, 5, { class: "menu" });
check("overlaps", !tt.overlaps("forecast", "tides") && tt.overlaps("forecast", "forecast"));
equal("hits by class leave out the control itself", JSON.stringify(tt.hits("forecast", ".menu")), "[]");
tt.animation.look("forecast", "pressed");
tt.animation.look("forecast", null);
throws("look", TypeError, "nt.teletext.animation", () => tt.animation.look("forecast", "alternative"));
throws("a control does not move", TypeError, "", () => tt.animation.move("forecast", 1, 1));
throws("over another", TypeError, "a control already holds", () => tt.control("other", 4, 10, 3));
throws("label bound", RangeError, "MAX_LABEL_BYTES: ", () => tt.control("tides", 5, 30, 5, { label: "l".repeat(256) }));
throws("joined to another id", TypeError, "nt.teletext.control", () => tt.control("other", 6, 1, 19, { joined: true }));
let heard = [];
tt.on("pointerup", "forecast", (event) => heard.push("control " + (event.id === "forecast")));
nt.addEventListener("pointerup", () => { heard.push("nt true"); console.log(heard.join(", ")); });
equal("removed", tt.remove("tides"), 1);
throws("removed look", TypeError, "", () => tt.animation.look("tides", "hover"));
const scope = nt.scope(() => { tt.control("scoped", 9, 0, 4); });
equal("a scope's control", tt.enhancement.cost().used, 9);
scope.end();
equal("gone with the scope", tt.enhancement.cost().used, 7);
equal("budget", [Object.keys(nt.budget().renderer), Object.keys(nt.budget().components)].join(), "localEnhancementTriplets,colourMapEntries,controls,sprites,bitmapCellsLossy,components,uiNodes");
equal("controls", nt.budget().renderer.controls.used, 1);
done();
