/*! nt {"api": 3, "tick": 1} */
// neoteletext-common api/examples/a06-synth8.audio.ts (branch audio-model, d359eb7): its
// JavaScript is the TypeScript unchanged.
// synth8: the Jupiter-8 split at G3, the lower half a solo bass with its filter closed, the upper a chord: each half
// addressed by its own name, not by a MIDI channel (S8-2, S8-18, S8-19).
const jupiter = nt.sound.channels[0].start("synth8", { keyMode: "split", split: "G3" });
jupiter.lower.set("vcf_cutoff", 30);
jupiter.lower.assign("solo");
jupiter.lower.note("E2", { length: 1000 });
jupiter.upper.note(["C5", "E5", "G5"], { length: 1000 });
const voices = jupiter.watch("voices");
nt.addEventListener("tick", () => nt.log(voices.value));
