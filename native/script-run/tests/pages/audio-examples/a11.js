/*! nt {"api": 3, "sounds": ["voice.ttau"], "tick": 1} */
// neoteletext-common api/examples/a11-hallreverb.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed, and its top-level await
// inside an async function, which a classic script needs.
// hallreverb: an insert on a loaded sampled sound: channel 0 taken (EFX-4), mix at 64 so dry and wet are both full.
(async () => {
  const file = await nt.sound.load("voice.ttau");
  const handle = file.handle("hello");
  const hall = nt.sound.channels[2].start("hallreverb", { inputs: { 0: 127 }, take: [0], settings: { decay: 90, mix: 64 } });
  if (handle !== undefined) nt.sound.channels[0].play(handle, { loop: true });
  const decay = hall.watch({ value: "field", field: "decay" });
  nt.addEventListener("tick", () => nt.log(decay.value));
})();
