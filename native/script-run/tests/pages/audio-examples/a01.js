/*! nt {"api": 3, "keys": [" "], "tick": 1} */
// neoteletext-common api/examples/a01-synth6581.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed.
// synth6581: ASID register writes, a 440 Hz sawtooth on voice 1 gated by Space (S6581-11; no notes, S6581-52).
const chip = nt.sound.channels[0].start("synth6581", { clock: "pal" }); // the clock the frequencies below assume
// By ASID register ID: voice 1's frequency 7,492 (0x1D44, 440 Hz on the PAL clock of 985,248 Hz), attack 0 and
// decay 9, sustain 10 and release 9; the filter mode and volume register (ID 21) at volume 15.
chip.write({ 0: 0x44, 1: 0x1d, 4: 0x09, 5: 0xa9, 21: 0x0f });
const level = chip.watch({ value: "envelopeLevel", voice: 1 });
nt.addEventListener("keydown", (event) => {
  if (event.key === " ") chip.write({ 22: 0x21 }); // voice 1's control register (ID 22): sawtooth, gate on
});
nt.addEventListener("keyup", (event) => {
  if (event.key === " ") chip.write({ 22: 0x20 }); // gate off: the release begins
});
nt.addEventListener("tick", () => nt.log(level.value));
