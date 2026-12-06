/*! nt {"api": 3, "keys": ["ArrowUp", "c"]} */
// neoteletext-common api/examples/a10-tapeecho.audio.ts (branch audio-model, d359eb7): its
// JavaScript is the TypeScript unchanged.
// tapeecho: an echo on channel 1 fed by channel 0's synth7, repeating every dotted eighth of the clock's beat, heads 1
// and 3, a 16.5-second tape and the spring in (TE-3). Up turns the repeat rate while it sounds, bending the repeats.
const clock = nt.sound.clock({ tempo: 120 });
const keys = nt.sound.channels[0].start("synth7");
const echo = nt.sound.channels[1].start("tapeecho", {
  inputs: { 0: 127 },
  settings: { tape_length: 32, time: clock.beat * 0.75, feedback: 60, spring_level: 90 },
});
echo.heads({ 1: 127, 3: 90 });
keys.note("C4", { length: 300 });
nt.addEventListener("keydown", (event) => {
  if (event.key === "ArrowUp") echo.set("time", clock.beat);
  if (event.key === "c") echo.silence(); // erases the loop (controller 120, EFX-3)
});
