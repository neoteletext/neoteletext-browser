/*! nt
{ "api": 1, "renderer": "regis", "pointer": "press", "keys": ["Enter"] }
*/
// Laid out on the 960 by 540 screen (DEC-7789): the 800 by 480 page's places scaled by 6/5 across and 9/8 down.
const g = nt.regis;
const sky = g.outputMap.define("sky", { h: 0, l: 25, s: 60 });
const ink = g.outputMap.define("ink", { h: 0, l: 100, s: 0 });
const hot = g.outputMap.define("hot", { h: 150, l: 50, s: 100 }); // orange: between red (120) and yellow (180), VT 2.4.4.2
// ReGIS has no rectangle: a filled box is one line shaded to a reference line (VT 3.7.2).
const box = (width, height) => [{ position: [[0, 0]] }, { vector: [[width, null]], write: { shading: { toY: height } } }];
g.drawing("background", { layer: 0, contents: [                 // layer 0 is kept as a raster
  { write: { foregroundIntensity: sky } }, ...box(959, 539), // the whole 960 by 540 screen
  { write: { foregroundIntensity: ink } }, { position: [[72, 45]] }, { text: "HARBOUR PATROL", options: { size: 3 } },
] });
g.drawing("caption", { x: 72, y: 472, paintRate: 20, contents: [  // 2,000 work units a second
  { write: { foregroundIntensity: ink } }, { position: [[0, 0]] }, { text: "Press the button or Enter." },
] });
const face = (id, colour) => g.drawing(id, { shown: false, contents: [
  { write: { foregroundIntensity: colour } }, ...box(160, 40),
  { write: { foregroundIntensity: 0 } }, { position: [[40, 10]] }, { text: "START" },
] });
face("face", ink);
face("face-hot", hot);
face("face-pressed", sky);
g.drawing("button", { x: 384, y: 338, source: "face", hover: "face-hot", pressed: "face-pressed", detectable: true, label: "Start" });
nt.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); nt.navigate("106"); } });
