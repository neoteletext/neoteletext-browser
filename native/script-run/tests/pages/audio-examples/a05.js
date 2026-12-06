/*! nt {"api": 3, "sounds": ["synth53-banks.ttau"]} */
// neoteletext-common api/examples/a05-synth53.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed, and its top-level await
// inside an async function, which a classic script needs.
// synth53, synth52 and synth51: a factory group chosen by bank select (controller 32, MIDI-64), then a program.
(async () => {
  const file = await nt.sound.load("synth53-banks.ttau");
  const handle = file.handle("synth52");
  const prophet = handle === undefined ? null : nt.sound.channels[0].play(handle);
  if (prophet?.kind === "synth52") {
    prophet.program(7, { bank: { lsb: 6 } }); // group 6, program 7 (Prophet-5 MIDI implementation, page 2)
    for (const key of [57, 60, 64]) prophet.note(key, { ticks: 90 });
  }
})();
