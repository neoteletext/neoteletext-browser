/*! nt {"api": 3, "pointer": "move"} */
// neoteletext-common api/examples/a08-synth303.audio.ts (branch audio-model, d359eb7), as
// JavaScript: its types removed and its non-null assertions removed.
// synth303: a sixteen-step line on a clock at 125 beats a minute, played step by step: accents and slides only where
// marked (S303-3, S303-13); the pointer turns the cutoff.
const clock = nt.sound.clock({ tempo: 125 });
const bass = nt.sound.channels[0].start("synth303", { settings: { cutoff: 50, resonance: 95, env_mod: 70 } });
const notes = ["C2", "C2", "C3", "C2", "D#2", "C2", "A#2", "C2", "C2", "C2", "C3", "C2", "F2", "D#2", "C2", "A#1"];
const accent = "x..x..x.x..x..x.";
const slide = "..x.....x...x...";
clock.addEventListener("step", (step) => {
  const place = step.index % notes.length;
  bass.step(notes[place], { accent: accent[place] === "x", slide: slide[place] === "x", at: step });
});
clock.start();
nt.addEventListener("pointermove", (event) => bass.set("cutoff", Math.round((event.y / 540) * 127)));
