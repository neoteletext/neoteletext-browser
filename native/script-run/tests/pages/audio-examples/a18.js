/*! nt {"api": 3} */
// neoteletext-common api/examples/a18-synth6581-50-frames.audio.ts (branch audio-model, d359eb7), as
// JavaScript: its types removed and its non-null assertions removed.
// synth6581: a tune at exactly 50 frames a second on the PAL clock, as players on PAL home computers run (a clock
// with a 20-millisecond period), a pulse-width sweep every frame, and the player's hard restart two frames before each
// note, written in the author's own code: the chip's surface has no notes (DEC-7904 item 9).
const synth6581 = nt.sound.channels[0].start("synth6581", { clock: "pal" });
const frame = nt.sound.clock({ period: 20 });
const lead = synth6581.voice[1];
const ENVELOPE = { attack: 0, decay: 8, sustain: 12, release: 4 };
const FRAMES_A_NOTE = 12;
const RESTART_FRAMES = 2;
const melody = [60, 64, 67, 72, 67, 64];
synth6581.volume(15);
lead.waveform({ pulse: true });
// The author's own pitch table: equal temperament from A4 at 440 Hz.
function hertz(key) {
  return 440 * 2 ** ((key - 69) / 12);
}
// The players' hard restart: the gate shut and the envelope zeroed, so the next attack starts cleanly.
function hardRestart(voice, at) {
  voice.gate(false, { at });
  voice.envelope({ attack: 0, decay: 0, sustain: 0, release: 0 }, { at });
}
frame.addEventListener("step", (step) => {
  const place = step.index % FRAMES_A_NOTE;
  if (place === FRAMES_A_NOTE - RESTART_FRAMES) hardRestart(lead, step);
  if (place === 0) {
    const key = melody[Math.floor(step.index / FRAMES_A_NOTE) % melody.length];
    lead.envelope(ENVELOPE, { at: step });
    lead.frequency(hertz(key), { at: step });
    lead.gate(true, { at: step });
  }
  lead.pulseWidth(2048 + Math.round(1800 * Math.sin(step.index / 25)), { at: step });
});
frame.start();
