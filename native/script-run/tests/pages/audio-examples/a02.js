/*! nt {"api": 3, "sounds": ["synth7-bank.ttau"], "pointer": "move"} */
// neoteletext-common api/examples/a02-synth7.audio.ts (branch audio-model, d359eb7), as
// JavaScript: its top-level await inside an async function, which a classic script needs.
// synth7: a loaded 32-voice bank and two parts; a voice by its memory number (S7-50), operator 2 brightened by name,
// and after touch from the pointer (S7-22).
(async () => {
  const file = await nt.sound.load("synth7-bank.ttau");
  const handle = file.handle("synth7");
  const synth7 = handle === undefined ? null : nt.sound.channels[0].play(handle);
  if (synth7?.kind === "synth7") {
    const bass = synth7.part(2);
    synth7.program({ memory: "internal", number: 11 });
    bass.program({ memory: "internal", number: 4 });
    nt.log(synth7.voiceName);
    synth7.operator(2).set("output_level", 92);
    synth7.functions.set({ after_touch_range: 70, after_touch_assign: 1 }); // bit 0 of the assign: PITCH (S7-33)
    synth7.note(["C4", "E4", "G4"], { velocity: 90, length: 2000 });
    bass.note("C2", { velocity: 110, length: 2000 });
    nt.addEventListener("pointermove", (event) => synth7.afterTouch(Math.round((event.y / 540) * 127)));
  }
})();
