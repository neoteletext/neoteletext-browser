/*! nt {"api": 3} */
// neoteletext-common api/examples/a16-tr808-accent-row.audio.ts (branch audio-model, d359eb7): its
// JavaScript is the TypeScript unchanged.
// synth808: the TR-808's pattern with its accent row, which accents every drum struck on its step (DEC-7904 item 3),
// a little swing, and a tom fill in place of the last half bar of every fourth bar.
const clock = nt.sound.clock({ tempo: 112, swing: 0.1 });
const drums = nt.sound.channels[3].start("synth808", { settings: { bd_decay: 100, accent_level: 110 } });
const beat = drums.pattern({
  bass_drum: "x.....x...x.....",
  snare_drum: "....x.......x...",
  closed_hi_hat: "x.x.x.x.x.x.x...",
  open_hi_hat: "..............x.",
  hand_clap: "....x.......x..x",
  accent: "x...x...x...x.x.",
});
const fill = drums.pattern({
  low_tom: "x.x.....",
  mid_tom: "..x.x...",
  high_tom: "....x.x.",
  accent: "x......x",
});
drums.sequence(beat, clock, { fill, every: 4 });
clock.start();
