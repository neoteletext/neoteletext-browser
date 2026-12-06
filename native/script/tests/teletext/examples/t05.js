/*! nt { "keys": ["ArrowUp", "ArrowDown"] } */
// Example t05 of script-api.md section 5.13 (api/examples), its TypeScript annotations removed.
// An Active Object defined once and invoked where it is needed (clause 13.3): "the triplets in the object
// definition have the same effect as they would have if they were placed in the local enhancement data ... at the
// current Active Position", and its attributes run "to the end of the row on which they are invoked, regardless of
// whether the characters are defined by the Active Object or by the Level 1 page". So one definition highlights
// any menu line's Level 1 text: three triplets defined once, then two triplets an invocation.
// Expected definition: Active Object Definition (local; the host writes its designation code and triplet number),
// (0, 00011, 0x04) Background Colour blue, (0, 00000, 0x03) Foreground Colour yellow.
// Expected invocation at row 4: (44, 00100, 2) Set Active Position column 2; (address, 10001, data) Active Object
// Invocation of the local object, source bits 01 with its designation code and triplet number.
const tt = nt.teletext;
const ITEMS = ["Tides", "Weather", "Ferries", "Harbour cam"];
const FIRST_ROW = 4;
// The lines carry no colour attribute of their own: an Alpha White in column 2 is Set-After and would act from
// column 3, after the object's yellow, and hide it (Table 26).
ITEMS.forEach((text, i) => tt.page.put(FIRST_ROW + 2 * i, 3, text));
tt.defineObject("highlight", {
  type: "active",
  triplets: [
    { function: "backgroundColour", column: 0, colour: "blue" },
    { function: "foregroundColour", column: 0, colour: "yellow" },
  ],
});
const invoke = (i) => [
  { function: "setActivePosition", row: FIRST_ROW + 2 * i, column: 2 },
  { function: "activeObjectInvocation", object: { source: "local", id: "highlight" } },
];
let selected = 0;
const show = () => {
  tt.enhancement.clear(); // the definition stays; only the invocations are rewritten
  tt.enhancement.program(invoke(selected));
  nt.log(`SELECTED ${ITEMS[selected]} TRIPLETS ${tt.enhancement.cost().used}`);
};
show();
nt.addEventListener("keydown", (event) => {
  if (event.key === "ArrowDown") selected = (selected + 1) % ITEMS.length;
  else if (event.key === "ArrowUp") selected = (selected + ITEMS.length - 1) % ITEMS.length;
  else return;
  event.preventDefault();
  show();
});
