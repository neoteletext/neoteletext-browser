/*! nt {"api": 3, "tick": 1} */
// neoteletext-common api/examples/a03-synth106.audio.ts (branch audio-model, d359eb7): its
// JavaScript is the TypeScript unchanged.
// synth106 and synth60: the filter swept by its name, the chorus by its position, and no velocity (S106-3); the
// synth60's own chorus position and sub-oscillator switch exist only on its type (appendix A.4).
const synth106 = nt.sound.channels[1].start("synth106", { gain: 80, settings: { chorus: "two" } });
const sixty = nt.sound.channels[2].start("synth60", { gain: 80, settings: { chorus: "both", sub_switch: true } });
let cutoff = 0;
nt.addEventListener("tick", () => {
  cutoff = (cutoff + 1) % 128;
  synth106.set("vcf_frequency", cutoff);
});
synth106.noteOn("C3");
sixty.note("C4", { length: 4000 });
