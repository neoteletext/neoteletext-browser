// Example t07 of script-api.md section 5.13 (api/examples), its TypeScript annotations removed.
// One page for every level. Colour Table Re-mapping (X/28/0 Format 1, Table 4 triplet 13 bits 16 to 18): code 111
// takes the Level 1 page's spacing foreground colours from CLUT 2 and its backgrounds from CLUT 3, so the page's
// own spacing attributes show a redefined palette at Levels 2.5 and 3.5, and the eight colours of CLUT 0 at Levels
// 1 and 1.5, which ignore X/28/0. An accented word written by X/26 (a G0 character with its diacritical mark, column
// mode 1xxxx, Level 1.5) has its Level 1 fallback in the same cells (Table 25).
// Expected X/28/0 Format 1: triplet 13 bits 16 to 18 = 111; CLUT 2 entries 1 and 6 and CLUT 3 entry 4 in the
// colour map words of triplets 2 to 13.
// Expected X/26 for "Café": (40 + 3, 00100, 1) Set Active Position row 3 column 1; (4, 10010, 0x65), "e" with
// mark 2 of column 4 of G2 (acute); the Termination Marker. "Cafe" stays on the Level 1 page.
const tt = nt.teletext;
tt.page.settings({ colourTableRemapping: { foregroundClut: 2, backgroundClut: 3 } });
// Spacing colour n then means CLUT 2 entry n (foreground) or CLUT 3 entry n (background): entries 16 + n, 24 + n.
tt.colourMap.set(16 + 1, "#f60"); // what "red" text shows at 2.5: orange
tt.colourMap.set(16 + 6, "#6cf"); // "cyan": a paler blue
tt.colourMap.set(24 + 4, "#013"); // "blue" backgrounds: a deep navy
// As the example has it, this put needs more attribute cells before column 1 than the one there is (section 5.1
// rule 3), so the host refuses it; the round-trip test keeps the call and checks the refusal.
try {
  tt.page.put(1, 1, "HARBOUR CAFE", { foreground: "red", background: "blue" });
} catch (error) {
  nt.log(`REFUSED ${error.name} ${error.message.split(":")[0]}`);
}
tt.page.put(3, 1, "Cafe open 07:00", { foreground: "cyan" });
tt.enhancement.put(3, 1, "Café", { fallback: "Cafe" });
nt.log(`LEVEL ${tt.level}`);
