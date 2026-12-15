/*! nt {"api": 3, "keys": [" "], "tick": 1} */
// neoteletext-common api/examples/a01-synth6581.audio.ts (branch audio-model, d359eb7): its
// JavaScript is the TypeScript unchanged.
// synth6581 by its own voices (S6581-52 as DEC-7904 item 9 amends it): a 440 Hz sawtooth on voice 1 gated by
// Space, its envelope level watched.
const synth6581 = nt.sound.channels[0].start("synth6581", { clock: "pal" });
const lead = synth6581.voice[1];
lead.frequency(440); // written as 7,492 on the PAL clock of 985,248 Hz
lead.envelope({ attack: 0, decay: 9, sustain: 10, release: 9 }); // the chip's own 4-bit indices
lead.waveform({ sawtooth: true });
synth6581.volume(15);
const level = lead.watch("envelopeLevel");
nt.addEventListener("keydown", (event) => {
  if (event.key === " " && !event.repeat) lead.gate(true);
});
nt.addEventListener("keyup", (event) => {
  if (event.key === " ") lead.gate(false); // the release begins
});
nt.addEventListener("tick", () => nt.log(level.value));
