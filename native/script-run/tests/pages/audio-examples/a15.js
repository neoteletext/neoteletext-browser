/*! nt {"api": 3, "keys": ["Escape"], "pointer": "move"} */
// neoteletext-common api/examples/a15-tb303-pattern.audio.ts (branch audio-model, d359eb7): its
// JavaScript is the TypeScript unchanged.
// synth303: the TB-303's own pattern (DEC-7904 item 10), its notes, accent and slide rows, a fill in place of the last
// half bar of every fourth bar, and the cutoff turned by hand over it; Escape stops it and drops what is scheduled.
const clock = nt.sound.clock({ tempo: 132 });
const bass = nt.sound.channels[0].start("synth303", {
  settings: { waveform: "square", resonance: 110, env_mod: 80, accent_level: 100 },
});
const line = bass.pattern({
  notes: "A1 A1 A2 A1 . A1 G2 A1 C2 A1 A2 . E2 A1 G1 A1",
  accent: "x..x....x..x..x.",
  slide: "..x.....x...x...",
});
const fill = bass.pattern({ notes: "A2 G2 E2 C2 A1 A1 A2 A3", accent: "x.x.x.xx", slide: "xxxxxxx." });
const playing = bass.sequence(line, clock, { fill, every: 4 });
clock.start();
nt.addEventListener("pointermove", (event) => bass.set("cutoff", Math.round((event.x / 960) * 127)));
nt.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    playing.stop();
    bass.clear();
  }
});
