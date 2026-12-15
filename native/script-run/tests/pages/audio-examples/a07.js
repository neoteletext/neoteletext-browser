/*! nt {"api": 3, "keys": ["s"], "tick": 1} */
// neoteletext-common api/examples/a07-synth80.audio.ts (branch spec-integrate, 4028cec): its
// JavaScript is the TypeScript unchanged.
// synth80 from two of its preset tones (S80-42), SUSTAIN II, a chord, BRILLIANCE watched by name; S swaps
// the second tone for another preset.
const synth80 = nt.sound.channels[0].start("synth80", { tones: ["BRASS 1", "BRASS 2"] });
// MIX I-II starts at channel I alone (S80-45, the owner's manual's nominal settings), so tone II, which S swaps, would
// never be heard; 64 is the slider's centre detent (S80-33's "0-64-127"), both channels equally.
synth80.set("mix", 64);
synth80.sustain("II");
synth80.note(["C3", "G3", "C4", "E4"], { velocity: 80, length: 3000 });
const brilliance = synth80.watch("brilliance");
nt.addEventListener("tick", () => nt.log(brilliance.value));
nt.addEventListener("keydown", (event) => {
  if (event.key === "s") synth80.tones[1].preset("STRING 2");
});
