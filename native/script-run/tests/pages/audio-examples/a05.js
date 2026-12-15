/*! nt {"api": 3, "sounds": ["synth53-banks.ttau"]} */
// neoteletext-common api/examples/a05-synth53.audio.ts (branch audio-model, d359eb7), as
// JavaScript: its top-level await inside an async function, which a classic script needs.
// synth53, synth52 and synth51: a program by the panel's own address (S53-25), and Poly-Mod by its own words.
(async () => {
  const file = await nt.sound.load("synth53-banks.ttau");
  const handle = file.handle("synth52");
  const synth52 = handle === undefined ? null : nt.sound.channels[0].play(handle);
  if (synth52?.kind === "synth52") {
    synth52.program({ set: "factory", group: 2, bank: 1, program: 7 });
    synth52.polyMod.set({ filter_envelope: 60, oscillator_b: 40, to_frequency_a: true });
    synth52.note(["A3", "C4", "E4"], { length: 1500 });
  }
})();
