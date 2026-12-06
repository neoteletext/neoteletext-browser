// Example t06 of script-api.md section 5.13 (api/examples), its TypeScript annotations removed.
// A right side panel of 16 columns (clause 12.5) holding a tide table. Side-panel data "is transmitted via objects
// only" (12.5): a Passive Object whose characters are G0 characters (column mode 01001), invoked with an Origin
// Modifier whose column offset of 40 reaches the panel ("The valid range is 0 to 71 ... allowing access to the
// side-panels", Table 28). An object may not spread from the panel into the page (12.5.4 rule 4), so each line is
// at most 16 characters. X/28/0 Format 1: Right Side Panel 1, Side Panel Status Flag 1 (Levels 2.5 and 3.5),
// Number of Columns 0 (one panel of 16). A receiver without side panels shows the 40-column page alone.
// Expected X/26: (41, 00100, 0) Set Active Position row 1 column 0; (40, 10000, 40) Origin Modifier, row offset 0,
// column offset 40; (address, 10011, data) Passive Object Invocation of the local object "tides".
const tt = nt.teletext;
tt.page.settings({ sidePanels: { leftSidePanel: false, rightSidePanel: true, sidePanelStatusFlag: "levels-2.5-and-3.5", numberOfColumnsInSidePanels: 0 } });
const PANEL_COLUMNS = 16;
const LINES = ["TIDES", "06:12 HW 4.1", "12:30 LW 0.9", "18:40 HW 4.3"];
const characters = (row, text) => [
  { function: "setActivePosition", row, column: 0 },
  ...Array.from(text.slice(0, PANEL_COLUMNS), (char, column) => ({ function: "g0Character", column, code: char.charCodeAt(0) })),
];
// Inside an object the Active Position starts at row 0, column 0, its origin (clause 13.7), and Set Active
// Position addresses its rows 1 to 23 (clause 12.3.2), so the four lines are rows 1 to 4 below the origin: page
// rows 2 to 5, in the panel's columns 40 to 55.
tt.defineObject("tides", { type: "passive", triplets: LINES.flatMap((text, i) => characters(i + 1, text)) });
tt.enhancement.program([
  { function: "setActivePosition", row: 1, column: 0 },
  { function: "originModifier", rowOffset: 0, columnOffset: 40 },
  { function: "passiveObjectInvocation", object: { source: "local", id: "tides" } },
]);
// As the example has it, this put needs more attribute cells before column 1 than the one there is (section 5.1
// rule 3), so the host refuses it; the round-trip test keeps the call and checks the refusal.
try {
  tt.page.put(1, 1, "HARBOUR", { foreground: "yellow", size: "double-height" });
} catch (error) {
  nt.log(`REFUSED ${error.name} ${error.message.split(":")[0]}`);
}
nt.log(`TRIPLETS ${tt.enhancement.cost().used} of ${tt.enhancement.cost().limit}`);
