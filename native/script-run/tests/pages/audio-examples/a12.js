/*! nt {"api": 3, "keys": ["a", "s", "d", "f", "g", "h", "j", "k", " "], "stream": true} */
// neoteletext-common api/examples/a12-bandvocoder.audio.ts (branch audio-model, d359eb7), as
// JavaScript: its types removed.
// bandvocoder: a stream's speech on channel 0 as modulator, set in one call (level, routing and taken out of the
// mix together), sixteen bands, its own carrier played from the keys with Space as its hold (BV-2, BV-3).
const talk = nt.sound.stream(0, "talk.ttau", { gain: 100 });
const robot = nt.sound.channels[1].start("bandvocoder", { carrier: "own", settings: { bands: 16 } });
robot.modulator(0, { level: 127 });
const scale = ["C3", "D3", "E3", "F3", "G3", "A3", "B3", "C4"];
nt.addEventListener("keydown", (event) => {
  const key = scale["asdfghjk".indexOf(event.key)];
  if (key !== undefined && !event.repeat) robot.noteOn(key, { velocity: 100 });
  if (event.key === " ") robot.hold(true);
});
nt.addEventListener("keyup", (event) => {
  const key = scale["asdfghjk".indexOf(event.key)];
  if (key !== undefined) robot.noteOff(key);
  if (event.key === " ") robot.hold(false);
});
talk.addEventListener("ended", () => robot.stop({ fade: 500 }));
