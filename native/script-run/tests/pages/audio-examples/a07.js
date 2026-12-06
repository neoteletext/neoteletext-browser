/*! nt {"api": 3, "tick": 1} */
// neoteletext-common api/examples/a07-synth80.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed.
// synth80: an inline patch (its 85 control values, MIDI-54) applied at the start, a chord, and its first field watched by name.
const patch = new Uint8Array(85).fill(64);
const cs = nt.sound.channels[0].start("synth80", { patches: [{ bytes: patch }] });
for (const key of [48, 55, 60, 64]) cs.note(key, { velocity: 80, ticks: 180 });
const field = nt.sound.kinds.synth80.fields[0];
if (field !== undefined) {
  const watched = cs.watch({ value: "field", field: field.name });
  nt.addEventListener("tick", () => nt.log(field.name, watched.value));
}
