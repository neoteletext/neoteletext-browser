// Example t04 of script-api.md section 5.13 (api/examples), its TypeScript annotations removed.
// G3 line drawing and smoothed mosaics (Table 48) in both of Table 29's forms. The box uses column mode 00010,
// "G3 Set at Level 1.5", which Level 1.5, 2.5 and 3.5 receivers all read; under it the Level 1 page carries
// fallback characters ("+", "-", "|"), which a Level 1 receiver shows (Table 25). The sloped edge uses column mode
// 01011, the G3 character at Levels 2.5 and 3.5, which "Level 1.5 decoders should ignore", because it needs the
// Level 2.5 colour before it. G3 codes, as the engine reads Table 48: 5/0 vertical, 5/1 horizontal, 5/2 down
// and right, 5/3 down and left, 5/4 up and right, 5/5 up and left; 2/0 to 2/15 smoothed mosaics.
// Expected X/26 for the box's first row: (45, 00100, 10) Set Active Position row 5 column 10; (10, 00010, 0x52);
// (11, 00010, 0x51) … (18, 00010, 0x51); (19, 00010, 0x53). 28 triplets for the box, 3 for the edge and the Termination Marker: 32.
const tt = nt.teletext;
const LEFT = 10;
const RIGHT = 19;
const TOP = 5;
const BOTTOM = 8;
const G3_VERTICAL = 0x50;
const G3_HORIZONTAL = 0x51;
const G3_CORNERS = { downRight: 0x52, downLeft: 0x53, upRight: 0x54, upLeft: 0x55 };
const G3_SLOPE = 0x20; // the first smoothed mosaic of Table 48
const box = [];
for (let row = TOP; row <= BOTTOM; row++) {
  const edge = row === TOP || row === BOTTOM;
  // The example has "|" here, which the English set cannot show: its code 7/12 is "‖" (EN 300 706 Table 36), so the
  // host refuses "|" (section 5.8). The round-trip test writes the English set's own character for the fallback.
  tt.page.put(row, LEFT, edge ? "+" + "-".repeat(RIGHT - LEFT - 1) + "+" : "\u2016", { foreground: "white" });
  if (!edge) tt.page.put(row, RIGHT, "\u2016");
  box.push({ function: "setActivePosition", row, column: LEFT });
  for (let column = LEFT; column <= RIGHT; column++) {
    if (!edge && column !== LEFT && column !== RIGHT) continue;
    const code =
      row === TOP ? (column === LEFT ? G3_CORNERS.downRight : column === RIGHT ? G3_CORNERS.downLeft : G3_HORIZONTAL)
      : row === BOTTOM ? (column === LEFT ? G3_CORNERS.upRight : column === RIGHT ? G3_CORNERS.upLeft : G3_HORIZONTAL)
      : G3_VERTICAL;
    box.push({ function: "g3CharacterAtLevel15", column, code });
  }
}
tt.enhancement.program(box);
tt.enhancement.program([
  { function: "setActivePosition", row: 10, column: 4 },
  { function: "foregroundColour", column: 4, colour: "green" },
  { function: "g3Character", column: 4, code: G3_SLOPE },
]);
nt.log(`TRIPLETS ${tt.enhancement.cost().used}`);
