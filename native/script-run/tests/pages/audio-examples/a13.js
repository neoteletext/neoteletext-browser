/*! nt {"api": 3, "keys": ["Escape"], "tick": 1} */
// neoteletext-common api/examples/a13-chain-and-mixer.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed.
// A chain and the mixer: synth303 on 0 into the echo on 1 into the hall on 2 (an effect hears the channels below,
// EFX-2); the bass ducks the rest by Table 19's step 2; channel 3's level is metered for a VU bar.
const bass = nt.sound.channels[0].start("synth303", { duck: 2 });
nt.sound.channels[1].start("tapeecho", { inputs: { 0: 100 } });
nt.sound.channels[2].start("hallreverb", { inputs: { 0: 40, 1: 90 } });
const level = nt.sound.channels[2].watch("level");
bass.note(36, { velocity: 127, ticks: 30 });
nt.sound.addEventListener("allowed", () => nt.sound.channels[2].gain(70, { fade: 2000 }));
nt.addEventListener("tick", () => nt.log("hall", level.value));
nt.addEventListener("keydown", (event) => {
  if (event.key === "Escape") for (const channel of nt.sound.channels) channel.stop({ fade: 300 });
});
