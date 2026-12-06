/*! nt {"api": 3, "keys": ["Escape"], "tick": 1} */
// neoteletext-common api/examples/a13-chain-and-mixer.audio.ts (branch audio-model, d359eb7): its
// JavaScript is the TypeScript unchanged.
// A chain and the mixer: synth303 and synth808 sharing channel 0 (DEC-7904 item 6), into the echo on 1, into the hall
// on 2 (an effect hears the channels below, EFX-2); channel 0 ducks the rest by Table 19's step 2; the hall's level is
// metered for a VU bar; Escape fades everything out.
const clock = nt.sound.clock({ tempo: 128 });
const bass = nt.sound.channels[0].start("synth303", { duck: 2 });
const drums = nt.sound.channels[0].start("synth808");
nt.sound.channels[1].start("tapeecho", { inputs: { 0: 100 }, settings: { time: clock.beat * 0.75 } });
nt.sound.channels[2].start("hallreverb", { inputs: { 0: 40, 1: 90 } });
const level = nt.sound.channels[2].watch("level");
bass.sequence(bass.pattern({ notes: "C2 C2 C3 C2", accent: "x..." }), clock);
drums.sequence(drums.pattern({ bass_drum: "x...", closed_hi_hat: "..x." }), clock);
clock.start();
nt.sound.channels[2].gain(70, { fade: 2000 });
nt.addEventListener("tick", () => nt.log("hall", level.value));
nt.addEventListener("keydown", (event) => {
  if (event.key === "Escape") for (const channel of nt.sound.channels) channel.stop({ fade: 300 });
});
