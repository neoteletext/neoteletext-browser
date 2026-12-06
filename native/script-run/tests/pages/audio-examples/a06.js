/*! nt {"api": 3, "tick": 1} */
// neoteletext-common api/examples/a06-synth8.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed.
// synth8: a split keyboard, the lower half (MIDI channel 2) a bass patch, the upper (channel 1) a lead.
const jupiter = nt.sound.channels[0].start("synth8", { keyMode: "split", split: 55 });
jupiter.note(40, { ticks: 60 }); // below the split: the lower patch
jupiter.note(72, { ticks: 60 }); // above it: the upper patch
jupiter.control(3, 30, { channel: 2 }); // VCF CUTOFF (controller 3, synth8.md); on channel 2 it moves the lower patch (MIDI-70)
const voices = jupiter.watch({ value: "voices" });
nt.addEventListener("tick", () => nt.log(voices.value));
