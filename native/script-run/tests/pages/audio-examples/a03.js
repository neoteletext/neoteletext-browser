/*! nt {"api": 3, "tick": 1} */
// neoteletext-common api/examples/a03-synth106.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed.
// synth106 and synth60: the default patch, the filter swept by the JU-06A's cutoff controller (synth106-synth60.md).
const juno = nt.sound.channels[1].start("synth106", { gain: 80 });
const sixty = nt.sound.channels[2].start("synth60", { gain: 80 });
const CUTOFF = 74; // the JU-06A's VCF cutoff controller, as synth106-synth60.md lists it
let cutoff = 0;
nt.addEventListener("tick", () => {
  cutoff = (cutoff + 1) % 128;
  juno.control(CUTOFF, cutoff);
});
juno.noteOn(48, 100);
sixty.note(60, { ticks: 240 });
