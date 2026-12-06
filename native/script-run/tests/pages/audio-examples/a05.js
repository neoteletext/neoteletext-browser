/*! nt {"api": 3, "sounds": ["synth53-banks.ttau"]} */
// neoteletext-common api/examples/a05-synth53.audio.ts (branch audio-model, d359eb7), as
// JavaScript: its top-level await inside an async function, which a classic script needs.
// synth53, synth52 and synth51: a program by the panel's own address (S53-25), and Poly-Mod by its own words.
(async () => {
  const file = await nt.sound.load("synth53-banks.ttau");
  const handle = file.handle("synth52");
  const prophet = handle === undefined ? null : nt.sound.channels[0].play(handle);
  if (prophet?.kind === "synth52") {
    prophet.program({ set: "factory", group: 2, bank: 1, program: 7 });
    prophet.polyMod.set({ filter_envelope: 60, oscillator_b: 40, to_frequency_a: true });
    prophet.note(["A3", "C4", "E4"], { length: 1500 });
  }
})();
