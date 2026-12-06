/*! nt {"api": 3, "pointer": "move", "tick": 1} */
// neoteletext-common api/examples/a08-synth303.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed.
// synth303: a sixteen-step line, accents by velocity (S303-3), slides by overlapping keys (S303-13), the cutoff knob on 74.
const bass = nt.sound.channels[0].start("synth303");
const steps = [36, 36, 48, 36, 39, 36, 46, 36, 36, 36, 48, 36, 41, 39, 36, 34];
const accent = [1, 0, 0, 1, 0, 0, 1, 0, 1, 0, 0, 1, 0, 0, 1, 0];
const TICKS_A_STEP = 8; // a sixteenth at 112.5 beats a minute on the 60-tick clock
let step = 0;
let held = -1;
nt.addEventListener("tick", (event) => {
  if (event.tick % TICKS_A_STEP !== 0) return;
  const key = steps[step];
  bass.noteOn(key, accent[step] ? 127 : 80); // struck before the last is released: a slide
  if (held >= 0 && held !== key) bass.noteOff(held);
  held = key;
  step = (step + 1) % steps.length;
});
nt.addEventListener("pointermove", (event) => bass.control(74, Math.round((event.y / 540) * 127)));
