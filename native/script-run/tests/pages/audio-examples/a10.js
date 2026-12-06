/*! nt {"api": 3, "keys": ["ArrowUp", "c"]} */
// neoteletext-common api/examples/a10-tapeecho.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed.
// tapeecho: an echo on channel 1 fed by channel 0's synth7 at full level, a 16.5-second tape, the spring in.
const keys = nt.sound.channels[0].start("synth7");
const echo = nt.sound.channels[1].start("tapeecho", {
  inputs: { 0: 127 },
  settings: { tape_length: 32, time: 375, feedback: 60, spring_level: 90 },
});
keys.note(60, { ticks: 20 });
nt.addEventListener("keydown", (event) => {
  if (event.key === "ArrowUp") echo.set("time", 500);
  if (event.key === "c") echo.clear();
});
