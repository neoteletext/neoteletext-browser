/*! nt {"api":1,"renderer":"regis"} */
let made = 0;
const art = [];
for (let i = 0; i < 1000; i++) art.push({ position: [[i % 700, i % 400]] }, { vector: [["+300", null]], write: { shading: { toY: 479 } } });
for (let t = 0; t < 31; t++) setInterval(() => { if (made < 2048) { nt.regis.drawing("d" + made, { x: 1, y: 1, contents: art }); made++; } else if (made === 2048) { nt.log(nt.budget()); made++; } }, 0);
