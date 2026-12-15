/*! nt {"api": 3, "keys": ["z", "x", "c", "v", "b", "n", "m"], "pointer": "move", "tick": 1} */
// neoteletext-common api/examples/a04-synthd.audio.ts (branch audio-model, d359eb7), as
// JavaScript: its types removed.
// synthd: one voice played legato with glide that glides (the GLIDE switch and knob together, SD-16), the bend at two
// octaves, the pointer's width the bend's whole travel.
const synthd = nt.sound.channels[0].start("synthd");
synthd.glide(6000); // the GLIDE knob, 0 to 16,383
synthd.bendRange(24);
const stage = synthd.watch("envelopeStage");
const scale = ["C2", "D2", "E2", "F2", "G2", "A2", "B2"];
nt.addEventListener("keydown", (event) => {
  const key = scale["zxcvbnm".indexOf(event.key)];
  if (key !== undefined && !event.repeat) synthd.noteOn(key);
});
nt.addEventListener("keyup", (event) => {
  const key = scale["zxcvbnm".indexOf(event.key)];
  if (key !== undefined) synthd.noteOff(key);
});
nt.addEventListener("pointermove", (event) => synthd.bend(event.x / 480 - 1));
nt.addEventListener("tick", () => nt.log(stage.value));
