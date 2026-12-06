/*! nt {"api": 3, "keys": ["d"], "tick": 1} */
// neoteletext-common api/examples/a09-synth808.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed.
// synth808: the General MIDI drum keys (S808-3), accent by velocity, BD DECAY on its knob's controller 22.
const drums = nt.sound.channels[3].start("synth808");
const BASS = 36, SNARE = 38, CLOSED_HAT = 42;
const pattern = [[BASS, CLOSED_HAT], [CLOSED_HAT], [SNARE, CLOSED_HAT], [CLOSED_HAT]];
let step = 0;
nt.addEventListener("tick", (event) => {
  if (event.tick % 8 !== 0) return;
  for (const key of pattern[step % pattern.length]) drums.noteOn(key, step % 4 === 0 ? 127 : 90);
  step++;
});
nt.addEventListener("keydown", (event) => {
  if (event.key === "d") drums.control(22, 110);
});
