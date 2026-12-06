/*! nt {"api": 3, "keys": ["s"], "tick": 1} */
// neoteletext-common api/examples/a07-synth80.audio.ts (branch audio-model, d359eb7): its
// JavaScript is the TypeScript unchanged.
// synth80: the CS-80 from two of its preset tones (S80-42), SUSTAIN II, a chord, BRILLIANCE watched by name; S swaps
// the second tone for another preset.
const cs = nt.sound.channels[0].start("synth80", { tones: ["BRASS 1", "BRASS 2"] });
cs.sustain("II");
cs.note(["C3", "G3", "C4", "E4"], { velocity: 80, length: 3000 });
const brilliance = cs.watch("brilliance");
nt.addEventListener("tick", () => nt.log(brilliance.value));
nt.addEventListener("keydown", (event) => {
  if (event.key === "s") cs.tones[1].preset("STRING 2");
});
