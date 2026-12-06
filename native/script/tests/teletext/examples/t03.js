// Example t03 of script-api.md section 5.13 (api/examples), its TypeScript annotations removed.
// Full Row Colour (Table 28, row mode 00001) with Black Background Colour Substitution (X/28/0 Format 1, Table 4
// triplet 13 bit 15): coloured bands behind Level 1 text with no spacing attribute and no cell spent. A Level 1
// row whose background is black by the start-of-row default shows its full row colour instead.
// Expected X/26 (address, mode, data): (41, 00001, 0x04) row 1 only, CLUT 0 entry 4 (blue); (43, 00001, 0x70)
// rows 3 to 23, S1 S0 = 11, entry 16; (45, 00001, 0x71) rows 5 to 23, entry 17; then the host's Termination
// Marker (63, 11111, 0x07: local enhancement data ends, no Local Object definitions follow). Four triplets of 208.
const tt = nt.teletext;
tt.page.settings({ blackBackgroundColourSubstitution: true });
const body = tt.colourMap.define("body", "#124"); // entry 16, CLUT 2 entry 0
const table = tt.colourMap.define("table", "#235"); // entry 17
tt.enhancement.fullRowColour(1, "blue");
tt.enhancement.fullRowColour(3, body, { toBottom: true });
tt.enhancement.fullRowColour(5, table, { toBottom: true }); // overrides the earlier one from row 5 on
tt.page.put(1, 1, "HARBOUR TIDES", { foreground: "yellow" });
tt.page.put(3, 1, "High water, metres", { foreground: "white" });
["06:12  4.1", "18:40  4.3"].forEach((line, i) => tt.page.put(5 + i, 1, line, { foreground: "cyan" }));
nt.log(`TRIPLETS ${tt.enhancement.cost().used} of ${tt.enhancement.cost().limit}`);
