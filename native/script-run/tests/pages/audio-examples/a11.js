/*! nt {"api": 3, "sounds": ["voice.ttau"], "keys": ["f"], "tick": 1} */
// neoteletext-common api/examples/a11-hallreverb.audio.ts (branch audio-model, d359eb7), as
// JavaScript: its top-level await inside an async function, which a classic script needs.
// hallreverb: an insert on a loaded sampled sound, channel 0 taken (EFX-4), mix at 64 so dry and wet are both full;
// F held freezes the hall (HR-3). `size` describes itself as inert (HR-5).
(async () => {
  const file = await nt.sound.load("voice.ttau");
  const handle = file.handle("hello");
  const hall = nt.sound.channels[2].start("hallreverb", { inputs: { 0: 127 }, take: [0], settings: { decay: 90, mix: 64 } });
  if (handle !== undefined) nt.sound.channels[0].play(handle, { loop: true });
  nt.log(hall.describe("size").inert);
  nt.addEventListener("keydown", (event) => {
    if (event.key === "f" && !event.repeat) hall.freeze(true);
  });
  nt.addEventListener("keyup", (event) => {
    if (event.key === "f") hall.freeze(false);
  });
  const decay = hall.watch("decay");
  nt.addEventListener("tick", () => nt.log(decay.value));
})();
