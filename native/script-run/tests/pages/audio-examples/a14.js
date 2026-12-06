/*! nt {"api": 3, "sounds": ["jingles.ttau"], "stream": true} */
// neoteletext-common api/examples/a14-sound-files-and-streams.audio.ts (branch script-api-v3, 11065bf), as
// JavaScript: its non-null assertions removed, and its top-level await
// inside an async function, which a classic script needs.
// Sound files and streams, as version 2 made them: a jingle from a loaded file, then a stream from the clock's place.
(async () => {
  const file = await nt.sound.load("jingles.ttau");
  for (const sound of file.sounds) nt.log(sound.label, sound.kind, sound.duration);
  const jingle = file.handle("start");
  if (jingle !== undefined) nt.sound.channels[0].play(jingle, { gain: 80 });
  const radio = nt.sound.stream(1, "radio.ttau", { paused: true });
  radio.addEventListener("loadedmetadata", () => {
    radio.seek(Date.now() % radio.duration);
    radio.play();
  });
})();
