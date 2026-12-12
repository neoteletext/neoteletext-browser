// A page that attacks sprites every way the API has, on every tick (the security review's leads on host memory and on bounds, TODO-7272 and TODO-7336): more sprites than a page has, more frames than a sprite has, objects it never defined and object numbers past the last, churn, operations on ids that are gone and values past every range. The host must refuse each by name, hold no more than the page's sprites, and never send the receiver an operation it has no room for.
const tt = nt.teletext;
let serial = 0;
const refusals = {};
const attempt = (fn) => { try { return fn(); } catch (error) { if (!(error instanceof RangeError || error instanceof TypeError)) throw error; const bound = error instanceof RangeError ? error.message.split(":")[0] : "TypeError"; refusals[bound] = (refusals[bound] || 0) + 1; return null; } };
const objects = [];
for (let n = 0; n < 16; n++) { const id = "o" + n; tt.defineObject(id, tt.block(1, 1).cell(0, 0, { sixels: 1 + n, foreground: n }).definition(n % 2 ? "adaptive" : "passive")); objects.push(id); }
const one = (frames, more) => Object.assign({ frames, row: 1, column: 0, rows: 1, columns: 1 }, more);
const held = [];
nt.addEventListener("tick", (e) => {
  attempt(() => tt.sprite("x", one(new Array(tt.limits.maxObjectFrames + 1).fill("o0"))));
  attempt(() => tt.sprite("x", one(["never-defined"])));
  attempt(() => tt.sprite("x", one([{ source: "global", objectNumber: 512 }])));
  attempt(() => tt.sprite("x", one(["o0"], { rows: 99 })));
  for (let n = 0; n < 40; n++) {
    const count = n % 4 === 0 ? 16 : 2;
    const frames = []; for (let f = 0; f < count; f++) frames.push(objects[(n + f + serial++) % 16]);
    const id = "s" + serial++;
    const made = attempt(() => { tt.sprite(id, one(frames, { row: (n * 7) % 24, column: (n * 5) % 40, rows: 1 + (n % 3), columns: 1 + (n % 8), layer: 1 + (n % 3), order: n - 20, detectable: true, wheel: n % 4 !== 1, label: "s" + n, class: "c" + (n % 3) })); return id; });
    if (made) held.push({ id, frames: count });
  }
  for (const thing of held) {
    attempt(() => tt.animation.move(thing.id, (e.tick + 1) % 24, (e.tick + 1) % 40)); attempt(() => tt.animation.move(thing.id, 99, 99)); attempt(() => tt.animation.move(thing.id, 99, 0));
    attempt(() => tt.animation.frame(thing.id, 15)); attempt(() => tt.animation.cycle(thing.id, 0, thing.frames - 1, 1 + (serial++ % 7), { once: (serial & 1) === 0 }));
    attempt(() => tt.animation.order(thing.id, 9, 0)); attempt(() => tt.animation.order(thing.id, 1, 500)); attempt(() => ((serial++ & 1) ? tt.animation.show(thing.id) : tt.animation.hide(thing.id)));
  }
  attempt(() => tt.set(".c1", { row: e.tick % 24 }));
  attempt(() => tt.hits("s0", ".c0"));
  if (e.tick % 3 === 2) { for (const thing of held.splice(0, 9)) { tt.remove(thing.id); attempt(() => tt.animation.move(thing.id, 0, 1)); attempt(() => tt.animation.cycle(thing.id, 0, 1, 1)); } }
  console.log("sprites " + nt.budget().renderer.sprites.used + " " + JSON.stringify(refusals));
});
