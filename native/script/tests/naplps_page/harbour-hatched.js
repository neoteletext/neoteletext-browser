/*! nt
{ "api": 1, "renderer": "naplps", "keys": ["l", "b"] }
*/
// The harbour of section 7 in version 3's nt.naplps: a sky, a sea hatched
// by a fill texture, a title on the grid, and a lamp painted dark and lit
// later by the colour map alone, or set blinking (section 7.9).
const n = nt.naplps;
const sky = n.colorMap.define("sky", { green: 0.2, red: 0.0667, blue: 0.4 });
const sea = n.colorMap.define("sea", { green: 0.1333, red: 0, blue: 0.2667 });
const lamp = n.colorMap.define("lamp", { green: 0, red: 0, blue: 0 });
const lampLit = n.colorMap.define("lamp lit", { green: 0.9333, red: 1, blue: 0.5333 });
const white = n.colorMap.define("white", { green: 1, red: 1, blue: 1 });
n.paint([
  { op: "selectColor", entry: sky },
  { op: "setRectangle", filled: true, pairs: [[[0, 0.25], [0.999, 0.3125]]] },
  { op: "wait", tenths: 5 }, // half a second, played by the receiver
  { op: "selectColor", entry: sea },
  { op: "texture", fill: "horizontal-hatching" },
  { op: "setRectangle", filled: true, pairs: [[[0, 0], [0.999, 0.25]]] },
  { op: "texture", fill: "solid" },
  { op: "wait", tenths: 5 },
  { op: "selectColor", entry: white },
  { op: "gridText", row: 2, column: 4, text: "HARBOUR LIGHT", size: "double-height" },
  { op: "selectColor", entry: lamp },
  { op: "setRectangle", filled: true, pairs: [[[0.43, 0.45], [0.02, 0.02]]] },
  { op: "selectColor", entry: white },
  { op: "texture", line: "dashed" },
  { op: "setLine", relative: true, pairs: [[[0.44, 0.45], [0, -0.2]]] },
]);
nt.addEventListener("keydown", (e) => {
  e.preventDefault();
  if (e.key === "l") n.colorMap.set(lamp, { green: 0.9333, red: 1, blue: 0.5333 });
  else n.paint([{ op: "selectColor", entry: lamp }, { op: "blink", groups: [{ to: lampLit, on: 5, off: 5 }] }]);
});
