// A page that asks the receiver for an animation state for everything it has: every control given a look and every sprite a frame and a cycle, on every tick, with sprites made and removed between. The engine holds a state for every sprite and every control and lets any of them cycle (DEC-8009 item 3; it held 32 and let 16 cycle), so nothing is refused and nothing skipped.
const tt = nt.teletext;
const refusals = {};
const attempt = (fn) => { try { return fn(); } catch (error) { if (!(error instanceof RangeError)) throw error; const bound = error.message.split(":")[0]; refusals[bound] = (refusals[bound] || 0) + 1; return null; } };
for (const letter of ["a", "b", "c"]) tt.defineObject(letter, tt.block(1, 1).cell(0, 0, { char: letter }).definition());
const controls = []; for (let n = 0; n < 8; n++) { tt.control("k" + n, 1 + (n >> 3), (n & 7) * 5, 4); controls.push("k" + n); }
let serial = 0;
const make = (row, column) => { const id = "s" + serial++; tt.sprite(id, { frames: ["a", "b", "c"], row, column, rows: 1, columns: 1 }); return id; };
// 20 sprites, of which 17 (all but every sixth) ask to cycle on every tick, one more than the 16 the engine let cycle before DEC-8009.
const sprites = []; for (let n = 0; n < 20; n++) sprites.push(make(6 + (n >> 3), (n & 7) * 5));
nt.addEventListener("tick", (e) => {
  for (const [n, id] of sprites.entries()) {
    attempt(() => tt.animation.move(id, 6 + (n >> 3), (n & 7) * 5 + ((e.tick + n) % 2)));
    attempt(() => { if (n % 6 !== 5) tt.animation.cycle(id, 0, 2, 2 + (n % 5), { once: n % 2 === 0 }); else tt.animation.frame(id, 1 + ((e.tick + n) % 2)); });
  }
  for (const [n, id] of controls.entries()) attempt(() => tt.animation.look(id, (e.tick + n) % 4 === 0 ? "hover" : (e.tick + n) % 4 === 1 ? "pressed" : null));
  if (e.tick % 5 === 4) { tt.remove(sprites.shift()); sprites.push(make(12 + (e.tick % 10), e.tick % 38)); }
  console.log(JSON.stringify(refusals));
});
