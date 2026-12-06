/*! nt {"api": 3, "keys": ["a", "s", "d", "f", "g", "h", "j", "k"], "stream": true} */
// neoteletext-common api/examples/a12-bandvocoder.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed.
// bandvocoder: a stream's speech on channel 0 as modulator, its own carrier played from the keys (BV-2, BV-3).
const talk = nt.sound.stream(0, "talk.ttau", { gain: 100 });
const robot = nt.sound.channels[1].start("bandvocoder", { inputs: { 0: 127 }, take: [0], settings: { modulator: 0, bands: 74 } });
nt.addEventListener("keydown", (event) => {
  const key = "asdfghjk".indexOf(event.key);
  if (key >= 0 && !event.repeat) robot.noteOn(48 + [0, 2, 4, 5, 7, 9, 11, 12][key], 100);
});
nt.addEventListener("keyup", (event) => {
  const key = "asdfghjk".indexOf(event.key);
  if (key >= 0) robot.noteOff(48 + [0, 2, 4, 5, 7, 9, 11, 12][key]);
});
talk.addEventListener("ended", () => robot.stop({ fade: 500 }));
