// A page that paints as much as it can, every way it can, on every tick
// (the security review's finding S-06, TODO-7272, for NAPLPS version 3):
// the longest lines, polygons and text, raw fragments, repaints, colours
// and blinks without end. Every call past a bound must throw; nothing here
// may stop the page or make the host hold or send more than its bounds.
const n = nt.naplps;
const points = [];
for (let index = 0; index < 1024; index++) points.push([(index % 480) / 960, (index % 270) / 960]);
const steps = [];
for (let index = 0; index < 4095; index++) steps.push([((index * 7) % 13) / 960, ((index * 13) % 7) / 960]);
const bytes = new Uint8Array(40000).fill(0x41);
let thrown = 0, painted = 0;
function attempt(fn) {
  try { fn(); painted++; } catch (error) {
    if (!(error instanceof RangeError) && !(error instanceof TypeError)) throw error;
    thrown++;
  }
}
function flood() {
  for (let index = 0; index < 20; index++) attempt(() => n.colorMap.define("c" + index + "-" + nt.now(), { green: 1, red: 1, blue: 1 }));
  for (let index = 0; index < 40; index++)
    attempt(() => n.paint([{ op: "selectColor", entry: index % 16 }, { op: "blink", groups: [{ to: (index + 1) % 16, on: 1 + (index % 3), off: 1 }] }]));
  for (let index = 0; index < 20; index++) attempt(() => n.colorMap.set(index % 16, { green: (index % 10) / 10, red: 0, blue: 0 }));
  attempt(() => n.repaint(new Array(10).fill({ op: "line", to: points })));
  attempt(() => n.paint(new Array(10).fill({ op: "line", to: points })));
  attempt(() => n.paint([{ op: "setPolygon", filled: true, first: [0.1, 0.1], steps }, { op: "setPolygon", first: [0.1, 0.1], steps }]));
  attempt(() => n.paint(new Array(40).fill({ op: "line", to: points })));
  attempt(() => n.paint([...new Array(30).fill({ op: "gridText", row: 1, column: 0, text: "x".repeat(80) }), { op: "wait", tenths: 63 }, { op: "wait", tenths: 63 }]));
  attempt(() => n.paint([{ op: "characters", text: "y".repeat(100000) }]));
  attempt(() => n.paint([{ op: "raw", bytes }]));
  console.log("flood " + painted + " " + thrown);
}
flood();
nt.addEventListener("tick", flood);
setInterval(flood, 17);
