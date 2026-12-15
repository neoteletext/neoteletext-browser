/*! nt {"api": 3, "tick": 1} */
// neoteletext-common api/examples/a06-synth8.audio.ts (branch audio-model, d359eb7): its
// JavaScript is the TypeScript unchanged.
// synth8 split at G3, the lower half a solo bass with its filter closed, the upper a chord: each half
// addressed by its own name, not by a MIDI channel (S8-2, S8-18, S8-19).
const synth8 = nt.sound.channels[0].start("synth8", { keyMode: "split", split: "G3" });
synth8.lower.set("vcf_cutoff", 30);
synth8.lower.assign("solo");
synth8.lower.note("E2", { length: 1000 });
synth8.upper.note(["C5", "E5", "G5"], { length: 1000 });
const voices = synth8.watch("voices");
nt.addEventListener("tick", () => nt.log(voices.value));
