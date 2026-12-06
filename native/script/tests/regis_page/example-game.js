/*! nt
{ "api": 1, "renderer": "regis", "tick": 2, "keys": ["ArrowLeft", "ArrowRight"] }
*/
const g = nt.regis;
const sea = g.outputMap.define("sea", { h: 0, l: 20, s: 100 });
const wood = g.outputMap.define("wood", { h: 150, l: 40, s: 60 });
const ink = g.outputMap.define("ink", { h: 0, l: 100, s: 0 });
g.drawing("sea", { layer: 0, contents: [{ write: { foregroundIntensity: sea } }, { position: [[0, 400]] }, { vector: [[799, null]], write: { shading: { toY: 479 } } }] });
g.drawing("boat-shape", { shown: false, contents: [{ write: { foregroundIntensity: wood } }, { position: [[0, 0]] }, { fill: [{ vector: [[80, 0], [64, 20], [16, 20], [0, 0]] }] }] });
g.drawing("crate-shape", { shown: false, contents: [{ write: { foregroundIntensity: wood, pattern: 4 } }, { position: [[0, 0]] }, { fill: [{ vector: [[16, 0], [16, 16], [0, 16], [0, 0]] }] }] });
g.drawing("boat", { source: "boat-shape", layer: 2, x: 360, y: 380 });
g.drawing("score", { x: 640, y: 16, layer: 3 });
let boatX = 360, crates = [], caught = 0, made = 0;
const show = () => g.define("score", [{ write: { foregroundIntensity: ink } }, { position: [[0, 0]] }, { text: "CAUGHT " + caught, options: { size: 2 } }]);
show();
nt.addEventListener("tick", (e) => {
  if (nt.keys.down("ArrowLeft")) boatX = Math.max(0, boatX - 8);
  if (nt.keys.down("ArrowRight")) boatX = Math.min(720, boatX + 8);
  g.set("boat", { x: boatX });
  if (e.tick % 40 === 0 && crates.length < 16) {
    const crate = { id: "crate" + made++, x: Math.floor(Math.random() * 780), y: 0 };
    g.drawing(crate.id, { source: "crate-shape", layer: 2, x: crate.x, y: 0 });
    crates.push(crate);
  }
  crates = crates.filter((c) => {
    c.y += 4;
    g.set(c.id, { y: c.y });
    const hit = c.y >= 364 && c.y <= 396 && c.x + 16 > boatX && c.x < boatX + 80;
    if (hit) { caught++; show(); synth.note(72); }
    if (hit || c.y > 480) { g.remove(c.id); return false; }
    return true;
  });
});
const synth = nt.sound.channels[0].start("synth106");
