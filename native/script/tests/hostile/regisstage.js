/*! nt {"api":1,"renderer":"regis"} */
nt.regis.drawing("d");
let step = 0;
function art() { const out = []; step = (step + 1) % 400; for (let i = 0; i < 1000; i++) out.push({ position: [[i % 700, (i + step) % 400]] }, { vector: [["+300", null]], write: { shading: { toY: 479 } } }); return out; }
for (let t = 0; t < 31; t++) setInterval(() => { nt.regis.define("d", art()); }, 0);
