// A page that defines, places and animates as much as it can on every tick
// (the security review's finding S-06, TODO-7272, for NAPLPS version 3's
// definitions and objects record): the longest macros, DRCS characters and
// textures, more of each than there are codes, more objects than a page
// may have, each with the longest label and the wheel, floods of moves and
// cycles, redefinitions, removals and repaints. Every call past a bound
// must throw; nothing here may stop the page, make the host hold or send
// more than its bounds, or make a batch the link refuses.
const n = nt.naplps;
const steps = [];
for (let index = 0; index < 1000; index++) steps.push(index % 2 ? [-1 / 960, 0] : [1 / 960, 0]);
const body = [{ op: "line", relative: true, to: steps }];
n.defineMacro("frame", [{ op: "point", to: [[0, 0]] }]);
let ids = [], thrown = 0, made = 0, serial = 0;
function attempt(fn) {
  try { fn(); made++; } catch (error) {
    if (!(error instanceof RangeError) && !(error instanceof TypeError)) throw error;
    thrown++;
  }
}
function flood() {
  for (const id of ids.splice(0, 20)) attempt(() => n.remove(id));
  for (let index = 0; index < 100; index++) attempt(() => n.defineMacro("m" + (serial++ % 200), body));
  for (let index = 0; index < 100; index++) attempt(() => n.defineCharacter("c" + (serial++ % 200), body));
  for (let index = 0; index < 6; index++) attempt(() => n.defineTexture("ABCD"[index % 4], [0.125, 0.125], body));
  for (let index = 0; index < 80; index++) {
    const id = "o" + serial++;
    attempt(() => {
      n.object(id, { frames: new Array(16).fill("frame"), x: (index % 50) / 100, y: 0.1, width: 0.05, height: 0.05, wheel: index % 3 === 0, detectable: true, label: "x".repeat(64) });
      ids.push(id);
    });
  }
  for (const id of ids) {
    for (let index = 0; index < 3; index++) attempt(() => n.animation.move(id, ((serial + index) % 50) / 100, 0.1));
    attempt(() => n.animation.cycle(id, 0, 15, 1));
    attempt(() => n.set(id, { label: "y".repeat(64) }));
  }
  attempt(() => n.repaint([{ op: "setRectangle", filled: true, pairs: [[[0, 0], [0.5, 0.25]]] }]));
  console.log("flood " + made + " " + thrown);
}
flood();
nt.addEventListener("tick", flood);
