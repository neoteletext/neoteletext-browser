/*! nt {"api": 3, "keys": ["a", "b"], "network": true} */
// neoteletext-common api/examples/a19-synth7-bank.audio.ts (branch audio-model, d359eb7), as
// JavaScript: its top-level await inside an async function, which a classic script needs.
// synth7: a 32-voice bank the page fetched, 4,104 bytes as a file holds it (S7-41), given to the device with
// `bank` (DEC-7904 item 13); its voice names listed from the dump; then voice 1 played and edited operator by operator.
(async () => {
  const response = await fetch("banks/brass.syx");
  const dump = new Uint8Array(await response.arrayBuffer());
  const synth7 = nt.sound.channels[0].start("synth7");
  synth7.bank(dump);
  const HEADER_BYTES = 6; // F0 43 0n 09 20 00 (S7-41)
  const PACKED_VOICE_BYTES = 128;
  const NAME_OFFSET = 118; // a packed voice's ten name characters are its last ten bytes (S7-41's table)
  for (let voice = 0; voice < 32; voice++) {
    const start = HEADER_BYTES + voice * PACKED_VOICE_BYTES + NAME_OFFSET;
    nt.log(voice + 1, String.fromCharCode(...dump.subarray(start, start + 10)));
  }
  synth7.program({ memory: "internal", number: 1 });
  synth7.note(["C3", "G3", "C4"], { velocity: 100, length: 1500 });
  nt.addEventListener("keydown", (event) => {
    if (event.key === "b") synth7.operator(1).set({ frequency_coarse: 2, output_level: 95 });
    if (event.key === "a") synth7.set("algorithm", 4); // the panel shows algorithm 5: the field counts from 0
  });
})();
