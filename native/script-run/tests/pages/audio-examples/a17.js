/*! nt {"api": 3} */
// neoteletext-common api/examples/a17-synth80-after-touch-and-ribbon.audio.ts (branch audio-model, d359eb7), as
// JavaScript: its types removed.
// synth80's touch. A chord is held; for a second the top note alone swells under key pressure (S80-5),
// then the whole chord takes channel pressure (S80-6) and the ribbon falls for a second (S80-48), then it is let go.
// A clock of 20-millisecond steps paces the gestures, each sent at its step's time.
const synth80 = nt.sound.channels[0].start("synth80", { tones: ["BRASS 1", "STRING 2"] });
synth80.tones[0].set({ after_brilliance: 100, after_level: 80 });
const chord = ["C3", "G3", "E4", "C5"];
synth80.noteOn(chord, { velocity: 90 });
const gesture = nt.sound.clock({ period: 20 });
const STEPS_A_SECOND = 50;
gesture.addEventListener("step", (step) => {
  const seconds = step.index / STEPS_A_SECOND;
  if (seconds < 1) {
    synth80.afterTouch("C5", Math.round(seconds * 127), { at: step });
  } else if (seconds < 2) {
    synth80.afterTouch(40, { at: step });
    synth80.ribbon(1 - seconds, { at: step }); // the finger slides leftwards the whole ribbon: down towards a sub-audio pitch
  } else {
    synth80.noteOff(chord, { at: step });
    synth80.ribbon(0, { at: step });
    gesture.stop();
  }
});
gesture.start();
